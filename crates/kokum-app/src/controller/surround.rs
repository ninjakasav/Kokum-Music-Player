//! Surround fill, for the output that the music comes from now.

use kokum_player::{Fill, FillChoice, Speakers};

use super::Controller;
use crate::FillMode;
use crate::surround::{self, LEVELS};

const FILLS: &str = "surround-fill";

impl Controller {
    pub(super) fn restore_fills(&self) {
        if let Some(text) = self.saved(FILLS) {
            let fills = surround::read(&text);
            self.player().set_fills(fills.clone());
            self.sound.fills.replace(fills);
        }
    }

    pub fn show_speakers(&self, speakers: Option<Speakers>) {
        self.sound.speakers.replace(speakers);
        self.show_fill();
    }

    fn show_fill(&self) {
        let speakers = self.sound.speakers.borrow();
        let fill = speakers.as_ref().and_then(|s| self.sound.fills.borrow().get(&s.name).copied());
        let fill = fill.unwrap_or_default();
        let automatic = fill.choice == FillChoice::Automatic;
        self.with_sound(|sound| {
            sound.set_speakers(speakers.as_ref().map(surround::found).unwrap_or_default().into());
            sound.set_fill(surround::mode(fill.choice));
            sound.set_fill_level(surround::level_row(fill.level) as i32);
            sound.set_fill_subwoofer(fill.subwoofer);
            sound.set_fill_useless(automatic && speakers.as_ref().is_some_and(|s| s.layout.is_none()));
            let ask = |s: &Speakers| s.is_virtual && s.layout.is_some() && !fill.confirmed;
            sound.set_fill_ask(automatic && speakers.as_ref().is_some_and(ask));
        });
    }

    pub fn set_fill(&self, mode: FillMode) {
        self.change_fill(|fill| fill.choice = surround::choice(mode));
    }

    pub(super) fn set_fill_level(&self, row: usize) {
        self.change_fill(|fill| fill.level = LEVELS.get(row).copied().unwrap_or_default().into());
    }

    pub(super) fn set_fill_subwoofer(&self, on: bool) {
        self.change_fill(|fill| fill.subwoofer = on);
    }

    pub(super) fn confirm_fill(&self) {
        self.change_fill(|fill| fill.confirmed = true);
    }

    fn change_fill(&self, change: impl FnOnce(&mut Fill)) {
        let Some(name) = self.sound.speakers.borrow().as_ref().map(|s| s.name.clone()) else { return };
        let mut fills = self.sound.fills.take();
        change(fills.entry(name).or_default());
        self.save(vec![(FILLS, surround::write(&fills))]);
        self.player().set_fills(fills.clone());
        self.sound.fills.replace(fills);
        self.show_fill();
    }
}
