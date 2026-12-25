//! The queue and the place in it, kept for the next start.

use kokum_core::LibraryTrack;
use kokum_player::Repeat;

use super::{Controller, Listening, REPEAT, VOLUME};
use crate::saved::{self, Place};
use crate::{Page, RepeatMode};

const QUEUE: &str = "queue";
const PLACE: &str = "queue-place";

impl Controller {
    pub(super) fn restore_playback(&self) {
        self.with_app(|app| {
            let volume = self.saved(VOLUME).and_then(|v| v.parse().ok()).filter(|v| (0.0..=1.0).contains(v));
            if let Some(volume) = volume {
                app.set_volume(volume);
            }
            self.player.set_volume(app.get_volume());
            let (mode, repeat) = match self.saved(REPEAT).as_deref() {
                Some("all") => (RepeatMode::All, Repeat::All),
                Some("one") => (RepeatMode::One, Repeat::One),
                _ => (RepeatMode::Off, Repeat::Off),
            };
            app.set_repeat(mode);
            self.player.set_repeat(repeat);
        });
        self.query(
            |library| {
                let db = library.db();
                let Some(text) = db.preference(QUEUE)? else { return Ok(None) };
                let queue: saved::Queue = match serde_json::from_str(&text) {
                    Ok(queue) => queue,
                    Err(e) => {
                        log::warn!("the last queue can't be read: {e}");
                        return Ok(None);
                    }
                };
                let place = db.preference(PLACE)?.and_then(|p| Place::parse(&p)).unwrap_or_default();
                let tracks = db.tracks_by_id(&queue.tracks)?;
                Ok(Some((queue, place, tracks)))
            },
            |c, found| {
                let Some((queue, place, tracks)) = found else { return };
                // The user was faster.
                if c.snapshot.borrow().is_some() {
                    return;
                }
                c.with_app(|app| app.set_shuffle(queue.shuffle));
                c.player.restore(queue.snapshot(place), tracks, place.ms);
                c.autoplay.borrow_mut().restore(queue.autoplay);
            },
        );
    }

    /// Shows the track that waits to be played.
    pub(super) fn restored(&self, track: LibraryTrack, ms: u64) {
        self.with_app(|app| {
            app.set_now(self.item_now(&track));
            app.set_live(track.is_radio());
            app.set_has_track(true);
            app.set_playing(false);
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(&track);
        }
        *self.listening.borrow_mut() =
            Listening { track: Some(track.clone()), position_ms: ms, ..Listening::default() };
        self.position(ms, track.duration_ms);
        self.update_media(Some(false));
        self.load_cover(track);
        if self.page() == Some(Page::Home) {
            self.refresh_home(false);
        }
    }

    /// What has changed of the queue and the place in it since this was last called.
    fn unsaved(&self) -> Vec<(&'static str, String)> {
        let snapshot = self.snapshot.borrow();
        let Some(snapshot) = &*snapshot else { return Vec::new() };
        let listening = self.listening.borrow();
        // It is just being restored.
        if listening.track.is_none() && !snapshot.tracks.is_empty() {
            return Vec::new();
        }
        let ms = if listening.ended { 0 } else { listening.position_ms };
        let place = Place { position: snapshot.position, ms }.text();
        let queue = saved::Queue::new(snapshot, self.autoplay.borrow().save());
        let queue = serde_json::to_string(&queue).unwrap_or_default();
        let mut saved = self.saved_queue.borrow_mut();
        let mut values = Vec::new();
        if saved.0 != queue {
            saved.0.clone_from(&queue);
            values.push((QUEUE, queue));
        }
        if saved.1 != place {
            saved.1.clone_from(&place);
            values.push((PLACE, place));
        }
        values
    }

    pub(super) fn save_queue(&self) {
        let values = self.unsaved();
        if !values.is_empty() {
            self.save(values);
        }
    }

    /// Before Kokum ends, when nothing else would get to it.
    pub(super) fn save_now(&self) {
        let mut values = self.unsaved();
        if self.volume_timer.running() {
            values.push((VOLUME, self.volume()));
        }
        let db = self.library.db();
        if let Err(e) = values.iter().try_for_each(|(key, value)| db.set_preference(key, value)) {
            log::warn!("the queue wasn't saved: {e}");
        }
    }
}
