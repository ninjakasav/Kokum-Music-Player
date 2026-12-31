//! The sleep timer: fades the music out, or ends it after a track or an album.

use std::sync::Arc;
use std::time::{Duration, Instant};

use kokum_core::locked;
use kokum_player::Repeat;

use super::{Input, Notice, Playback, Shared, State};
use crate::sleep::{SleepTimer, Step, clock};

#[derive(Default)]
pub(super) struct Sleep {
    timer: SleepTimer,
    /// The player was told to stop after the track.
    stops: bool,
    fades: bool,
}

impl Playback {
    pub fn set_sleep(&self, timer: SleepTimer) {
        self.0.set_sleep(timer);
    }
}

impl Shared {
    fn set_sleep(&self, timer: SleepTimer) {
        {
            let mut state = locked(&self.state);
            state.sleep.timer = timer;
            self.fade(&mut state, None);
            self.follow_sleep(&mut state);
        }
        // Its thread may be waiting for something later.
        let _ = self.inputs.send(Input::Sleep);
    }

    /// The queue, what repeats, or the timer has changed.
    pub(super) fn follow_sleep(&self, state: &mut State) {
        let stops = state.sleep.timer.stops_after(&state.queue, state.repeat == Repeat::One);
        if std::mem::replace(&mut state.sleep.stops, stops) != stops {
            self.player.stop_after_track(stops);
        }
    }

    /// The music has ended, which is what a track or an album was waited for.
    pub(super) fn sleep_stopped(&self) {
        let timer = locked(&self.state).sleep.timer;
        if matches!(timer, SleepTimer::AfterTrack | SleepTimer::AfterAlbum) {
            self.set_sleep(SleepTimer::Off);
        }
    }

    /// Does what is due, and returns when to look again.
    pub(super) fn sleep_tick(self: &Arc<Self>) -> Option<Instant> {
        let now = clock();
        let (text, pause) = {
            let mut state = locked(&self.state);
            let step = state.sleep.timer.step(now);
            match step {
                Some(Step::Fade(loudness)) => self.fade(&mut state, Some(loudness)),
                Some(Step::End) => {
                    self.player.set_paused(true);
                    state.sleep.timer = SleepTimer::Off;
                    // Only now, so that nothing gets loud again.
                    self.fade(&mut state, None);
                }
                Some(Step::Wait) | None => {}
            }
            let pause = step.filter(|step| *step != Step::End).map(|step| step.pause());
            (state.sleep.timer.text(now), pause)
        };
        (self.tell)(Notice::Sleep(text));
        pause.map(|pause: Duration| Instant::now() + pause)
    }

    /// `None` for as loud as usual.
    fn fade(&self, state: &mut State, loudness: Option<f32>) {
        if std::mem::replace(&mut state.sleep.fades, loudness.is_some()) || loudness.is_some() {
            self.player.set_fade(loudness.unwrap_or(1.0));
        }
    }
}
