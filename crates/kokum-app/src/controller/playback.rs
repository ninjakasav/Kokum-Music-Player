//! What plays: starting a list, Autoplay, a track's menu, shuffle, repeat and volume.

use std::time::Duration;

use kokum_player::Repeat;
use slint::ComponentHandle;
use slint::platform::{PointerEventButton, WindowEvent};

use super::{Controller, REPEAT, VOLUME, post};
use crate::autoplay;
use crate::{App, RepeatMode, TrackAction};

impl Controller {
    /// See `App.play` for the meaning of `section`.
    pub(super) fn play(&self, section: i32, index: usize) {
        let mut has_an_order = false;
        let mut tracks = match section {
            -1 => return self.player.jump(index),
            -2 => {
                has_an_order = self.list_query.borrow().as_ref().is_some_and(autoplay::has_an_order);
                self.list.borrow().tracks()
            }
            -3 => self.expanded.borrow().tracks(),
            _ => match self.sections.borrow().get(section as usize) {
                Some(section) => section.model.tracks(),
                None => return,
            },
        };
        if index >= tracks.len() {
            return;
        }
        self.autoplay.borrow_mut().restart(!has_an_order);
        if has_an_order {
            self.player.play(tracks, index);
        } else {
            // Autoplay finds the rest as soon as it plays.
            self.player.play(vec![tracks.swap_remove(index)], 0);
        }
    }

    /// Looks for more tracks if the queue is about to end.
    pub(super) fn extend_queue(&self) {
        // A queue that waits for its first track isn't about to end.
        if self.listening.borrow().track.is_none() {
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

    /// From a track's menu.
    pub(super) fn track_action(&self, action: TrackAction, id: i64) {
        self.query(
            move |library| library.db().track(id),
            move |c, track| match action {
                TrackAction::Favorite => {
                    let favorite = !track.favorite;
                    c.set_favorite(track, favorite);
                }
                TrackAction::PlayNext | TrackAction::PlayLast => {
                    let next = action == TrackAction::PlayNext;
                    let place = if next { "plays next" } else { "is at the end of the queue" };
                    c.message(&format!("\u{201c}{}\u{201d} {place}", track.title));
                    if !next && !c.repeats() {
                        // The user's own tracks come before those, and others follow.
                        c.drop_autoplay();
                    }
                    c.autoplay.borrow_mut().adopt(track.id);
                    c.player.add(vec![track], next);
                }
                TrackAction::RemoveFromPlaylist => c.remove_from_playlist(track),
            },
        );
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
            let (mode, repeat) = match app.get_repeat() {
                RepeatMode::Off => (RepeatMode::All, Repeat::All),
                RepeatMode::All => (RepeatMode::One, Repeat::One),
                RepeatMode::One => (RepeatMode::Off, Repeat::Off),
            };
            app.set_repeat(mode);
            self.player.set_repeat(repeat);
            self.save(vec![(REPEAT, repeat_name(mode).into())]);
        });
        self.extend_queue();
    }

    pub(super) fn set_volume(&self, volume: f32) {
        self.player.set_volume(volume);
        self.volume_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(1), || {
            post(|c| c.save(vec![(VOLUME, c.volume())]));
        });
    }

    pub(super) fn volume(&self) -> String {
        self.ui.upgrade().map_or(1.0, |ui| ui.global::<App>().get_volume()).to_string()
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

fn repeat_name(mode: RepeatMode) -> &'static str {
    match mode {
        RepeatMode::Off => "off",
        RepeatMode::All => "all",
        RepeatMode::One => "one",
    }
}
