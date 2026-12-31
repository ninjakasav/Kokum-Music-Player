//! The window on a phone: there is only one, and the system decides about it.

use std::rc::Rc;

use slint::ComponentHandle;

use super::Controller;
use crate::{App, MainWindow};

#[derive(Default)]
pub(super) struct WindowState {}

#[expect(clippy::unused_self, reason = "the desktop's do something")]
impl WindowState {
    pub(super) fn is_hidden(&self, _: &slint::Window) -> bool {
        false
    }

    pub(super) fn remove_tray(&self) {}
}

#[expect(clippy::unused_self, reason = "the desktop's do something")]
impl Controller {
    pub(super) fn connect_window(self: &Rc<Self>, ui: &MainWindow) {
        ui.global::<App>().on_close(|| drop(slint::quit_event_loop()));
    }

    pub(super) fn open_window(&self) -> anyhow::Result<()> {
        if let Some(ui) = self.ui.upgrade() {
            ui.show()?;
        }
        Ok(())
    }

    pub(super) fn refresh_tray(&self) {}

    pub(super) fn update_tray(&self) {}

    /// There is no mini player.
    pub(super) fn leave_mini(&self) {}

    pub fn set_mini(&self, _: bool) {}
}
