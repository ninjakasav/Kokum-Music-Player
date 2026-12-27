//! The sleep timer: the moon button and what it does to the player.

use std::cell::Cell;
use std::rc::Rc;

use slint::ComponentHandle;

use super::{Controller, post};
use crate::sleep::{SleepTimer, Step, clock};
use crate::{App, MainWindow, RepeatMode, Sleep, SleepUntil};

#[derive(Default)]
pub(super) struct SleepState {
    timer: Cell<SleepTimer>,
    /// The player was told to stop after the track.
    stops: Cell<bool>,
    fades: Cell<bool>,
    /// Until it looks at the clock again.
    tick: slint::Timer,
}

impl Controller {
    pub(super) fn connect_sleep(self: &Rc<Self>, ui: &MainWindow) {
        let sleep = ui.global::<Sleep>();
        connect!(self, sleep.on_after_minutes, |c, minutes| c.sleep_after(minutes as u64));
        connect!(self, sleep.on_until, |c, until| {
            c.set_sleep(match until {
                SleepUntil::Off => SleepTimer::Off,
                SleepUntil::Track => SleepTimer::AfterTrack,
                SleepUntil::Album => SleepTimer::AfterAlbum,
            });
        });
    }

    pub fn sleep_after(&self, minutes: u64) {
        self.set_sleep(SleepTimer::after_minutes(minutes, clock()));
    }

    fn set_sleep(&self, timer: SleepTimer) {
        self.sleep.timer.set(timer);
        self.fade(None);
        self.follow_sleep();
        self.sleep_tick();
    }

    /// The queue has changed, or another track is the current one.
    pub(super) fn follow_sleep(&self) {
        let repeat = self.ui.upgrade().map(|ui| ui.global::<App>().get_repeat());
        let stops = self.sleep.timer.get().stops_after(&self.queue.borrow(), repeat == Some(RepeatMode::One));
        if self.sleep.stops.replace(stops) != stops {
            self.player.stop_after_track(stops);
        }
    }

    /// The music has ended, which is what a track or an album was waited for.
    pub(super) fn sleep_stopped(&self) {
        if matches!(self.sleep.timer.get(), SleepTimer::AfterTrack | SleepTimer::AfterAlbum) {
            self.set_sleep(SleepTimer::Off);
        }
    }

    fn sleep_tick(&self) {
        let (timer, now) = (self.sleep.timer.get(), clock());
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Sleep>().set_text(timer.text(now).into());
        }
        let Some(step) = timer.step(now) else { return self.sleep.tick.stop() };
        match step {
            Step::Wait => {}
            Step::Fade(loudness) => self.fade(Some(loudness)),
            Step::End => {
                self.player.set_paused(true);
                // Only now, so that nothing gets loud again.
                return self.set_sleep(SleepTimer::Off);
            }
        }
        self.sleep.tick.start(slint::TimerMode::SingleShot, step.pause(), || post(|c| c.sleep_tick()));
    }

    /// `None` for as loud as usual.
    fn fade(&self, loudness: Option<f32>) {
        if self.sleep.fades.replace(loudness.is_some()) || loudness.is_some() {
            self.player.set_fade(loudness.unwrap_or(1.0));
        }
    }
}
