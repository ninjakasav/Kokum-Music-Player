//! The sleep timer's button.

use std::rc::Rc;

use slint::ComponentHandle;

use super::Controller;
use crate::sleep::{SleepTimer, clock};
use crate::{MainWindow, Sleep, SleepUntil};

impl Controller {
    pub(super) fn connect_sleep(self: &Rc<Self>, ui: &MainWindow) {
        let sleep = ui.global::<Sleep>();
        connect!(self, sleep.on_after_minutes, |c, minutes| c.sleep_after(minutes as u64));
        connect!(self, sleep.on_until, |c, until| {
            c.playback.set_sleep(match until {
                SleepUntil::Off => SleepTimer::Off,
                SleepUntil::Track => SleepTimer::AfterTrack,
                SleepUntil::Album => SleepTimer::AfterAlbum,
            });
        });
    }

    pub fn sleep_after(&self, minutes: u64) {
        self.playback.set_sleep(SleepTimer::after_minutes(minutes, clock()));
    }

    pub(super) fn show_sleep(&self, text: &str) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Sleep>().set_text(text.into());
        }
    }
}
