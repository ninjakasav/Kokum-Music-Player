//! Ties the providers, the index and the keychain together.

mod offline;
mod playback;
mod sources;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use crate::autoplay::Catalog;
use crate::db::{Db, OFFLINE_STOPPED, PlaylistChange, Source};
use crate::provider::*;
use crate::secrets::SecretStore;
use crate::store::Store;
use crate::{Error, LibraryTrack, PlaylistSync, Result, locked, now, radio};

use offline::STOPPED;
pub use offline::{CopyEnd, CopyNews};

/// Tracks written per transaction.
const BATCH: usize = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub found: usize,
    /// New ones, and those that aren't as they were.
    pub changed: usize,
    pub removed: usize,
    /// False when parts of the source couldn't be read.
    pub complete: bool,
}

/// What became of a change to favorites.
#[derive(Debug, Default)]
pub struct FavoriteChange {
    /// The tracks that are as wanted now.
    pub changed: Vec<i64>,
    /// Why the others aren't.
    pub error: Option<Error>,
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
    /// The sources whose servers are being told about plays.
    telling: Mutex<HashSet<i64>>,
    /// Copies of music; without a folder there are none.
    copies: Option<Store>,
    /// The sources that can't be reached, as far as somebody has noticed.
    away: Mutex<HashSet<i64>>,
    /// When something was last played from a source.
    streamed: Mutex<Option<Instant>>,
    /// The network's data is dear.
    metered: AtomicBool,
    /// Held while copies are made or checked.
    copying: Mutex<()>,
    /// The user wants no new copies for now.
    copying_stopped: AtomicBool,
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
            telling: Mutex::default(),
            copies: None,
            away: Mutex::default(),
            streamed: Mutex::default(),
            metered: AtomicBool::default(),
            copying: Mutex::default(),
            copying_stopped: AtomicBool::default(),
        }
    }

    /// Keeps copies of music in this folder.
    pub fn with_copies(self, folder: PathBuf) -> Self {
        let stopped =
            self.db().preference(OFFLINE_STOPPED).is_ok_and(|saved| saved.as_deref() == Some(STOPPED));
        Self { copies: Some(Store::new(folder)), copying_stopped: stopped.into(), ..self }
    }

    /// For queries. Don't hold it across provider calls.
    pub fn db(&self) -> MutexGuard<'_, Db> {
        locked(&self.db)
    }

    /// Whether the network's data is dear, as in most mobile ones. Servers are then asked for smaller
    /// files, and copies wait.
    pub fn set_metered(&self, metered: bool) {
        self.metered.store(metered, Ordering::Relaxed);
    }

    pub fn is_metered(&self) -> bool {
        self.metered.load(Ordering::Relaxed)
    }

    pub fn registry(&self) -> &ProviderRegistry {
        &self.registry
    }

    /// Up to `count` tracks to follow the `seeds`, the latest of a queue, newest first. None of the
    /// `heard` ones is among them.
    pub fn autoplay(&self, seeds: &[i64], heard: &[i64], count: usize) -> Result<Vec<LibraryTrack>> {
        let songs = self.db().songs()?;
        let songs = self.reachable(songs, seeds)?;
        let picked = Catalog::new(&songs).follow(seeds, heard, count, now(), &mut rand::rng());
        let db = self.db();
        picked.into_iter().map(|id| db.track(id)).collect()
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
        self.noted_sync(id, &result);
        let error = match &result {
            Ok(report) if !report.complete => Some("Some folders couldn't be read".to_owned()),
            Ok(_) => None,
            Err(e) => Some(e.to_string()),
        };
        self.db().finish_sync(id, now(), error.as_deref())?;
        if result.is_ok() {
            if let Err(e) = self.tell_plays(id) {
                log::warn!("plays weren't reported to source {id}: {e}");
            }
            if let Err(e) = self.sync_playlists(id) {
                log::warn!("playlists of source {id}: {e}");
            }
        }
        result
    }

    fn run_sync(&self, id: i64, progress: &mut dyn FnMut(usize)) -> Result<SyncReport> {
        let provider = self.provider(id)?;
        let known = self.db().known_tracks(id)?;
        let scan = self.db().begin_scan(id)?;
        let mut batch = Vec::with_capacity(BATCH);
        let (mut found, mut changed) = (0, 0);
        let outcome = provider.scan(&known, &mut |item| {
            batch.push(item);
            found += 1;
            changed += usize::from(matches!(batch.last(), Some(ScanItem::Track(_))));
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
        Ok(SyncReport { found, changed, removed, complete })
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

    /// Updates the servers first where they keep favorites, so the two can't disagree. Some of the tracks
    /// may be changed even if others can't be.
    pub fn set_favorites(&self, tracks: &[LibraryTrack], favorite: bool) -> FavoriteChange {
        let mut by_source: BTreeMap<i64, Vec<&LibraryTrack>> = BTreeMap::new();
        for track in tracks {
            by_source.entry(track.source_id).or_default().push(track);
        }
        let mut change = FavoriteChange::default();
        for (source, tracks) in by_source {
            let (kept, error) = self.send_favorites(source, &tracks, favorite);
            let mut changes = locked(&self.favorite_changes);
            changes.extend(kept.iter().map(|&id| (id, favorite)));
            let saved = self.db().set_favorites(&kept, favorite);
            drop(changes);
            change.error = change.error.or(error).or(saved.err());
            change.changed.extend(kept);
        }
        change
    }

    /// Returns the tracks that the source has as wanted now, and why others are missing.
    fn send_favorites(
        &self,
        source: i64,
        tracks: &[&LibraryTrack],
        favorite: bool,
    ) -> (Vec<i64>, Option<Error>) {
        let provider = match self.provider(source) {
            Ok(provider) => provider,
            Err(e) => return (Vec::new(), Some(e)),
        };
        let all = || tracks.iter().map(|t| t.id).collect();
        if !provider.capabilities().favorites {
            return (all(), None);
        }
        let ids: Vec<_> = tracks.iter().map(|t| t.remote_id.as_str()).collect();
        let sent = provider.set_favorites(&ids, favorite);
        if sent.is_err() && tracks.len() == 1 {
            return (Vec::new(), sent.err());
        }
        // Some servers accept a change without making it, and after a failure some may be changed, so look.
        match (provider.favorites(), sent) {
            (Ok(now), sent) => {
                let now: HashSet<_> = now.iter().map(String::as_str).collect();
                let kept = tracks.iter().filter(|t| now.contains(t.remote_id.as_str()) == favorite);
                let kept: Vec<_> = kept.map(|t| t.id).collect();
                log::info!("the server confirms favorite={favorite} for {} of {}", kept.len(), tracks.len());
                let error = (kept.len() < tracks.len()).then(|| {
                    let ignored = "the server accepted the change but didn't keep it";
                    sent.err().unwrap_or_else(|| Error::Remote(ignored.into()))
                });
                (kept, error)
            }
            (Err(e), Ok(())) => {
                log::warn!("couldn't confirm the favorites: {e}");
                (all(), None)
            }
            (Err(_), Err(e)) => (Vec::new(), Some(e)),
        }
    }

    /// Repeats the changes made here after the first `from`.
    fn restore_favorites(&self, from: usize) -> Result<()> {
        let changes = locked(&self.favorite_changes);
        changes[from..].iter().try_for_each(|&(id, favorite)| self.db().set_favorites(&[id], favorite))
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
}
