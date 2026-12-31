//! Shows what the player reports: the current track, its cover, and that it counts as played.

use std::rc::Rc;

use kokum_core::LibraryTrack;
use kokum_player::Event;
use slint::{Image, Model};

use super::Controller;
use crate::art;
use crate::model::{ItemModel, Rows, time, track_item};
use crate::playback::Notice;
use crate::{Item, Page, TrackList};

impl Controller {
    pub(super) fn notice(self: &Rc<Self>, notice: Notice) {
        match notice {
            Notice::Player(event) => self.player_event(event),
            Notice::Counted(id) => self.counted(id),
            Notice::Shuffled(on) => self.with_app(|app| app.set_shuffle(on)),
            Notice::Sleep(text) => self.show_sleep(&text),
            Notice::Trouble(text) => self.message(&text),
        }
    }

    fn player_event(self: &Rc<Self>, event: Event) {
        let changes_tray = !matches!(
            event,
            Event::Position { .. }
                | Event::Loading(_)
                | Event::Levels(_)
                | Event::Devices(_)
                | Event::Speakers(_)
                | Event::Failed { .. }
        );
        match event {
            Event::Queue { upcoming } => {
                if upcoming.is_empty() {
                    self.clear_player();
                }
                if let Some(next) = upcoming.get(1).cloned() {
                    let disk = self.artwork.disk().clone();
                    self.spawn(move |library| art::prepare(library, &disk, &next), |_, ()| {});
                }
                self.show_queue(&upcoming);
                self.with_app(|app| app.set_autoplay_count(self.playback.autoplayed() as i32));
            }
            Event::Changed(_) => {}
            Event::Restored { track, ms } => self.restored(track, ms),
            Event::Started(track) => self.track_started(track),
            Event::Position { ms, duration_ms } => self.position(ms, duration_ms),
            Event::Levels(levels) => self.show_levels(&levels),
            Event::Devices(devices) => self.show_devices(devices),
            Event::Speakers(speakers) => self.show_speakers(speakers),
            Event::Paused(paused) => {
                self.with_app(|app| app.set_playing(!paused && app.get_has_track()));
                self.update_media(Some(!paused));
            }
            Event::Loading(on) => self.with_app(|app| app.set_loading(on)),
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
        self.with_app(|app| app.set_playing(false));
        self.update_media(None);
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
        self.showing.set(None);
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
        let Some(station) = self.playback.track().filter(LibraryTrack::is_radio) else { return };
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
            media.state(playing, self.playback.position_ms());
        }
    }

    fn track_started(&self, track: LibraryTrack) {
        let changed = self.showing.replace(Some(track.id)) != Some(track.id);
        self.show_now(&track, true);
        self.load_lyrics();
        self.update_media(Some(true));

        let id = track.id;
        self.load_cover(track);
        // The queue's copy may be older than the last change.
        self.tracks_changed(vec![id]);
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
        let file = self.playback.track().and_then(|t| self.artwork.disk().cover(&t));
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.cover(file);
        }
    }

    fn show_cover(&self, id: i64, cover: Option<art::Cover>) {
        if self.showing.get() != Some(id) {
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
    }

    fn counted(&self, id: i64) {
        self.tracks_changed(vec![id]);
        self.refresh_smart();
        if self.is_on(Page::Home) {
            self.refresh_home(false);
        }
        if self.is_on(Page::Stats) {
            self.refresh_stats();
        }
        if self.is_on(Page::Settings) {
            self.refresh_history();
        }
    }
}
