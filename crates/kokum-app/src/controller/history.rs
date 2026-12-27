//! The history of plays, as far as Settings shows it.

use slint::ComponentHandle;

use super::Controller;
use super::texts::history_note;
use crate::{Dialog, History, Item};

impl Controller {
    pub(super) fn refresh_history(&self) {
        self.query(
            |library| library.db().history_len(),
            |c, plays| {
                if let Some(ui) = c.ui.upgrade() {
                    ui.global::<History>().set_plays(plays as i32);
                }
            },
        );
    }

    pub fn ask_to_delete_history(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.open_dialog(Dialog::DeleteHistory, &Item::default(), "");
        let note = history_note(ui.global::<History>().get_plays());
        self.with_app(|app| app.set_dialog_note(note.into()));
    }

    pub(super) fn delete_history(&self) {
        self.query(|library| library.db().delete_history(), |c, ()| c.refresh_history());
    }
}
