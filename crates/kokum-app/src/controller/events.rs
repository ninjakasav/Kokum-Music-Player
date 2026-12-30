//! What the player reports: the current track, its cover, and when it counts as played.

use std::rc::Rc;

use kokum_core::{LibraryTrack, PlaybackReport, now};
use kokum_player::Event;
use slint::{Image, Model};

use super::Controller;
use crate::art;
use crate::listening::Listening;
use crate::model::{ItemModel, Rows, time, track_item};
use crate::{Item, Page, TrackList};

impl Controller {
    pub(super) fn player_event(self: &Rc<Self>, event: Event) {
        let changes_tray = !matches!(
            event,
            Event::Position { .. }
                | Event::Levels(_)
                | Event::Devices(_)
                | Event::Speakers(_)
                | Event::Failed { .. }
        );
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
                self.show_queue(&upcoming);
                self.autoplay.borrow_mut().queue_changed(&upcoming);
                let added = self.autoplay.borrow().waiting(&upcoming).len();
                self.with_app(|app| app.set_autoplay_count(added as i32));
                *self.queue.borrow_mut() = upcoming;
                self.follow_sleep();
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
            Event::Devices(devices) => self.show_devices(devices),
            Event::Speakers(speakers) => self.show_speakers(speakers),
            Event::Paused(paused) => {
                self.with_app(|app| app.set_playing(!paused && app.get_has_track()));
                self.update_media(Some(!paused));
                if paused {
                    self.save_queue();
                }
            }
            Event::Stopped => self.stopped(),
            Event::StreamTitle(title) => self.stream_title(&title),
            Event::Failed { track, reason } if track.is_radio() => {
                self.message(&format!("Couldn\u{2019}t play \u{201c}{}\u{201d}: {reason}", track.title));
            }
            // One message about the source is enough.
            Event::Failed { track, .. } if !self.can_play(&track) => {}
            Event::Failed { track, reason } => {
                self.message(&format!("Skipped \u{201c}{}\u{201d}: {reason}", track.title));
                self.look_for(track.source_id);
            }
        }
        if changes_tray {
            self.update_tray();
        }
    }

    fn stopped(&self) {
        self.listening.borrow_mut().end();
        self.save_queue();
        self.with_app(|app| app.set_playing(false));
        self.update_media(None);
        self.sleep_stopped();
    }

    /// With as many tracks as before, the list keeps its scroll position.
    fn show_queue(&self, upcoming: &[LibraryTrack]) {
        self.with_app(|app| {
            let shown = app.get_queue();
            let model = shown.as_any().downcast_ref::<ItemModel>();
            if !model.is_some_and(|m| m.replace_tracks(upcoming)) {
                app.set_queue(ItemModel::new(Rows::Tracks(upcoming.to_vec()), &self.artwork).into());
            }
        });
        self.keep_selection(TrackList::Queue);
    }

    fn clear_player(&self) {
        *self.listening.borrow_mut() = Listening::default();
        self.load_lyrics();
        self.cover_color(None);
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
        let Some(station) = self.listening.borrow().station().cloned() else {
            return;
        };
        let song = if song.trim().is_empty() { &station.artist } else { song.trim() };
        self.with_app(|app| {
            let mut now = app.get_now();
            now.subtitle = song.into();
            app.set_now(now);
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            let cover = self.artwork.disk().cover(&station);
            media.track(&LibraryTrack { artist: song.into(), ..station }, cover);
        }
    }

    pub(super) fn update_media(&self, playing: Option<bool>) {
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.state(playing, self.listening.borrow().position_ms());
        }
    }

    fn track_started(&self, track: LibraryTrack) {
        let changed = self.listening.borrow().id() != Some(track.id);
        self.show_now(&track, true);
        if !track.is_radio() {
            let skipped = self.listening.borrow().skipped();
            self.autoplay.borrow_mut().started(track.id, skipped);
        }
        *self.listening.borrow_mut() = Listening::to(track.clone(), 0);
        self.load_lyrics();
        self.update_media(Some(true));

        let id = track.id;
        self.load_cover(track.clone());
        // The queue's copy may be older than the last change.
        self.tracks_changed(vec![id]);
        self.report(track, PlaybackReport::Started);
        if changed && self.is_on(Page::Home) {
            self.refresh_home(false);
        }
    }

    /// Shows the current track here and in the system's controls.
    pub(super) fn show_now(&self, track: &LibraryTrack, playing: bool) {
        self.with_app(|app| {
            app.set_now(self.item_now(track));
            app.set_live(track.is_radio());
            app.set_has_track(true);
            app.set_playing(playing);
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(track, self.artwork.disk().cover(track));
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

    /// For the system's controls, now that it is on disk.
    fn tell_cover(&self) {
        let file = self.listening.borrow().track().and_then(|t| self.artwork.disk().cover(t));
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.cover(file);
        }
    }

    fn show_cover(&self, id: i64, cover: Option<art::Cover>) {
        if self.listening.borrow().id() != Some(id) {
            return;
        }
        self.tell_cover();
        self.cover_color(cover.as_ref().and_then(|c| c.accent));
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
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.moved(ms);
        }
        self.follow_lyrics(ms);
        let played = self.listening.borrow_mut().moved(ms, duration_ms);
        if let Some(track) = played {
            self.report(track, PlaybackReport::Played { at: now() });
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
                if matches!(report, PlaybackReport::Played { .. }) {
                    c.tracks_changed(vec![id]);
                    c.refresh_smart();
                    if c.is_on(Page::Home) {
                        c.refresh_home(false);
                    }
                    if c.is_on(Page::Stats) {
                        c.refresh_stats();
                    }
                    if c.is_on(Page::Settings) {
                        c.refresh_history();
                    }
                }
            },
        );
    }
}
