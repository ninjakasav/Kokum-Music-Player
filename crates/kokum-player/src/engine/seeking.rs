//! Going to another place in the current track.

use kokum_core::StreamSource;

use super::loading::Way;
use super::{Engine, try_mpv};
use crate::Event;

impl Engine {
    /// Silent as well while it can't go on where the user wants.
    pub(super) fn hold(&self) {
        let paused = self.paused || self.loading.waits();
        try_mpv("pause", self.mpv.set_property("pause", paused));
    }

    pub(super) fn go_to_target(&mut self) {
        if let Some(ms) = self.loading.next_step(&self.mpv) {
            self.go_to(ms);
            self.hold();
        }
    }

    fn go_to(&mut self, ms: u64) {
        let ms = ms.saturating_sub(self.loading.begins());
        let seconds = format!("{:.3}", ms as f64 / 1000.0);
        self.sound.settle(&self.mpv);
        try_mpv("seek", self.mpv.command("seek", &[&seconds, "absolute"]));
        self.sound.forget_levels();
    }

    pub(super) fn seek(&mut self, ms: u64) {
        if self.resume.is_some() && !self.live() {
            let duration_ms = self.duration_ms();
            self.resume = Some(ms.min(duration_ms));
            (self.on_event)(Event::Position { ms: ms.min(duration_ms), duration_ms });
            return;
        }
        if self.entry.is_some() && !self.live() {
            if !self.loaded {
                self.pending_seek = Some(ms);
                return;
            }
            match self.loading.way(&self.mpv, ms, self.source.part.is_some()) {
                Way::Now => self.go_to(ms),
                Way::Wait => {}
                Way::OpenAgain => self.open_again(ms),
            }
            self.hold();
            let duration_ms = self.duration_ms();
            (self.on_event)(Event::Position { ms: ms.min(duration_ms), duration_ms });
        }
    }

    /// Opens the current track's stream once more: from there on, if the server can do that.
    fn open_again(&mut self, ms: u64) {
        let seconds = ms / 1000;
        let part = if seconds > 0 { self.source.starting_at(seconds) } else { None };
        let begins = if part.is_some() { seconds * 1000 } else { 0 };
        let source = StreamSource {
            location: part.unwrap_or_else(|| self.source.location.clone()),
            headers: self.source.headers.clone(),
            gain: self.source.gain,
            part: None,
        };
        self.sound.forget_levels();
        match self.load(&source, "replace", false) {
            Ok(entry) => {
                self.entry = Some(entry);
                self.preloaded = None;
                self.loaded = false;
                self.pending_seek = (ms >= begins + 1000).then_some(ms);
                self.loading.open_at(begins);
            }
            Err(e) => log::warn!("the stream wasn't opened again: {e}"),
        }
    }

    pub(super) fn position_ms(&self) -> u64 {
        if let Some(ms) = self.resume.or(self.pending_seek).or(self.loading.target()) {
            return ms;
        }
        self.loading.begins() + self.seconds("time-pos")
    }
}
