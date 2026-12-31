//! The accent color: a chosen one, or the cover's.

use std::cell::Cell;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::Controller;
use crate::accent::{self, Rgb};
use crate::{Accent, App, Theme};

/// "auto" or a color.
const ACCENT: &str = "accent-color";
const AUTO: &str = "auto";
/// Only a color, before there was "auto".
const OLD_ACCENT: &str = "accent";

#[derive(Default)]
pub(super) struct AccentChoice {
    /// It comes from the cover.
    auto: Cell<bool>,
    /// The cover's color, also while another is chosen.
    cover: Cell<Option<Rgb>>,
}

impl Controller {
    pub(super) fn restore_accent(&self) {
        self.with_app(|app| {
            let presets = accent::PRESETS.iter().filter_map(|(name, code)| {
                let shade = accent::color(accent::parse(code)?);
                Some(Accent { name: (*name).into(), code: (*code).into(), shade })
            });
            app.set_accents(ModelRc::new(VecModel::from_iter(presets)));
        });
        // Violet was what everyone had, so only another color was somebody's choice.
        let old = || self.saved(OLD_ACCENT).filter(|code| code != accent::PRESETS[0].1);
        match self.saved(ACCENT).or_else(old).and_then(|code| accent::parse(&code)) {
            Some(color) => {
                self.with_app(|app| app.set_accent_auto(false));
                self.show_accent(color);
            }
            None => {
                self.accent.auto.set(true);
                self.with_app(|app| app.set_accent_auto(true));
                self.follow_cover();
            }
        }
    }

    pub(super) fn set_accent(&self, code: &str) {
        match accent::parse(code) {
            Some(color) => {
                self.accent.auto.set(false);
                self.with_app(|app| app.set_accent_auto(false));
                self.show_accent(color);
                self.save(vec![(ACCENT, accent::code(color))]);
            }
            None => self.with_app(|app| app.set_accent_error("A color looks like #7c6cff".into())),
        }
    }

    pub fn set_auto_accent(&self) {
        self.accent.auto.set(true);
        self.with_app(|app| app.set_accent_auto(true));
        self.follow_cover();
        self.save(vec![(ACCENT, AUTO.into())]);
    }

    /// The cover has changed, and this color stands out in it.
    pub(super) fn cover_color(&self, color: Option<Rgb>) {
        self.accent.cover.set(color);
        self.follow_cover();
    }

    /// Without a cover, or one without colors, it is the design's color.
    fn follow_cover(&self) {
        if self.accent.auto.get()
            && let Some(color) = self.accent.cover.get().or_else(|| accent::parse(accent::PRESETS[0].1))
        {
            self.show_accent(color);
        }
    }

    fn show_accent(&self, color: Rgb) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (app, theme) = (ui.global::<App>(), ui.global::<Theme>());
        theme.set_accent(accent::color(accent::readable(color)));
        theme.set_accent_fill(accent::color(color));
        theme.set_on_accent(accent::color(accent::on(color)));
        let code = SharedString::from(accent::code(color));
        app.set_accent_code(code.clone());
        app.set_accent_text(code);
        app.set_accent_error("".into());
    }
}
