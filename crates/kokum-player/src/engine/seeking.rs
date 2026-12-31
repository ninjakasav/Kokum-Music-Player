//! Going to another place in the current track.

use super::loading::Way;
use super::{Engine, try_mpv};
use crate::Event;

impl Engine {
    /// Silent as well while it can't go on where the user wants.
    pub(super) fn hold(&self) {
        let paused = self.paused || self.loading.target().is_some();
        try_mpv("pause", self.mpv.set_property("pause", paused));
    }

    pub(super) fn go_to_target(&mut self) {
        if let Some(ms) = self.loading.next_step(&self.mpv) {
            self.go_to(ms);
            self.hold();
        }
    }

    fn go_to(&mut self, ms: u64) {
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
            match self.loading.way(&self.mpv, ms) {
                Way::Now => self.go_to(ms),
                Way::Wait => {}
                Way::OpenAgain => {
                    self.start(self.queue.position());
                    self.pending_seek = Some(ms);
                    return;
                }
            }
            self.hold();
            let duration_ms = self.duration_ms();
            (self.on_event)(Event::Position { ms: ms.min(duration_ms), duration_ms });
        }
    }

    pub(super) fn position_ms(&self) -> u64 {
        if let Some(ms) = self.resume.or(self.loading.target()) {
            return ms;
        }
        (self.mpv.get_property::<f64>("time-pos").unwrap_or(0.0).max(0.0) * 1000.0) as u64
    }
}
