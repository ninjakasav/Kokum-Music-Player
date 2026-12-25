//! Preferences: the layout, the window's options and the accent color.

use std::rc::Rc;

use kokum_core::db::{MERGE_ARTISTS, SPLIT_ARTISTS};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::home::hidden_sections;
use super::{Controller, HIDDEN_SECTIONS};
use crate::{Accent, App, CloseAction, Page, SettingsTab, StartAction, Theme, ViewMode, accent};

const OPEN_LISTS: &str = "open-lists";
const TRACKS_VIEW: &str = "tracks-view";
const GROUPS_VIEW: &str = "groups-view";
const CLOSE_ACTION: &str = "close-action";
const START_ACTION: &str = "start-action";
const SHOW_TRAY: &str = "show-tray";
/// "auto" or a color.
const ACCENT: &str = "accent-color";
const AUTO: &str = "auto";
/// Only a color, before there was "auto".
const OLD_ACCENT: &str = "accent";

impl Controller {
    pub(super) fn restore_layout(&self) {
        let saved = |key| self.saved(key);
        self.with_app(|app| {
            if let Some(open) = saved(OPEN_LISTS) {
                let open: Vec<_> = open.split(' ').collect();
                app.set_playlists_open(open.contains(&"playlists"));
                app.set_stations_open(open.contains(&"stations"));
                app.set_albums_open(open.contains(&"albums"));
            }
            app.set_tracks_view(view(saved(TRACKS_VIEW).as_deref()));
            app.set_groups_view(view(saved(GROUPS_VIEW).as_deref()));
        });
    }

    pub fn show_views(&self, view: ViewMode) {
        self.with_app(|app| {
            app.set_tracks_view(view);
            app.set_groups_view(view);
        });
    }

    pub(super) fn save_layout(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let lists = [
            (app.get_playlists_open(), "playlists"),
            (app.get_stations_open(), "stations"),
            (app.get_albums_open(), "albums"),
        ];
        let open: Vec<_> = lists.into_iter().filter(|(open, _)| *open).map(|(_, name)| name).collect();
        let open = open.join(" ");
        let (tracks, groups) = (view_name(app.get_tracks_view()), view_name(app.get_groups_view()));
        self.save(vec![(OPEN_LISTS, open), (TRACKS_VIEW, tracks.into()), (GROUPS_VIEW, groups.into())]);
    }

    pub(super) fn saved(&self, key: &str) -> Option<String> {
        self.library.db().preference(key).unwrap_or_else(|e| {
            log::warn!("{e}");
            None
        })
    }

    pub(super) fn save(&self, values: Vec<(&'static str, String)>) {
        self.query(
            move |library| {
                let db = library.db();
                values.iter().try_for_each(|(key, value)| db.set_preference(key, value))
            },
            |_, ()| {},
        );
    }

    pub fn open_settings(&self, tab: SettingsTab) {
        self.with_app(|app| app.set_settings_tab(tab));
        self.navigate(Page::Settings);
    }

    pub(super) fn restore_settings(self: &Rc<Self>) {
        self.with_app(|app| {
            app.set_close_action(match self.saved(CLOSE_ACTION).as_deref() {
                Some("minimize") => CloseAction::Minimize,
                Some("tray") => CloseAction::Tray,
                _ => CloseAction::Quit,
            });
            app.set_start_action(match self.saved(START_ACTION).as_deref() {
                Some("minimized") => StartAction::Minimized,
                Some("tray") => StartAction::Tray,
                _ => StartAction::Window,
            });
            app.set_show_tray(self.saved(SHOW_TRAY).as_deref() != Some("no"));
            app.set_split_artists(self.saved(SPLIT_ARTISTS).as_deref() != Some("no"));
            app.set_merge_artists(self.saved(MERGE_ARTISTS).as_deref() != Some("no"));
            let presets = accent::PRESETS.iter().filter_map(|(name, code)| {
                let shade = accent::color(accent::parse(code)?);
                Some(Accent { name: (*name).into(), code: (*code).into(), shade })
            });
            app.set_accents(ModelRc::new(VecModel::from_iter(presets)));
        });
        self.show_sections(hidden_sections(&self.saved(HIDDEN_SECTIONS).unwrap_or_default()));
        // Violet was what everyone had, so only another color was somebody's choice.
        let old = || self.saved(OLD_ACCENT).filter(|code| code != accent::PRESETS[0].1);
        match self.saved(ACCENT).or_else(old).and_then(|code| accent::parse(&code)) {
            Some(color) => self.show_accent(color),
            None => {
                self.auto_accent.set(true);
                self.with_app(|app| app.set_accent_auto(true));
                self.follow_cover();
            }
        }
    }

    pub(super) fn save_window_options(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let close = match app.get_close_action() {
            CloseAction::Quit => "quit",
            CloseAction::Minimize => "minimize",
            CloseAction::Tray => "tray",
        };
        let start = match app.get_start_action() {
            StartAction::Window => "window",
            StartAction::Minimized => "minimized",
            StartAction::Tray => "tray",
        };
        let tray = if app.get_show_tray() { "yes" } else { "no" };
        self.save(vec![(CLOSE_ACTION, close.into()), (START_ACTION, start.into()), (SHOW_TRAY, tray.into())]);
        self.refresh_tray();
    }

    pub(super) fn set_accent(&self, code: &str) {
        match accent::parse(code) {
            Some(color) => {
                self.auto_accent.set(false);
                self.with_app(|app| app.set_accent_auto(false));
                self.show_accent(color);
                self.save(vec![(ACCENT, accent::code(color))]);
            }
            None => self.with_app(|app| app.set_accent_error("A color looks like #7c6cff".into())),
        }
    }

    pub fn set_auto_accent(&self) {
        self.auto_accent.set(true);
        self.with_app(|app| app.set_accent_auto(true));
        self.follow_cover();
        self.save(vec![(ACCENT, AUTO.into())]);
    }

    /// Without a cover, or one without colors, it is the design's color.
    pub(super) fn follow_cover(&self) {
        if self.auto_accent.get()
            && let Some(color) = self.cover_accent.get().or_else(|| accent::parse(accent::PRESETS[0].1))
        {
            self.show_accent(color);
        }
    }

    fn show_accent(&self, color: accent::Rgb) {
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

fn view(name: Option<&str>) -> ViewMode {
    match name {
        Some("compact") => ViewMode::Compact,
        Some("grid") => ViewMode::Grid,
        _ => ViewMode::List,
    }
}

fn view_name(view: ViewMode) -> &'static str {
    match view {
        ViewMode::List => "list",
        ViewMode::Compact => "compact",
        ViewMode::Grid => "grid",
    }
}
