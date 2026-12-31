//! Going on as before the last restart: the volume, and the track that waits.

use kokum_core::LibraryTrack;

use super::playback::repeat_mode;
use super::{Controller, MUTED, VOLUME};
use crate::Page;

impl Controller {
    pub(super) fn restore_playback(&self) {
        self.playback.restore();
        self.with_app(|app| {
            let volume = self.saved(VOLUME).and_then(|v| v.parse().ok()).filter(|v| (0.0..=1.0).contains(v));
            if let Some(volume) = volume {
                app.set_volume(volume);
            }
            let muted = self.saved_switch(MUTED, false);
            app.set_muted(muted);
            app.set_mute_notice(muted);
            self.player().set_volume(if muted { 0.0 } else { app.get_volume() });
            app.set_repeat(repeat_mode(self.playback.repeat()));
        });
    }

    /// Shows the track that waits to be played.
    pub(super) fn restored(&self, track: LibraryTrack, ms: u64) {
        self.showing.set(Some(track.id));
        self.show_now(&track, false);
        self.load_lyrics();
        self.position(ms, track.duration_ms);
        self.update_media(Some(false));
        self.load_cover(track);
        if self.is_on(Page::Home) {
            self.refresh_home(false);
        }
    }

    /// Before Kokum ends, when nothing else would get to it.
    pub(super) fn save_now(&self) {
        self.playback.save_now();
        let mut values = if self.volume_timer.running() { self.volume() } else { Vec::new() };
        values.extend(self.unsaved_equalizer());
        let db = self.library.db();
        if let Err(e) = values.iter().try_for_each(|(key, value)| db.set_preference(key, value)) {
            log::warn!("not everything was saved: {e}");
        }
    }
}
