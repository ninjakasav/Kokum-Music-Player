//! What plays: starting a list, Autoplay, a track's menu, shuffle, repeat and volume.

use std::time::Duration;

use kokum_core::LibraryTrack;
use kokum_player::Repeat;
use slint::ComponentHandle;
use slint::platform::{PointerEventButton, WindowEvent};

use super::playlists::existing;
use super::texts::{queued_note, unreachable_note};
use super::{Controller, MUTED, REPEAT, VOLUME, post};
use crate::choice::{Choice, yes_or_no};
use crate::{App, RepeatMode, TrackAction, TrackList};

/// The volume after unmuting when it was at zero.
const AUDIBLE: f32 = 0.3;

impl Controller {
    pub(super) fn play(&self, list: TrackList, row: usize) {
        match list {
            TrackList::Queue => self.player.jump(row),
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
        self.autoplay.borrow_mut().restart(!has_an_order);
        if has_an_order {
            self.player.play(tracks, row);
        } else {
            // Autoplay finds the rest as soon as it plays.
            self.player.play(vec![tracks.swap_remove(row)], 0);
        }
    }

    /// Looks for more tracks if the queue is about to end.
    pub(super) fn extend_queue(&self) {
        // A queue that waits for its first track isn't about to end.
        if self.listening.borrow().track().is_none() {
            return;
        }
        let Some(request) = self.autoplay.borrow().request(&self.queue.borrow(), self.repeats()) else {
            return;
        };
        self.autoplay.borrow_mut().pending = true;
        let after = request.after;
        self.spawn(
            move |library| library.autoplay(&request.seeds, &request.heard, request.count),
            move |c, found| {
                c.autoplay.borrow_mut().pending = false;
                if c.queue.borrow().last().map(|t| t.id) != Some(after) {
                    // It has changed meanwhile.
                    return c.extend_queue();
                }
                match found {
                    Ok(tracks) if tracks.is_empty() || !c.autoplay.borrow().is_on() => {}
                    Ok(tracks) => {
                        c.autoplay.borrow_mut().offered(&tracks);
                        c.player.extend(tracks, after);
                    }
                    Err(e) => log::warn!("Autoplay found nothing: {e}"),
                }
            },
        );
    }

    fn repeats(&self) -> bool {
        self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_repeat() != RepeatMode::Off)
    }

    /// Takes out what Autoplay added and nobody has heard yet.
    fn drop_autoplay(&self) {
        let waiting = self.autoplay.borrow().waiting(&self.queue.borrow());
        if !waiting.is_empty() {
            self.player.remove_upcoming(waiting);
        }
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
        if !next && !self.repeats() {
            // The user's own tracks come before those, and others follow.
            self.drop_autoplay();
        }
        tracks.iter().for_each(|t| self.autoplay.borrow_mut().adopt(t.id));
        self.player.add(tracks, next);
    }

    pub(super) fn toggle_shuffle(&self) {
        self.with_app(|app| {
            let on = !app.get_shuffle();
            app.set_shuffle(on);
            self.player.set_shuffle(on);
        });
    }

    pub(super) fn cycle_repeat(&self) {
        self.with_app(|app| {
            let mode = match app.get_repeat() {
                RepeatMode::Off => RepeatMode::All,
                RepeatMode::All => RepeatMode::One,
                RepeatMode::One => RepeatMode::Off,
            };
            app.set_repeat(mode);
            self.player.set_repeat(repeat(mode));
            self.save(vec![(REPEAT, mode.name().into())]);
        });
        self.follow_sleep();
        self.extend_queue();
    }

    pub(super) fn set_volume(&self, volume: f32) {
        self.player.set_volume(volume);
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

pub(super) fn repeat(mode: RepeatMode) -> Repeat {
    match mode {
        RepeatMode::Off => Repeat::Off,
        RepeatMode::All => Repeat::All,
        RepeatMode::One => Repeat::One,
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
