//! What plays: starting a list, Autoplay, a track's menu, shuffle, repeat and volume.

use std::time::Duration;

use kokum_core::LibraryTrack;
use kokum_player::Repeat;
use slint::ComponentHandle;
use slint::platform::{PointerEventButton, WindowEvent};

use super::playlists::existing;
use super::texts::{queued_note, unreachable_note};
use super::{Controller, MUTED, VOLUME, post};
use crate::choice::yes_or_no;
use crate::{App, RepeatMode, TrackAction, TrackList};

/// The volume after unmuting when it was at zero.
const AUDIBLE: f32 = 0.3;

impl Controller {
    pub(super) fn play(&self, list: TrackList, row: usize) {
        match list {
            TrackList::Queue => self.player().jump(row),
            TrackList::Page => self.play_from(self.browser.tracks(), row, self.browser.has_an_order()),
            TrackList::Expanded => {
                let tracks = self.expanded.borrow().tracks();
                self.play_from(tracks, row, false);
            }
        }
    }

    pub(super) fn play_in_section(&self, section: usize, row: usize) {
        let tracks = self.sections.borrow().get(section).map(|s| s.model.tracks());
        self.play_from(tracks.unwrap_or_default(), row, false);
    }

    /// Those that have an order are heard in it; otherwise Autoplay goes on from the one track.
    pub(super) fn play_from(&self, mut tracks: Vec<LibraryTrack>, row: usize, has_an_order: bool) {
        if row >= tracks.len() {
            return;
        }
        if !self.can_play(&tracks[row]) {
            self.message(&unreachable_note(&tracks[row]));
            // Perhaps it is back.
            return self.look_for(tracks[row].source_id);
        }
        // The others would only be skipped, one by one.
        let row = tracks[..row].iter().filter(|t| self.can_play(t)).count();
        tracks.retain(|t| self.can_play(t));
        self.playback.play(tracks, row, has_an_order);
    }

    /// From a track's menu, or for all that are selected.
    pub(super) fn track_action(&self, action: TrackAction, ids: Vec<i64>) {
        self.query(
            move |library| Ok(existing(library, &ids)),
            move |c, tracks| match action {
                _ if tracks.is_empty() => {}
                TrackAction::Favorite => {
                    let favorite = !tracks.iter().all(|t| t.favorite);
                    c.set_favorites(tracks, favorite);
                }
                TrackAction::PlayNext | TrackAction::PlayLast => {
                    c.add_to_queue(tracks, action == TrackAction::PlayNext);
                }
                TrackAction::KeepOffline => c.keep_tracks(tracks),
                TrackAction::RemoveFromPlaylist => c.remove_from_playlist(&tracks),
            },
        );
    }

    fn add_to_queue(&self, tracks: Vec<LibraryTrack>, next: bool) {
        self.message(&queued_note(&tracks, next));
        self.playback.add(tracks, next);
    }

    pub(super) fn toggle_shuffle(&self) {
        self.with_app(|app| {
            let on = !app.get_shuffle();
            app.set_shuffle(on);
            self.player().set_shuffle(on);
        });
    }

    pub(super) fn cycle_repeat(&self) {
        self.with_app(|app| {
            let repeat = match self.playback.repeat() {
                Repeat::Off => Repeat::All,
                Repeat::All => Repeat::One,
                Repeat::One => Repeat::Off,
            };
            app.set_repeat(repeat_mode(repeat));
            self.playback.set_repeat(repeat);
        });
        self.follow_sleep();
    }

    pub(super) fn set_volume(&self, volume: f32) {
        self.player().set_volume(volume);
        self.update_tray();
        self.volume_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(1), || {
            post(|c| c.save(c.volume()));
        });
    }

    /// Off, or back to the volume from before.
    pub fn toggle_mute(&self) {
        self.with_app(|app| {
            let (muted, volume) = after_click(app.get_muted(), app.get_volume());
            app.set_muted(muted);
            app.set_mute_notice(false);
            app.set_volume(volume);
            self.set_volume(if muted { 0.0 } else { volume });
        });
    }

    /// The volume, as it is saved.
    pub(super) fn volume(&self) -> Vec<(&'static str, String)> {
        let Some(ui) = self.ui.upgrade() else { return Vec::new() };
        let app = ui.global::<App>();
        vec![(VOLUME, app.get_volume().to_string()), (MUTED, yes_or_no(app.get_muted()).into())]
    }

    /// For the demo: a right click on a track, then on "Add to playlist".
    pub fn show_track_menu(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let click = |x, y, button| {
            let position = slint::LogicalPosition::new(x, y);
            for event in [
                WindowEvent::PointerMoved { position },
                WindowEvent::PointerPressed { position, button },
                WindowEvent::PointerReleased { position, button },
            ] {
                ui.window().dispatch_event(event);
            }
        };
        click(300.0, 455.0, PointerEventButton::Right);
        click(340.0, 455.0 + 5.0 * 28.0, PointerEventButton::Left);
    }
}

pub(super) fn repeat_mode(repeat: Repeat) -> RepeatMode {
    match repeat {
        Repeat::Off => RepeatMode::Off,
        Repeat::All => RepeatMode::All,
        Repeat::One => RepeatMode::One,
    }
}

/// Whether it is muted, and the volume, after a click on the icon.
fn after_click(muted: bool, volume: f32) -> (bool, f32) {
    let silent = muted || volume <= 0.0;
    // With the slider at its start, there is no volume to go back to.
    (!silent, if volume <= 0.0 { AUDIBLE } else { volume })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_mutes_and_brings_the_volume_back() {
        let (muted, volume) = after_click(false, 0.65);
        assert_eq!((muted, volume), (true, 0.65));
        assert_eq!(after_click(muted, volume), (false, 0.65));
    }

    #[test]
    fn there_is_sound_after_unmuting_at_zero() {
        assert_eq!(after_click(false, 0.0), (false, AUDIBLE));
        assert_eq!(after_click(true, 0.0), (false, AUDIBLE));
    }
}
