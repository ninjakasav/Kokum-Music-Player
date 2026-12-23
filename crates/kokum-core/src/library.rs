//! Ties the providers, the index and the keychain together.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::db::{Db, Source};
use crate::provider::*;
use crate::secrets::SecretStore;
use crate::{Error, LibraryTrack, Result, radio};

/// Tracks written per transaction.
const BATCH: usize = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub found: usize,
    pub removed: usize,
    /// False when parts of the source couldn't be read.
    pub complete: bool,
}

/// Where changes to a playlist go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistHome {
    /// It was made in Kokum.
    Kokum,
    /// To its server.
    Server,
    /// It is on a server that can't be told, so they stay here.
    Copy,
}

pub struct Library {
    db: Mutex<Db>,
    registry: ProviderRegistry,
    secrets: Arc<dyn SecretStore>,
    providers: Mutex<HashMap<i64, Arc<dyn LibraryProvider>>>,
    syncing: Mutex<HashSet<i64>>,
    /// Favorites changed here since the start, oldest first. What a server said before such a
    /// change must not undo it.
    favorite_changes: Mutex<Vec<(i64, bool)>>,
    /// Counts the changes made to playlists on servers, for the same reason.
    playlist_changes: Mutex<u64>,
}

impl Library {
    pub fn new(db: Db, registry: ProviderRegistry, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            db: Mutex::new(db),
            registry,
            secrets,
            providers: Mutex::default(),
            syncing: Mutex::default(),
            favorite_changes: Mutex::default(),
            playlist_changes: Mutex::default(),
        }
    }

    /// For queries. Don't hold it across provider calls.
    pub fn db(&self) -> MutexGuard<'_, Db> {
        self.db.lock().unwrap()
    }

    pub fn registry(&self) -> &ProviderRegistry {
        &self.registry
    }

    /// Checks that the source works, then saves it. It is empty until [`sync`](Self::sync).
    pub fn add_source(&self, kind: &str, name: &str, settings: &Settings) -> Result<i64> {
        let descriptor = self.registry.get(kind)?;
        let settings = descriptor.clean(settings)?;
        let provider = (descriptor.build)(&settings)?;
        provider.check()?;

        let is_secret =
            |key: &str| descriptor.fields.iter().any(|f| f.key == key && f.kind == FieldKind::Secret);
        let (secret, public): (Settings, Settings) = settings.into_iter().partition(|(k, _)| is_secret(k));
        let name = if name.trim().is_empty() { descriptor.name } else { name.trim() };
        let id = self.db().add_source(kind, name, &public)?;
        for (key, value) in &secret {
            if let Err(e) = self.secrets.set(&secret_key(id, key), value) {
                self.remove_source(id)?;
                return Err(e);
            }
        }
        self.providers.lock().unwrap().insert(id, provider);
        Ok(id)
    }

    /// Removes a source and its tracks from Kokum. The music itself isn't touched.
    pub fn remove_source(&self, id: i64) -> Result<()> {
        let source = self.source(id)?;
        self.db().remove_source(id)?;
        self.db().update_artists()?;
        self.providers.lock().unwrap().remove(&id);
        if let Ok(descriptor) = self.registry.get(&source.kind) {
            for field in descriptor.fields.iter().filter(|f| f.kind == FieldKind::Secret) {
                if let Err(e) = self.secrets.delete(&secret_key(id, field.key)) {
                    log::warn!("couldn't delete a secret of source {id}: {e}");
                }
            }
        }
        Ok(())
    }

    fn source(&self, id: i64) -> Result<Source> {
        let sources = self.db().sources()?;
        sources.into_iter().find(|s| s.id == id).ok_or(Error::NotFound("source"))
    }

    fn provider(&self, id: i64) -> Result<Arc<dyn LibraryProvider>> {
        if let Some(provider) = self.providers.lock().unwrap().get(&id) {
            return Ok(provider.clone());
        }
        let source = self.source(id)?;
        let descriptor = self.registry.get(&source.kind)?;
        let mut settings = source.settings;
        for field in descriptor.fields.iter().filter(|f| f.kind == FieldKind::Secret) {
            match self.secrets.get(&secret_key(id, field.key))? {
                Some(value) => {
                    settings.insert(field.key.into(), value);
                }
                None if field.required => {
                    return Err(Error::Auth(format!("{} is missing from the keychain", field.label)));
                }
                None => {}
            }
        }
        let provider = (descriptor.build)(&settings)?;
        Ok(self.providers.lock().unwrap().entry(id).or_insert(provider).clone())
    }

    /// Brings the index up to date. `progress` gets the number of tracks seen so far.
    pub fn sync(&self, id: i64, progress: &mut dyn FnMut(usize)) -> Result<SyncReport> {
        if !self.syncing.lock().unwrap().insert(id) {
            return Err(Error::Busy);
        }
        let changes = self.favorite_changes.lock().unwrap().len();
        let result = self.run_sync(id, progress);
        let restored = self.restore_favorites(changes);
        let result = result.and_then(|report| restored.map(|()| report));
        // Also after a failure, which may come after many new tracks.
        let artists = self.db().update_artists();
        let result = result.and_then(|report| artists.map(|()| report));
        self.syncing.lock().unwrap().remove(&id);
        if result.is_err() {
            // A source removed meanwhile makes the sync fail in some arbitrary way: say what happened.
            self.source(id)?;
        }
        let error = match &result {
            Ok(report) if !report.complete => Some("Some folders couldn't be read".to_owned()),
            Ok(_) => None,
            Err(e) => Some(e.to_string()),
        };
        self.db().finish_sync(id, now(), error.as_deref())?;
        result
    }

    fn run_sync(&self, id: i64, progress: &mut dyn FnMut(usize)) -> Result<SyncReport> {
        let provider = self.provider(id)?;
        let known = self.db().known_tracks(id)?;
        let scan = self.db().begin_scan(id)?;
        let mut batch = Vec::with_capacity(BATCH);
        let mut found = 0;
        let outcome = provider.scan(&known, &mut |item| {
            batch.push(item);
            found += 1;
            if batch.len() == BATCH {
                self.db().store(id, scan, &batch)?;
                batch.clear();
                progress(found);
            }
            Ok(())
        })?;
        self.db().store(id, scan, &batch)?;
        progress(found);

        let complete = outcome == Scan::Complete;
        let removed = if complete { self.db().remove_unseen(id, scan)? } else { 0 };
        if provider.capabilities().playlists {
            loop {
                let before = *self.playlist_changes.lock().unwrap();
                let playlists = provider.playlists()?;
                let changes = self.playlist_changes.lock().unwrap();
                if *changes == before {
                    self.db().store_playlists(id, &playlists)?;
                    break;
                }
            }
        }
        Ok(SyncReport { found, removed, complete })
    }

    pub fn playlist_home(&self, id: i64) -> Result<PlaylistHome> {
        Ok(match self.playlist_server(id)? {
            None => PlaylistHome::Kokum,
            Some((provider, _)) if provider.capabilities().edit_playlists => PlaylistHome::Server,
            Some(_) => PlaylistHome::Copy,
        })
    }

    fn playlist_server(&self, id: i64) -> Result<Option<(Arc<dyn LibraryProvider>, String)>> {
        let remote = self.db().remote_playlist(id)?;
        remote.map(|(source, remote_id)| Ok((self.provider(source)?, remote_id))).transpose()
    }

    /// Renames it on its server first, if that is possible, so the two can't disagree.
    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<()> {
        match self.playlist_server(id)? {
            Some((provider, remote_id)) if provider.capabilities().edit_playlists => {
                provider.rename_playlist(&remote_id, name)?;
                let mut changes = self.playlist_changes.lock().unwrap();
                *changes += 1;
                self.db().playlist_renamed(id, name)
            }
            _ => self.db().rename_playlist(id, name),
        }
    }

    /// Deletes it, on its server first, or hides it when the server can't be told.
    pub fn remove_playlist(&self, id: i64) -> Result<()> {
        match self.playlist_server(id)? {
            Some((provider, remote_id)) if provider.capabilities().edit_playlists => {
                provider.delete_playlist(&remote_id)?;
                let mut changes = self.playlist_changes.lock().unwrap();
                *changes += 1;
                self.db().playlist_deleted(id)
            }
            _ => self.db().remove_playlist(id),
        }
    }

    /// Saves an internet radio station once something plays at its address. Without a name it gets
    /// the one it gives itself.
    pub fn add_station(&self, name: &str, url: &str) -> Result<i64> {
        let found = radio::find(url)?;
        let own = found.name.as_deref().or(radio::host(&found.url)).unwrap_or_default();
        let name = if name.trim().is_empty() { own } else { name.trim() };
        self.db().add_station(name, &found.url)
    }

    /// Changes a station. A new address is checked like that of a new station.
    pub fn edit_station(&self, id: i64, name: &str, url: &str) -> Result<()> {
        let stations = self.db().stations()?;
        let old = stations.into_iter().find(|s| s.id == id).ok_or(Error::NotFound("station"))?;
        let (url, own) = if url.trim() == old.url {
            (old.url, None)
        } else {
            let found = radio::find(url)?;
            (found.url, found.name)
        };
        let own = own.as_deref().or(radio::host(&url)).unwrap_or_default();
        let name = if name.trim().is_empty() { own } else { name.trim() };
        self.db().edit_station(id, name, &url)
    }

    pub fn stream(&self, track: &LibraryTrack) -> Result<StreamSource> {
        if track.is_radio() {
            return Ok(StreamSource { location: radio::stream(&track.remote_id)?, headers: Vec::new() });
        }
        self.provider(track.source_id)?.stream(&track.remote_id)
    }

    pub fn artwork(&self, track: &LibraryTrack, size: u32) -> Result<Option<Vec<u8>>> {
        match &track.artwork_id {
            Some(id) if track.source_id == radio::RADIO => self.db().picture(id),
            Some(id) => self.provider(track.source_id)?.artwork(id, size),
            None => Ok(None),
        }
    }

    /// Updates the server first when it keeps favorites, so the two can't disagree.
    pub fn set_favorite(&self, track: &LibraryTrack, favorite: bool) -> Result<()> {
        let provider = self.provider(track.source_id)?;
        if provider.capabilities().favorites {
            provider.set_favorite(&track.remote_id, favorite)?;
            // Some servers accept a change without making it, so look.
            match provider.favorites() {
                Ok(ids) if ids.contains(&track.remote_id) != favorite => {
                    return Err(Error::Remote("the server accepted the change but didn't keep it".into()));
                }
                Ok(_) => log::info!("the server confirms: {} favorite={favorite}", track.title),
                Err(e) => log::warn!("couldn't confirm the favorite {}: {e}", track.title),
            }
        }
        let mut changes = self.favorite_changes.lock().unwrap();
        changes.push((track.id, favorite));
        self.db().set_favorite(track.id, favorite)
    }

    /// Repeats the changes made here after the first `from`.
    fn restore_favorites(&self, from: usize) -> Result<()> {
        let changes = self.favorite_changes.lock().unwrap();
        changes[from..].iter().try_for_each(|&(id, favorite)| self.db().set_favorite(id, favorite))
    }

    /// Fetches the favorites of a source that keeps them, which is much quicker than a sync.
    /// Returns the tracks that changed.
    pub fn refresh_favorites(&self, id: i64) -> Result<Vec<i64>> {
        let provider = self.provider(id)?;
        if !provider.capabilities().favorites || self.syncing.lock().unwrap().contains(&id) {
            return Ok(Vec::new());
        }
        let changes = self.favorite_changes.lock().unwrap().len();
        let favorites = provider.favorites()?;
        let changed = self.db().store_favorites(id, &favorites)?;
        self.restore_favorites(changes)?;
        Ok(changed)
    }

    pub fn report_playback(&self, track: &LibraryTrack, report: PlaybackReport) -> Result<()> {
        if report == PlaybackReport::Played {
            self.db().record_play(track.id, now())?;
        }
        let provider = self.provider(track.source_id)?;
        if provider.capabilities().playback_reports {
            provider.report_playback(&track.remote_id, report)?;
        }
        Ok(())
    }
}

fn secret_key(source_id: i64, field: &str) -> String {
    format!("source-{source_id}-{field}")
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}
