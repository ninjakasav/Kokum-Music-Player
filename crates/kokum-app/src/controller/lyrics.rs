//! The lyrics of the current track, while they are shown.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use kokum_core::Result;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::Controller;
use super::texts::sentence;
use crate::latest::Latest;
use crate::{Lyrics, LyricsState, MainWindow};

/// The position comes four times per second. A line that begins until the next time is shown already:
/// a little early is easier to follow than late.
const AHEAD_MS: u64 = 250;
/// Shown for a line without words.
const PAUSE: &str = "\u{266a}";
/// More than this, and the lyrics are of another recording.
const MAX_OFFSET_MS: i64 = 60_000;

#[derive(Default)]
pub(super) struct LyricsView {
    /// The track whose lyrics are shown or on their way.
    track: RefCell<Option<i64>>,
    lyrics: RefCell<Option<kokum_core::Lyrics>>,
    asked: Latest,
    /// How much later than written the lines begin, in milliseconds. One for each track, which whoever
    /// saves it shares, so that the last change is what is kept.
    offset: RefCell<Arc<AtomicI64>>,
    /// The dialog for the file is open.
    exporting: Cell<bool>,
}

impl LyricsView {
    fn offset(&self) -> i64 {
        self.offset.borrow().load(Ordering::Relaxed)
    }
}

/// The time in the lyrics at a time in the track.
fn in_lyrics(ms: u64, offset: i64) -> u64 {
    ms.saturating_add_signed(offset.saturating_neg())
}

impl Controller {
    pub(super) fn connect_lyrics(self: &Rc<Self>, ui: &MainWindow) {
        let lyrics = ui.global::<Lyrics>();
        connect!(self, lyrics.on_load, |c| {
            // Again, if that failed.
            if c.with_lyrics(|l| l.get_state() == LyricsState::Failed) == Some(true) {
                c.lyrics.track.take();
            }
            c.load_lyrics();
        });
        connect!(self, lyrics.on_jump, |c, line| c.jump_to_line(line as usize));
        connect!(self, lyrics.on_change_offset, |c, ms| c.change_offset(ms.into()));
        connect!(self, lyrics.on_export_offsets, |c| c.export_offsets());
    }

    fn with_lyrics<T>(&self, f: impl FnOnce(Lyrics) -> T) -> Option<T> {
        self.ui.upgrade().map(|ui| f(ui.global::<Lyrics>()))
    }

    pub fn show_lyrics(&self, shown: bool) {
        self.with_lyrics(|l| l.set_shown(shown));
        self.load_lyrics();
    }

    /// Closes what is in front of the page: the lyrics and, in a small window, the player and the lists.
    pub fn uncover_page(&self) {
        self.show_lyrics(false);
        self.with_app(|app| {
            app.set_player_open(false);
            app.set_lists_open(false);
        });
    }

    /// Looks for the current track's lyrics, if they are shown and aren't there yet.
    pub(super) fn load_lyrics(&self) {
        if self.with_lyrics(|l| l.get_shown()) != Some(true) {
            return;
        }
        let track = self.listening.borrow().song().cloned();
        let id = track.as_ref().map(|t| t.id);
        if id.is_some() && *self.lyrics.track.borrow() == id {
            return;
        }
        *self.lyrics.track.borrow_mut() = id;
        let ticket = self.lyrics.asked.next();
        let Some(track) = track else { return self.set_lyrics(Ok(None)) };
        self.lyrics.lyrics.take();
        let id = track.id;
        self.with_lyrics(|l| l.set_state(LyricsState::Loading));
        self.spawn(
            move |library| {
                let lyrics = library.lyrics(&track);
                let span = lyrics.as_ref().ok().and_then(|l| l.as_ref()?.span());
                let offset = span.map_or(Ok(0), |span| library.db().lyrics_offset(id, span));
                let offset = offset.unwrap_or_else(|e| {
                    log::warn!("the offset of the lyrics can't be read: {e}");
                    0
                });
                (lyrics, offset)
            },
            move |c, (result, offset)| {
                if c.lyrics.asked.is(ticket) {
                    *c.lyrics.offset.borrow_mut() = Arc::new(AtomicI64::new(offset));
                    c.with_lyrics(|l| l.set_offset(offset as i32));
                    c.set_lyrics(result);
                }
            },
        );
    }

    fn set_lyrics(&self, result: Result<Option<kokum_core::Lyrics>>) {
        let (state, lyrics, error) = match result {
            Ok(Some(lyrics)) if lyrics.has_times() => (LyricsState::Timed, Some(lyrics), String::new()),
            Ok(Some(lyrics)) => (LyricsState::Plain, Some(lyrics), String::new()),
            Ok(None) => (LyricsState::None, None, String::new()),
            Err(e) => (LyricsState::Failed, None, sentence(&e)),
        };
        let line = |text: &str| -> SharedString {
            if text.is_empty() && state == LyricsState::Timed { PAUSE } else { text }.into()
        };
        let lines = lyrics.iter().flat_map(|l| &l.lines).map(|l| line(&l.text));
        let lines = ModelRc::new(VecModel::from_iter(lines));
        *self.lyrics.lyrics.borrow_mut() = lyrics;
        self.with_lyrics(|l| {
            l.set_lines(lines);
            l.set_error(error.into());
            l.set_state(state);
        });
        let ms = self.listening.borrow().position_ms();
        self.follow_lyrics(ms);
    }

    /// Marks the line that is sung at this time.
    pub(super) fn follow_lyrics(&self, ms: u64) {
        let lyrics = self.lyrics.lyrics.borrow();
        let Some(lyrics) = lyrics.as_ref() else { return };
        let ms = in_lyrics(ms + AHEAD_MS, self.lyrics.offset());
        let line = lyrics.line_at(ms).map_or(-1, |line| line as i32);
        self.with_lyrics(|l| l.set_current(line));
    }

    fn jump_to_line(&self, line: usize) {
        let lyrics = self.lyrics.lyrics.borrow();
        let ms = lyrics.as_ref().and_then(|l| l.lines.get(line)?.ms);
        if let Some(ms) = ms {
            self.player.seek(ms.saturating_add_signed(self.lyrics.offset()));
        }
    }

    /// Lets the lines of this track begin later or earlier, from now on.
    pub fn change_offset(&self, ms: i64) {
        let Some(track) = *self.lyrics.track.borrow() else { return };
        let Some(span) = self.lyrics.lyrics.borrow().as_ref().and_then(kokum_core::Lyrics::span) else {
            return;
        };
        let ms = ms.clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS);
        let offset = self.lyrics.offset.borrow().clone();
        offset.store(ms, Ordering::Relaxed);
        self.with_lyrics(|l| l.set_offset(ms as i32));
        let position = self.listening.borrow().position_ms();
        self.follow_lyrics(position);
        self.query(
            move |library| {
                let db = library.db();
                db.set_lyrics_offset(track, offset.load(Ordering::Relaxed), span)
            },
            |_, ()| {},
        );
    }

    /// Settings shows how many tracks have an offset.
    pub(super) fn count_offsets(&self) {
        self.query(
            |library| library.db().lyrics_offsets(),
            |c, offsets| {
                c.with_lyrics(|l| l.set_offsets(offsets.len() as i32));
            },
        );
    }

    /// Writes the offsets to a file that the user chooses, for programs that correct the lyrics themselves.
    fn export_offsets(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.lyrics.exporting.replace(true) {
            return;
        }
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Export lyrics offsets")
            .set_file_name("kokum-lyrics-offsets.json")
            .add_filter("JSON", &["json"])
            .set_parent(&ui.window().window_handle())
            .save_file();
        let weak = Rc::downgrade(self);
        let chosen = slint::spawn_local(async move {
            let file = dialog.await;
            let Some(c) = weak.upgrade() else { return };
            c.lyrics.exporting.set(false);
            if let Some(file) = file {
                c.write_offsets(file.path().to_owned());
            }
        });
        if chosen.is_err() {
            self.lyrics.exporting.set(false);
        }
    }

    fn write_offsets(&self, path: PathBuf) {
        self.query(
            move |library| {
                let offsets = library.db().lyrics_offsets()?;
                kokum_core::lyrics::export(&offsets, &path)?;
                Ok((offsets.len(), path))
            },
            |c, (count, path)| {
                let tracks = if count == 1 { "1 track" } else { &format!("{count} tracks") };
                c.message(&format!("Saved the offsets of {tracks} to {}", path.display()));
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_positive_offset_shows_the_lines_later() {
        let lyrics = kokum_core::Lyrics::parse("[00:01.00]a\n[00:02.00]b").unwrap();
        let line = |ms, offset| lyrics.line_at(in_lyrics(ms, offset));
        assert_eq!([line(2000, 0), line(2000, 500), line(2500, 500)], [Some(1), Some(0), Some(1)]);
        assert_eq!([line(1500, -500), line(500, -500)], [Some(1), Some(0)]);
        // Before the track begins.
        assert_eq!(line(200, 500), None);
    }
}
