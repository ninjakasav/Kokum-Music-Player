//! Copies of music on this computer, and which sources can't be reached. `crate::offline` decides what
//! is copied.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::Library;
use crate::db::{DEFAULT_LIMIT, OFFLINE_LIMIT, OFFLINE_QUALITY, OFFLINE_STOPPED};
use crate::download::{Stopped, download};
use crate::facts::Song;
use crate::offline::{Kept, Key, Plan, Quality, Want, Wanted, plan};
use crate::store::Store;
use crate::{Error, LibraryTrack, Result, locked};

/// For so long after a track was opened, a download leaves it most of the connection.
const YIELDING: Duration = Duration::from_secs(10);
/// A download then rests after every 64 kB, and goes on with little more than 1 MB per second.
const PAUSE: Duration = Duration::from_millis(50);
/// Saved as [`OFFLINE_STOPPED`].
pub(super) const STOPPED: &str = "yes";

/// What a round of copying does.
#[derive(Debug)]
pub enum CopyNews {
    /// This track now, and how many there are with it.
    Copying(Box<LibraryTrack>, usize),
    /// These have a copy now, or none any more.
    Changed(Vec<i64>),
}

/// How a round of copying ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyEnd {
    Done,
    /// The limit is reached.
    NoRoom,
    DiskFull,
    /// The user has stopped it, and so many are still missing.
    Stopped(usize),
    /// So many are still missing, and this is why. It may work later.
    Later(usize, String),
}

impl Library {
    /// Marks these for being kept offline, or takes the marks away. [`copy_offline`](Self::copy_offline)
    /// does the rest. Whoever wants more copies wants copying to go on.
    pub fn keep_offline(&self, wants: &[Want], keep: bool) -> Result<()> {
        self.db().keep_offline(wants, keep)?;
        if keep && self.is_copying_stopped() { self.stop_copying(false) } else { Ok(()) }
    }

    /// Makes no new copies until the user wants some again, also after a restart. One that is being made
    /// is given up. With `false`, the next round makes them again.
    pub fn stop_copying(&self, stop: bool) -> Result<()> {
        self.copying_stopped.store(stop, Ordering::Relaxed);
        self.db().set_preference(OFFLINE_STOPPED, if stop { STOPPED } else { "" })
    }

    fn is_copying_stopped(&self) -> bool {
        self.copying_stopped.load(Ordering::Relaxed)
    }

    /// Whether copies of a source's music help: it isn't on this computer.
    pub fn is_remote(&self, kind: &str) -> bool {
        self.registry.get(kind).is_ok_and(|d| d.remote)
    }

    fn remote_sources(&self) -> Result<Vec<i64>> {
        let sources = self.db().sources()?;
        Ok(sources.into_iter().filter(|s| self.is_remote(&s.kind)).map(|s| s.id).collect())
    }

    /// Forgets copies that somebody has deleted or changed, and deletes files that nobody knows.
    /// Call it once, before anything is copied.
    pub fn check_copies(&self) -> Result<()> {
        let Some(store) = &self.copies else { return Ok(()) };
        let _alone = locked(&self.copying);
        self.drop_copies_of_removed_sources()?;
        let copies = self.db().copies()?;
        let (whole, broken): (Vec<_>, Vec<_>) = copies.into_iter().partition(|c| is_whole(store, c));
        for copy in broken {
            log::info!("a copy of source {} is gone or was changed", copy.key.source);
            self.db().remove_copy(&copy.key)?;
        }
        let names: HashSet<_> = whole.iter().map(|c| (c.key.source, name(&c.key.remote_id))).collect();
        store.retain(|source, name| names.contains(&(source, name.to_owned())));
        Ok(())
    }

    pub(super) fn drop_copies_of_removed_sources(&self) -> Result<()> {
        if let Some(store) = &self.copies {
            let sources: Vec<_> = self.db().sources()?.iter().map(|s| s.id).collect();
            store.keep_sources(&sources);
        }
        Ok(())
    }

    /// Where the copy of a track is, if there is one.
    pub(super) fn copy_of(&self, track: &LibraryTrack) -> Result<Option<String>> {
        let Some(store) = &self.copies else { return Ok(None) };
        // The player's list may be older than the copy.
        if !self.db().track(track.id).is_ok_and(|t| t.copied) {
            return Ok(None);
        }
        let path = store.path(track.source_id, &name(&track.remote_id));
        // Somebody may have deleted it.
        Ok(path.is_file().then(|| path.to_string_lossy().into_owned()))
    }

    /// Makes the copies as the user wants them, one after the other, and deletes those that nobody wants.
    /// What the user changes meanwhile counts at once. A second call waits for the first.
    pub fn copy_offline(&self, news: &mut dyn FnMut(CopyNews)) -> Result<CopyEnd> {
        let Some(store) = &self.copies else { return Ok(CopyEnd::Done) };
        let _alone = locked(&self.copying);
        self.db().name_copies()?;
        let sources = self.remote_sources()?;
        let mut failed: HashMap<Key, String> = HashMap::new();
        // They would refuse every track.
        let mut refused = HashSet::new();
        let mut looked_for = HashSet::new();
        loop {
            let wanted = self.db().wanted_offline(&sources)?;
            let there = self.db().copies()?;
            let plan = plan(&wanted, &there, self.copies_limit()?);
            self.delete_copies(store, &plan.delete, news)?;
            let open = |key: &&Key| {
                !failed.contains_key(key) && !refused.contains(&key.source) && !self.is_away(key.source)
            };
            if self.is_copying_stopped() && !plan.fetch.is_empty() {
                return Ok(CopyEnd::Stopped(plan.fetch.len()));
            }
            if self.is_metered() && !plan.fetch.is_empty() {
                return Ok(CopyEnd::Later(plan.fetch.len(), "they wait for Wi-Fi".into()));
            }
            // Those that were out of reach may be back, and perhaps nobody else looks for them.
            for source in plan.fetch.iter().map(|key| key.source) {
                if looked_for.insert(source) && self.is_away(source) {
                    self.look_for(source);
                }
            }
            let mut left = plan.fetch.iter().filter(open);
            let Some(key) = left.next() else { return Ok(end(&plan, &failed)) };
            let Some(track) = wanted.iter().find(|w| w.key == *key) else { continue };
            let Some(id) = self.db().track_id(key)? else { continue };
            let shown = self.db().track(id)?;
            news(CopyNews::Copying(Box::new(shown), left.count() + 1));
            match self.copy_track(store, track, plan.room) {
                Ok(()) => news(CopyNews::Changed(vec![id])),
                Err(Stopped::NoRoom) => return Ok(CopyEnd::NoRoom),
                Err(Stopped::DiskFull) => return Ok(CopyEnd::DiskFull),
                // The next turn says why.
                Err(Stopped::Halted) => {}
                Err(Stopped::Failed(e)) => {
                    log::warn!("a track of source {} wasn't copied: {e}", key.source);
                    match e {
                        Error::Offline(_) => drop(self.look_for(key.source)),
                        Error::Auth(_) | Error::Secrets(_) | Error::Certificate { .. } => {
                            refused.insert(key.source);
                        }
                        _ => {}
                    }
                    failed.insert(key.clone(), e.to_string());
                }
            }
        }
    }

    fn copies_limit(&self) -> Result<Option<u64>> {
        let saved = self.db().preference(OFFLINE_LIMIT)?;
        Ok(match saved.as_deref() {
            Some("none") => None,
            saved => Some(saved.and_then(|bytes| bytes.parse().ok()).unwrap_or(DEFAULT_LIMIT)),
        })
    }

    fn delete_copies(&self, store: &Store, keys: &[Key], news: &mut dyn FnMut(CopyNews)) -> Result<()> {
        let mut changed = Vec::new();
        for key in keys {
            // The file first: without its entry, nobody would know of it until the next start.
            if let Err(e) = store.remove(key.source, &name(&key.remote_id)) {
                log::warn!("a copy wasn't deleted: {e}");
            }
            let db = self.db();
            db.remove_copy(key)?;
            changed.extend(db.track_id(key)?);
        }
        if !changed.is_empty() {
            news(CopyNews::Changed(changed));
        }
        Ok(())
    }

    fn copy_track(&self, store: &Store, track: &Wanted, room: Option<u64>) -> Result<(), Stopped> {
        let Key { source, remote_id } = &track.key;
        let quality = self.db().preference(OFFLINE_QUALITY)?;
        let quality = quality.map_or(Quality::Original, |q| Quality::named(&q));
        let from = self.provider(*source)?.download(remote_id, quality)?;
        let go_on = || {
            let streamed = *locked(&self.streamed);
            if streamed.is_some_and(|at| at.elapsed() < YIELDING) {
                std::thread::sleep(PAUSE);
            }
            !self.is_copying_stopped() && !self.is_metered()
        };
        let file = name(remote_id);
        let size = store.write(*source, &file, |out| download(&from, out, room, go_on))?;
        let copy = Kept { key: track.key.clone(), size, version: track.version.clone() };
        let noted = self.db().add_copy(&copy);
        if let Err(e) = noted {
            // Its source was removed meanwhile.
            store.remove(*source, &file)?;
            return Err(e.into());
        }
        Ok(())
    }

    /// Whether a source can't be reached, as far as somebody has noticed.
    pub fn is_away(&self, source: i64) -> bool {
        locked(&self.away).contains(&source)
    }

    /// The sources that can't be reached.
    pub fn away(&self) -> HashSet<i64> {
        locked(&self.away).clone()
    }

    /// Asks a source whether it is there. Returns whether it can't be reached.
    pub fn look_for(&self, id: i64) -> bool {
        // Refusing a password is an answer, too.
        let away = self.provider(id).is_ok_and(|p| matches!(p.check(), Err(Error::Offline(_))));
        self.note_away(id, away);
        away
    }

    fn note_away(&self, id: i64, is_away: bool) {
        let mut away = locked(&self.away);
        let changed = if is_away { away.insert(id) } else { away.remove(&id) };
        if changed {
            log::info!("source {id} is {}", if is_away { "out of reach" } else { "there again" });
        }
    }

    /// A sync has shown whether the source is there. A single slow answer doesn't mean that it isn't.
    pub(super) fn noted_sync<T>(&self, id: i64, result: &Result<T>) {
        match result {
            Err(Error::Offline(_)) => drop(self.look_for(id)),
            _ => self.note_away(id, false),
        }
    }

    /// The songs that can be played now, and the `seeds`.
    pub(super) fn reachable(&self, mut songs: Vec<Song>, seeds: &[i64]) -> Result<Vec<Song>> {
        let away = self.away();
        if !away.is_empty() {
            let copies: HashSet<_> = self.db().copied_tracks()?;
            songs.retain(|s| !away.contains(&s.source_id) || copies.contains(&s.id) || seeds.contains(&s.id));
        }
        Ok(songs)
    }
}

/// A file name that every system takes.
fn name(remote_id: &str) -> String {
    format!("{:x}", md5::compute(remote_id))
}

fn is_whole(store: &Store, copy: &Kept) -> bool {
    let file = store.path(copy.key.source, &name(&copy.key.remote_id));
    file.metadata().is_ok_and(|data| data.len() == copy.size)
}

/// Nothing more can be fetched now.
fn end(plan: &Plan, failed: &HashMap<Key, String>) -> CopyEnd {
    if !plan.fetch.is_empty() {
        let reason = plan.fetch.iter().find_map(|key| failed.get(key));
        let reason = reason.map_or("the source can\u{2019}t be reached", String::as_str);
        CopyEnd::Later(plan.fetch.len(), reason.into())
    } else if plan.left_out > 0 {
        CopyEnd::NoRoom
    } else {
        CopyEnd::Done
    }
}
