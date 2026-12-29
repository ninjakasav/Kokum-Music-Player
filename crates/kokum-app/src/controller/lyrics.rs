//! The lyrics of the current track, while they are shown.

use std::cell::RefCell;
use std::rc::Rc;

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

#[derive(Default)]
pub(super) struct LyricsView {
    /// The track whose lyrics are shown or on their way.
    track: RefCell<Option<i64>>,
    lyrics: RefCell<Option<kokum_core::Lyrics>>,
    asked: Latest,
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
        self.with_lyrics(|l| l.set_state(LyricsState::Loading));
        self.spawn(
            move |library| library.lyrics(&track),
            move |c, result| {
                if c.lyrics.asked.is(ticket) {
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
        let line = lyrics.line_at(ms + AHEAD_MS).map_or(-1, |line| line as i32);
        self.with_lyrics(|l| l.set_current(line));
    }

    fn jump_to_line(&self, line: usize) {
        let lyrics = self.lyrics.lyrics.borrow();
        let ms = lyrics.as_ref().and_then(|l| l.lines.get(line)?.ms);
        if let Some(ms) = ms {
            self.player.seek(ms);
        }
    }
}
