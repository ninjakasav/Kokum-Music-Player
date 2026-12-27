//! Preferences: the layout, the window's options and the accent color.

use std::rc::Rc;

use kokum_core::db::{MERGE_ARTISTS, SPLIT_ARTISTS};
use slint::ComponentHandle;

use super::home::hidden_sections;
use super::{Controller, HIDDEN_SECTIONS};
use crate::choice::{Choice, yes_or_no};
use crate::{App, CloseAction, Page, SettingsTab, StartAction, ViewMode};

const OPEN_LISTS: &str = "open-lists";
const TRACKS_VIEW: &str = "tracks-view";
const GROUPS_VIEW: &str = "groups-view";
const CLOSE_ACTION: &str = "close-action";
const START_ACTION: &str = "start-action";
const SHOW_TRAY: &str = "show-tray";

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
            app.set_tracks_view(ViewMode::named(saved(TRACKS_VIEW).as_deref()));
            app.set_groups_view(ViewMode::named(saved(GROUPS_VIEW).as_deref()));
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
        let (tracks, groups) = (app.get_tracks_view().name(), app.get_groups_view().name());
        self.save(vec![(OPEN_LISTS, open), (TRACKS_VIEW, tracks.into()), (GROUPS_VIEW, groups.into())]);
    }

    pub(super) fn saved(&self, key: &str) -> Option<String> {
        self.library.db().preference(key).unwrap_or_else(|e| {
            log::warn!("{e}");
            None
        })
    }

    /// `default` until the user has decided.
    pub(super) fn saved_switch(&self, key: &str, default: bool) -> bool {
        // Whatever isn't the opposite is the default.
        if self.saved(key).as_deref() == Some(yes_or_no(!default)) { !default } else { default }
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
        if tab == SettingsTab::Sound {
            self.count_gains();
        }
        self.show_lyrics(false);
        self.navigate(Page::Settings);
    }

    pub(super) fn restore_settings(self: &Rc<Self>) {
        self.with_app(|app| {
            app.set_close_action(CloseAction::named(self.saved(CLOSE_ACTION).as_deref()));
            app.set_start_action(StartAction::named(self.saved(START_ACTION).as_deref()));
            app.set_show_tray(self.saved_switch(SHOW_TRAY, true));
            app.set_split_artists(self.saved_switch(SPLIT_ARTISTS, true));
            app.set_merge_artists(self.saved_switch(MERGE_ARTISTS, true));
        });
        self.show_sections(hidden_sections(&self.saved(HIDDEN_SECTIONS).unwrap_or_default()));
        self.restore_accent();
    }

    pub(super) fn save_window_options(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let (close, start) = (app.get_close_action().name(), app.get_start_action().name());
        let tray = yes_or_no(app.get_show_tray());
        self.save(vec![(CLOSE_ACTION, close.into()), (START_ACTION, start.into()), (SHOW_TRAY, tray.into())]);
        self.refresh_tray();
    }
}
