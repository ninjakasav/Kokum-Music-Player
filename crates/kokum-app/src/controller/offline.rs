//! Keeping music offline, and showing what can't be played while a source is out of reach.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use kokum_core::db::{DEFAULT_LIMIT, METERED_QUALITY, OFFLINE_LIMIT, OFFLINE_QUALITY};
use kokum_core::offline::Quality;
use kokum_core::{CopyEnd, CopyNews, Error, Library, LibraryTrack, TrackQuery, Want};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::texts::{
    away_note, copies_note, copy_status, copying_status, keep_note, keep_whole_note, remove_copies_note, size,
};
use super::{Controller, post};
use crate::art::{self, Disk};
use crate::model::{self, Reach};
use crate::platform::DEVICE;
use crate::{Dialog, Item, MainWindow, Offline};

/// In bytes; `None` is no limit.
const LIMITS: [Option<u64>; 8] = [
    Some(1_000_000_000),
    Some(5_000_000_000),
    Some(10_000_000_000),
    Some(DEFAULT_LIMIT),
    Some(50_000_000_000),
    Some(100_000_000_000),
    Some(200_000_000_000),
    None,
];
const QUALITIES: [Quality; 4] =
    [Quality::Original, Quality::Limited(320), Quality::Limited(192), Quality::Limited(128)];
/// How often a source that is out of reach is looked for.
const LOOK_EVERY: Duration = Duration::from_secs(30);
/// After copies failed, they are tried again after so many minutes, then after the next number.
const TRY_AGAIN: [u64; 5] = [1, 2, 5, 15, 30];

#[derive(Default)]
pub(super) struct OfflineState {
    /// Wakes the thread that copies; there is none in the demo.
    copier: RefCell<Option<Sender<()>>>,
    reach: RefCell<Reach>,
    look_timer: slint::Timer,
}

#[derive(Debug, PartialEq)]
enum Wait {
    Woken,
    Over,
    /// Its window has ended, and nobody will wake it any more.
    Gone,
}

/// Waits until it is woken, but no longer than `limit`.
fn wait(wake: &Receiver<()>, limit: Option<Duration>) -> Wait {
    let woken = match limit {
        Some(limit) => wake.recv_timeout(limit),
        None => wake.recv().map_err(|_| RecvTimeoutError::Disconnected),
    };
    match woken {
        Ok(()) => Wait::Woken,
        Err(RecvTimeoutError::Timeout) => Wait::Over,
        Err(RecvTimeoutError::Disconnected) => Wait::Gone,
    }
}

/// Copies whatever is missing, whenever it is woken, and again after a failure.
fn copy_on(library: &Library, covers: &Disk, wake: &Receiver<()>) {
    if let Err(e) = library.check_copies() {
        log::warn!("the copies weren't checked: {e}");
    }
    let mut failures = 0;
    loop {
        let end = library.copy_offline(&mut |news| match news {
            CopyNews::Copying(track, left) => {
                // The cover should be there without the server, too.
                art::prepare(library, covers, &track);
                post(move |c| c.show_copy_status(&copying_status(&track.title, left)));
            }
            CopyNews::Changed(ids) => post(move |c| {
                c.tracks_changed(ids);
                c.refresh_copies();
            }),
        });
        let again = match end {
            Ok(end) => {
                let again = matches!(end, CopyEnd::Later(..));
                post(move |c| c.copies_ended(&end));
                again
            }
            Err(e) => {
                log::warn!("copying stopped: {e}");
                true
            }
        };
        let minutes = again.then(|| TRY_AGAIN[failures.min(TRY_AGAIN.len() - 1)]);
        failures = match wait(wake, minutes.map(|m| Duration::from_secs(m * 60))) {
            Wait::Woken => 0,
            Wait::Over => failures + 1,
            Wait::Gone => return,
        };
        // One round is enough for all that was asked meanwhile.
        while wake.try_recv().is_ok() {}
    }
}

impl Controller {
    pub(super) fn connect_offline(self: &Rc<Self>, ui: &MainWindow) {
        let offline = ui.global::<Offline>();
        connect!(self, offline.on_keep_group, |c, row| c.keep_group(row as usize));
        connect!(self, offline.on_keep_playlist, |c, id| c.keep_playlist(id.into()));
        connect!(self, offline.on_set_limit, |c, row| c.set_copies_limit(row as usize));
        connect!(self, offline.on_set_quality, |c, row| c.set_copies_quality(row as usize));
        connect!(self, offline.on_set_mobile_quality, |c, row| c.set_mobile_quality(row as usize));
        connect!(self, offline.on_show, |c| c.show_page("Kept offline", TrackQuery::Offline));
        connect!(self, offline.on_remove_all, |c| c.ask_to_remove_copies());
    }

    fn with_offline(&self, f: impl FnOnce(Offline)) {
        if let Some(ui) = self.ui.upgrade() {
            f(ui.global::<Offline>());
        }
    }

    pub(super) fn start_offline(&self, silent: bool) {
        let limits = LIMITS.map(|l| l.map_or("No limit".into(), |bytes| SharedString::from(size(bytes))));
        let qualities = QUALITIES.map(|q| match q {
            Quality::Original => "Original".into(),
            Quality::Limited(kbps) => SharedString::from(format!("Up to {kbps} kbit/s")),
        });
        let limit = match self.saved(OFFLINE_LIMIT).as_deref() {
            Some("none") => None,
            saved => Some(saved.and_then(|s| s.parse().ok()).unwrap_or(DEFAULT_LIMIT)),
        };
        let quality = Quality::named(&self.saved(OFFLINE_QUALITY).unwrap_or_default());
        let mobile = self.library.metered_quality().unwrap_or(Quality::Original);
        let row = |quality| QUALITIES.iter().position(|q| *q == quality).map_or(-1, |row| row as i32);
        self.with_offline(|o| {
            o.set_limits(ModelRc::new(VecModel::from_iter(limits)));
            o.set_qualities(ModelRc::new(VecModel::from_iter(qualities)));
            o.set_limit(LIMITS.iter().position(|l| *l == limit).map_or(-1, |row| row as i32));
            o.set_quality(row(quality));
            o.set_mobile_quality(row(mobile));
        });
        self.refresh_copies();
        if !silent {
            let (sender, wake) = channel();
            let (library, covers) = (Arc::clone(&self.library), self.artwork.disk().clone());
            std::thread::spawn(move || copy_on(&library, &covers, &wake));
            self.offline.copier.replace(Some(sender));
        }
    }

    /// There may be something to copy or to delete.
    pub(super) fn wake_copier(&self) {
        if let Some(copier) = &*self.offline.copier.borrow() {
            let _ = copier.send(());
        }
    }

    /// Keeps these tracks offline, or none of them if all are marked already.
    pub(super) fn keep_tracks(&self, mut tracks: Vec<LibraryTrack>) {
        tracks.retain(|t| self.offline.reach.borrow().remote.contains(&t.source_id));
        if tracks.is_empty() {
            return self.message(&format!("This music is on this {DEVICE} already"));
        }
        let keep = !tracks.iter().all(|t| t.kept);
        let note = keep_note(&tracks, keep);
        let ids: Vec<_> = tracks.iter().map(|t| t.id).collect();
        let wants: Vec<_> = ids.iter().map(|id| Want::Track(*id)).collect();
        self.query(
            move |library| library.keep_offline(&wants, keep),
            move |c, ()| {
                c.message(&note);
                c.tracks_changed(ids);
                c.refresh_copies();
                c.wake_copier();
            },
        );
    }

    /// The same for an album in the page's list.
    pub fn keep_group(&self, row: usize) {
        let Some(album) = self.browser.shown().group(row) else { return };
        let Some(kept) = album.kept else { return };
        let note = keep_whole_note(&album.name, !kept);
        let want = Want::Album { name: album.name.clone(), artist: album.artist.clone() };
        self.query(
            move |library| library.keep_offline(&[want], !kept),
            move |c, ()| {
                c.message(&note);
                model::album_kept(&album.name, &album.artist, !kept);
                c.refresh_copies();
                c.wake_copier();
            },
        );
    }

    /// The same for a playlist. Tracks that are added to it later are copied as well.
    pub fn keep_playlist(&self, id: i64) {
        self.query(
            move |library| {
                let playlist = library.db().playlists()?.into_iter().find(|p| p.id == id);
                let playlist = playlist.ok_or(Error::NotFound("playlist"))?;
                library.keep_offline(&[Want::Playlist(id)], !playlist.kept)?;
                Ok((playlist.name, !playlist.kept))
            },
            |c, (name, keep)| {
                c.message(&keep_whole_note(&name, keep));
                c.refresh_playlists();
                c.refresh_copies();
                c.wake_copier();
            },
        );
    }

    fn set_copies_limit(&self, row: usize) {
        let Some(limit) = LIMITS.get(row) else { return };
        self.with_offline(|o| o.set_limit(row as i32));
        self.save(vec![(OFFLINE_LIMIT, limit.map_or("none".into(), |bytes| bytes.to_string()))]);
        self.query(|_| Ok(()), |c, ()| c.wake_copier());
    }

    fn set_copies_quality(&self, row: usize) {
        let Some(quality) = QUALITIES.get(row) else { return };
        self.with_offline(|o| o.set_quality(row as i32));
        self.save(vec![(OFFLINE_QUALITY, quality.name())]);
    }

    /// For tracks that are opened from now on.
    fn set_mobile_quality(&self, row: usize) {
        let Some(quality) = QUALITIES.get(row) else { return };
        self.with_offline(|o| o.set_mobile_quality(row as i32));
        self.save(vec![(METERED_QUALITY, quality.name())]);
    }

    fn ask_to_remove_copies(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.open_dialog(Dialog::RemoveCopies, &Item::default(), "");
        let note = remove_copies_note(ui.global::<Offline>().get_copies());
        self.with_app(|app| app.set_dialog_note(note.into()));
    }

    pub(super) fn remove_copies(&self) {
        self.query(
            |library| {
                let kept = library.db().tracks_kept_offline()?;
                library.db().keep_nothing_offline()?;
                Ok(kept)
            },
            |c, kept| {
                c.tracks_changed(kept);
                c.refresh_playlists();
                c.refresh_copies();
                c.wake_copier();
            },
        );
    }

    /// How much there is, for Settings.
    pub(super) fn refresh_copies(&self) {
        self.query(
            |library| library.db().offline_numbers(),
            |c, numbers| {
                c.with_offline(|o| {
                    o.set_copies(numbers.copies as i32);
                    o.set_marked(numbers.marks > 0 || numbers.copies > 0);
                    o.set_used(copies_note(numbers.copies, numbers.bytes).into());
                });
            },
        );
    }

    fn show_copy_status(&self, status: &str) {
        self.with_offline(|o| o.set_status(status.into()));
    }

    fn copies_ended(&self, end: &CopyEnd) {
        self.show_copy_status(&copy_status(end));
        self.refresh_reach();
    }

    // Sources that can't be reached.

    /// The sources whose music can be copied; they are others now.
    pub(super) fn set_remote(&self, remote: HashSet<i64>) {
        self.offline.reach.borrow_mut().remote = remote;
        model::set_reach(&self.offline.reach.borrow());
    }

    pub(super) fn can_play(&self, track: &LibraryTrack) -> bool {
        self.offline.reach.borrow().can_play(track)
    }

    /// Asks a source whether it is there, and shows the answer.
    pub fn look_for(&self, source: i64) {
        self.spawn(move |library| library.look_for(source), |c, _| c.refresh_reach());
    }

    /// Shows which sources can be reached, as far as the library has noticed. While one can't be, it is
    /// looked for again and again; when it is back, what was missed is made up for.
    pub(super) fn refresh_reach(&self) {
        let away = self.library.away();
        let before = std::mem::replace(&mut self.offline.reach.borrow_mut().away, away.clone());
        if away == before {
            return;
        }
        model::set_reach(&self.offline.reach.borrow());
        let current = self.showing.get();
        self.tracks_changed(current.into_iter().collect());
        if away.is_empty() {
            self.offline.look_timer.stop();
        } else {
            self.offline.look_timer.start(slint::TimerMode::Repeated, LOOK_EVERY, || {
                post(|c| {
                    let away = c.offline.reach.borrow().away.clone();
                    away.into_iter().for_each(|source| c.look_for(source));
                });
            });
        }
        for source in before.difference(&away) {
            self.sync(*source);
        }
        let new: HashSet<_> = away.difference(&before).copied().collect();
        if !new.is_empty() {
            self.query(
                |library| library.db().sources(),
                move |c, sources| {
                    let names = sources.into_iter().filter(|s| new.contains(&s.id)).map(|s| s.name);
                    c.message(&away_note(&names.collect::<Vec<_>>()));
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copier_ends_with_its_window() {
        let (sender, wake) = channel();
        let soon = Some(Duration::from_millis(1));
        assert_eq!(wait(&wake, soon), Wait::Over);
        sender.send(()).unwrap();
        assert_eq!(wait(&wake, None), Wait::Woken);
        drop(sender);
        assert_eq!(wait(&wake, None), Wait::Gone);
        assert_eq!(wait(&wake, soon), Wait::Gone);
    }
}
