//! What the player reports: the current track, its cover, and when it counts as played.

use std::rc::Rc;

use kokum_core::{LibraryTrack, PlaybackReport};
use kokum_player::Event;
use slint::{ComponentHandle, Image};

use super::{Controller, Listening};
use crate::art;
use crate::model::{ItemModel, Rows, time, track_item};
use crate::{App, Item, Page};

/// A play counts after half the track or four minutes, as scrobblers do.
const PLAYED_MS: u64 = 4 * 60 * 1000;
/// Whoever leaves a track earlier doesn't want more like it.
const SKIPPED_MS: u64 = 20 * 1000;

impl Controller {
    pub(super) fn player_event(self: &Rc<Self>, event: Event) {
        let changes_tray = !matches!(event, Event::Position { .. } | Event::Levels(_) | Event::Failed { .. });
        match event {
            Event::Queue { upcoming } => {
                let upcoming: Vec<_> = upcoming.into_iter().map(|t| self.current_station(t)).collect();
                if upcoming.is_empty() {
                    self.clear_player();
                }
                if let Some(next) = upcoming.get(1).cloned() {
                    let disk = self.artwork.disk().clone();
                    self.spawn(move |library| art::prepare(library, &disk, &next), |_, ()| {});
                }
                let model = ItemModel::new(Rows::Tracks(upcoming.clone()), &self.artwork);
                self.with_app(|app| app.set_queue(model.into()));
                self.autoplay.borrow_mut().queue_changed(&upcoming);
                let added = self.autoplay.borrow().waiting(&upcoming).len();
                self.with_app(|app| app.set_autoplay_count(added as i32));
                *self.queue.borrow_mut() = upcoming;
                self.extend_queue();
            }
            Event::Changed(snapshot) => {
                *self.snapshot.borrow_mut() = Some(snapshot);
                self.save_queue();
            }
            Event::Restored { track, ms } => self.restored(self.current_station(track), ms),
            Event::Started(track) => self.track_started(self.current_station(track)),
            Event::Position { ms, duration_ms } => self.position(ms, duration_ms),
            Event::Levels(levels) => self.show_levels(&levels),
            Event::Paused(paused) => {
                self.with_app(|app| app.set_playing(!paused && app.get_has_track()));
                self.update_media(Some(!paused));
                if paused {
                    self.save_queue();
                }
            }
            Event::Stopped => {
                self.listening.borrow_mut().ended = true;
                self.save_queue();
                self.with_app(|app| app.set_playing(false));
                self.update_media(None);
            }
            Event::StreamTitle(title) => self.stream_title(&title),
            Event::Failed { track, reason } if track.is_radio() => {
                self.message(&format!("Couldn\u{2019}t play \u{201c}{}\u{201d}: {reason}", track.title));
            }
            Event::Failed { track, reason } => {
                self.message(&format!("Skipped \u{201c}{}\u{201d}: {reason}", track.title));
            }
        }
        if changes_tray {
            self.update_tray();
        }
    }

    fn clear_player(&self) {
        *self.listening.borrow_mut() = Listening::default();
        self.cover_accent.set(None);
        self.follow_cover();
        self.with_app(|app| {
            app.set_has_track(false);
            app.set_live(false);
            app.set_has_backdrop(false);
            app.set_now(Item::default());
            app.set_position_ms(0.0);
            app.set_duration_ms(0.0);
            app.set_position_text(time(0).into());
            app.set_duration_text(time(0).into());
        });
    }

    /// The station stays in the title, and its song takes the artist's place.
    fn stream_title(&self, song: &str) {
        let Some(station) = self.listening.borrow().track.clone().filter(LibraryTrack::is_radio) else {
            return;
        };
        let song = if song.trim().is_empty() { &station.artist } else { song.trim() };
        self.with_app(|app| {
            let mut now = app.get_now();
            now.subtitle = song.into();
            app.set_now(now);
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(&LibraryTrack { artist: song.into(), ..station });
        }
    }

    pub(super) fn update_media(&self, playing: Option<bool>) {
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.state(playing, self.listening.borrow().position_ms);
        }
    }

    fn track_started(&self, track: LibraryTrack) {
        let changed = self.listening.borrow().track.as_ref().map(|t| t.id) != Some(track.id);
        self.with_app(|app| {
            app.set_now(self.item_now(&track));
            app.set_live(track.is_radio());
            app.set_has_track(true);
            app.set_playing(true);
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(&track);
        }
        if !track.is_radio() {
            let last = self.listening.borrow();
            let skipped = last.track.as_ref().filter(|_| !last.counted && last.heard_ms < SKIPPED_MS);
            self.autoplay.borrow_mut().started(track.id, skipped.map(|t| t.id));
        }
        *self.listening.borrow_mut() = Listening { track: Some(track.clone()), ..Listening::default() };
        self.update_media(Some(true));

        let id = track.id;
        self.load_cover(track.clone());
        // The queue's copy may be older than the last change.
        self.tracks_changed(vec![id]);
        self.report(track, PlaybackReport::Started);
        if changed && self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_page() == Page::Home) {
            self.refresh_home(false);
        }
    }

    /// With the thumbnail, if it is there, until the large cover is.
    pub(super) fn item_now(&self, track: &LibraryTrack) -> Item {
        let mut item = track_item(track);
        if let Some(image) = self.artwork.thumb(track) {
            item.art = image;
            item.has_art = true;
        }
        item
    }

    pub(super) fn load_cover(&self, track: LibraryTrack) {
        let (id, disk) = (track.id, self.artwork.disk().clone());
        self.spawn(
            move |library| art::cover(library, &disk, &track),
            move |c, cover| c.show_cover(id, cover),
        );
    }

    fn show_cover(&self, id: i64, cover: Option<art::Cover>) {
        if self.listening.borrow().track.as_ref().map(|t| t.id) != Some(id) {
            return;
        }
        self.cover_accent.set(cover.as_ref().and_then(|c| c.accent));
        self.follow_cover();
        self.with_app(|app| {
            app.set_has_backdrop(cover.is_some());
            let now = app.get_now();
            let [top, bottom] = match &cover {
                Some(cover) => cover.colors.map(|[r, g, b]| slint::Color::from_rgb_u8(r, g, b)),
                None => [now.top, now.bottom],
            };
            app.set_visual_top(top);
            app.set_visual_bottom(bottom);
            if let Some(art::Cover { image: cover, backdrop, .. }) = cover {
                let mut now = app.get_now();
                now.art = Image::from_rgba8(cover);
                now.has_art = true;
                app.set_now(now);
                app.set_backdrop(Image::from_rgba8(backdrop));
            }
        });
    }

    pub(super) fn position(&self, ms: u64, duration_ms: u64) {
        self.with_app(|app| {
            app.set_position_ms(ms as f32);
            app.set_duration_ms(duration_ms as f32);
            app.set_position_text(time(ms).into());
            app.set_duration_text(if app.get_live() { "Live".into() } else { time(duration_ms).into() });
        });
        let mut listening = self.listening.borrow_mut();
        // Seeking isn't listening: only small steps forward count.
        let step = ms.saturating_sub(listening.position_ms);
        listening.position_ms = ms;
        if step < 2000 {
            listening.heard_ms += step;
        }
        if !listening.counted && duration_ms > 0 && listening.heard_ms >= PLAYED_MS.min(duration_ms / 2) {
            listening.counted = true;
            if let Some(track) = listening.track.clone() {
                drop(listening);
                self.report(track, PlaybackReport::Played);
            }
        }
    }

    fn report(&self, track: LibraryTrack, report: PlaybackReport) {
        if track.is_radio() {
            return;
        }
        let id = track.id;
        self.spawn(
            move |library| library.report_playback(&track, report),
            move |c, result| {
                if let Err(e) = result {
                    log::warn!("playback wasn't reported: {e}");
                }
                if report == PlaybackReport::Played {
                    c.tracks_changed(vec![id]);
                    if c.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_page() == Page::Home) {
                        c.refresh_home(false);
                    }
                }
            },
        );
    }
}
