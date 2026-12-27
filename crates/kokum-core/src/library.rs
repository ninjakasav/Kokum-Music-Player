//! Ties the providers, the index and the keychain together.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::autoplay::Catalog;
use crate::db::{Db, PlaylistChange, Source};
use crate::provider::*;
use crate::secrets::SecretStore;
use crate::{Error, LibraryTrack, PlaylistSync, Result, locked, radio};

/// Tracks written per transaction.
const BATCH: usize = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub found: usize,
    pub removed: usize,
    /// False when parts of the source couldn't be read.
    pub complete: bool,
}

/// The servers that have a version of a playlist, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaylistServers {
    /// They follow what changes in Kokum.
    pub told: Vec<String>,
    /// They keep what they have.
    pub others: Vec<String>,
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
    /// The sources whose playlists are being synced, and whether to start over: something changed
    /// after the start.
    playlist_syncs: Mutex<HashMap<i64, bool>>,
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
            playlist_syncs: Mutex::default(),
        }
    }

    /// For queries. Don't hold it across provider calls.
    pub fn db(&self) -> MutexGuard<'_, Db> {
        locked(&self.db)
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
        locked(&self.providers).insert(id, provider);
        Ok(id)
    }

    /// Removes a source and its tracks from Kokum. The music itself isn't touched.
    pub fn remove_source(&self, id: i64) -> Result<()> {
        let source = self.source(id)?;
        self.db().remove_source(id)?;
        self.db().update_artists()?;
        locked(&self.providers).remove(&id);
        if let Ok(descriptor) = self.registry.get(&source.kind) {
            for field in descriptor.fields.iter().filter(|f| f.kind == FieldKind::Secret) {
                if let Err(e) = self.secrets.delete(&secret_key(id, field.key)) {
                    log::warn!("couldn't delete a secret of source {id}: {e}");
                }
            }
        }
        Ok(())
    }

    /// Up to `count` tracks to follow the `seeds`, the latest of a queue, newest first. None of the
    /// `heard` ones is among them.
    pub fn autoplay(&self, seeds: &[i64], heard: &[i64], count: usize) -> Result<Vec<LibraryTrack>> {
        let songs = self.db().songs()?;
        let picked = Catalog::new(&songs).follow(seeds, heard, count, now(), &mut rand::rng());
        let db = self.db();
        picked.into_iter().map(|id| db.track(id)).collect()
    }

    fn source(&self, id: i64) -> Result<Source> {
        let sources = self.db().sources()?;
        sources.into_iter().find(|s| s.id == id).ok_or(Error::NotFound("source"))
    }

    fn provider(&self, id: i64) -> Result<Arc<dyn LibraryProvider>> {
        if let Some(provider) = locked(&self.providers).get(&id) {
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
        Ok(locked(&self.providers).entry(id).or_insert(provider).clone())
    }

    /// Brings the index up to date, then the playlists; those have their own result, in
    /// [`Source`]. `progress` gets the number of tracks seen so far.
    pub fn sync(&self, id: i64, progress: &mut dyn FnMut(usize)) -> Result<SyncReport> {
        if !locked(&self.syncing).insert(id) {
            return Err(Error::Busy);
        }
        let changes = locked(&self.favorite_changes).len();
        let result = self.run_sync(id, progress);
        let restored = self.restore_favorites(changes);
        let result = result.and_then(|report| restored.map(|()| report));
        // Also after a failure, which may come after many new tracks.
        let artists = self.db().update_artists();
        let result = result.and_then(|report| artists.map(|()| report));
        locked(&self.syncing).remove(&id);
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
        if result.is_ok()
            && let Err(e) = self.sync_playlists(id)
        {
            log::warn!("playlists of source {id}: {e}");
        }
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
        Ok(SyncReport { found, removed, complete })
    }

    // Playlists. They change here at once; `sync_playlists` tells the servers.

    /// What a source does for playlists: what the user chose, as far as its provider can.
    pub fn playlist_sync(&self, source: &Source) -> PlaylistSync {
        let most = self.registry.get(&source.kind).map_or(PlaylistSync::Off, |d| d.playlists);
        source.playlist_sync.min(most)
    }

    /// Brings the playlists here and on one source's server together, as the source is set.
    /// Other sources aren't involved. Returns at once when that is running already; it then starts over.
    pub fn sync_playlists(&self, id: i64) -> Result<()> {
        if self.playlist_sync(&self.source(id)?) == PlaylistSync::Off {
            return Ok(());
        }
        if let Some(again) = locked(&self.playlist_syncs).get_mut(&id) {
            *again = true;
            return Ok(());
        }
        locked(&self.playlist_syncs).insert(id, false);
        loop {
            let result = self.run_playlist_sync(id);
            let error = result.as_ref().err().map(ToString::to_string);
            let finished = self.db().finish_playlist_sync(id, now(), error.as_deref());
            let mut syncs = locked(&self.playlist_syncs);
            if syncs.get(&id) == Some(&true) {
                syncs.insert(id, false);
                continue;
            }
            syncs.remove(&id);
            return result.and(finished);
        }
    }

    fn run_playlist_sync(&self, id: i64) -> Result<()> {
        let provider = self.provider(id)?;
        let playlists = provider.playlists()?;
        // Read late: the user may have changed it meanwhile.
        let mode = self.playlist_sync(&self.source(id)?);
        if mode == PlaylistSync::Off {
            return Ok(());
        }
        let changes = self.db().merge_playlists(id, &playlists, mode == PlaylistSync::Both)?;
        let mut result = Ok(());
        for change in changes {
            let name = match &change {
                PlaylistChange::Create { name, .. }
                | PlaylistChange::Rename { name, .. }
                | PlaylistChange::SetTracks { name, .. }
                | PlaylistChange::Delete { name, .. } => name.clone(),
            };
            match self.change_playlist(id, &*provider, change) {
                Ok(()) => {}
                Err(e @ Error::Offline(_)) => return Err(e),
                // One that can't be changed doesn't hold up the others.
                Err(e) if result.is_ok() => {
                    result = Err(Error::Playlist { name, reason: e.to_string() });
                }
                Err(e) => log::warn!("the playlist {name} wasn't updated: {e}"),
            }
        }
        result
    }

    /// Tells the server, then notes what it has now.
    fn change_playlist(&self, id: i64, provider: &dyn LibraryProvider, change: PlaylistChange) -> Result<()> {
        match change {
            PlaylistChange::Create { playlist, name, tracks } => {
                let remote_id = provider.create_playlist(&name)?;
                // Before anything else can fail, so that it isn't made twice.
                self.db().playlist_created(id, playlist, &remote_id, &name)?;
                provider.set_playlist_tracks(&remote_id, &[], &tracks)?;
                self.db().playlist_tracks_kept(id, &remote_id, &tracks)
            }
            PlaylistChange::Rename { remote_id, name } => {
                provider.rename_playlist(&remote_id, &name)?;
                self.db().playlist_name_kept(id, &remote_id, &name)
            }
            PlaylistChange::SetTracks { remote_id, from, to, .. } => {
                provider.set_playlist_tracks(&remote_id, &from, &to)?;
                self.db().playlist_tracks_kept(id, &remote_id, &to)
            }
            PlaylistChange::Delete { remote_id, .. } => {
                provider.delete_playlist(&remote_id)?;
                self.db().playlist_deleted(id, &remote_id)
            }
        }
    }

    pub fn playlist_servers(&self, id: i64) -> Result<PlaylistServers> {
        let versions = self.db().playlist_versions(id)?;
        let mut servers = PlaylistServers::default();
        for source in self.db().sources()? {
            if let Some((_, read_only)) = versions.iter().find(|v| v.0 == source.id) {
                let told = !read_only && self.playlist_sync(&source) == PlaylistSync::Both;
                (if told { &mut servers.told } else { &mut servers.others }).push(source.name);
            }
        }
        Ok(servers)
    }

    /// Removes a playlist, also from the servers that follow Kokum once they are synced. The others
    /// keep theirs, which stays hidden.
    pub fn remove_playlist(&self, id: i64) -> Result<()> {
        let sources = self.db().sources()?;
        let told = sources.iter().filter(|s| self.playlist_sync(s) == PlaylistSync::Both);
        let told: Vec<_> = told.map(|s| s.id).collect();
        self.db().remove_playlist(id, &told)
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
        let mut changes = locked(&self.favorite_changes);
        changes.push((track.id, favorite));
        self.db().set_favorite(track.id, favorite)
    }

    /// Repeats the changes made here after the first `from`.
    fn restore_favorites(&self, from: usize) -> Result<()> {
        let changes = locked(&self.favorite_changes);
        changes[from..].iter().try_for_each(|&(id, favorite)| self.db().set_favorite(id, favorite))
    }

    /// Fetches the favorites of a source that keeps them, which is much quicker than a sync.
    /// Returns the tracks that changed.
    pub fn refresh_favorites(&self, id: i64) -> Result<Vec<i64>> {
        let provider = self.provider(id)?;
        if !provider.capabilities().favorites || locked(&self.syncing).contains(&id) {
            return Ok(Vec::new());
        }
        let changes = locked(&self.favorite_changes).len();
        let favorites = provider.favorites()?;
        let changed = self.db().store_favorites(id, &favorites)?;
        self.restore_favorites(changes)?;
        Ok(changed)
    }

    pub fn report_playback(&self, track: &LibraryTrack, report: PlaybackReport) -> Result<()> {
        let play = match report {
            PlaybackReport::Played => self.db().record_play(track.id, now())?,
            PlaybackReport::Started => None,
        };
        let provider = self.provider(track.source_id)?;
        if provider.capabilities().playback_reports {
            provider.report_playback(&track.remote_id, report)?;
            if let Some(play) = play {
                self.db().play_reported(play)?;
            }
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
