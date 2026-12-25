//! Favorites, and showing a changed track wherever it appears.

use kokum_core::{Library, LibraryTrack, TrackQuery};
use slint::ComponentHandle;

use super::Controller;
use crate::model::track_item;
use crate::{App, Page};

impl Controller {
    pub(super) fn toggle_favorite(&self) {
        let Some(track) = self.listening.borrow().track.clone().filter(|t| !t.is_radio()) else { return };
        let favorite = !track.favorite;
        self.set_favorite(track, favorite);
    }

    pub(super) fn set_favorite(&self, track: LibraryTrack, favorite: bool) {
        self.show_favorite(track.id, favorite);
        let id = track.id;
        self.spawn(
            move |library| library.set_favorite(&track, favorite),
            move |c, result| match result {
                Ok(()) => c.favorites_changed(vec![id]),
                Err(e) => {
                    log::warn!("favorite not changed: {e}");
                    c.show_favorite(id, !favorite);
                    c.message(&format!("Couldn't change the favorite: {e}"));
                }
            },
        );
    }

    /// Shows the new state of these tracks wherever they appear.
    pub(super) fn tracks_changed(&self, ids: Vec<i64>) {
        let load = move |library: &Library| {
            let db = library.db();
            // Tracks may have been removed meanwhile.
            Ok(ids.iter().filter_map(|&id| db.track(id).ok()).collect::<Vec<_>>())
        };
        self.query(load, |c, tracks| {
            crate::model::tracks_changed(&tracks);
            let current = c.listening.borrow().track.as_ref().map(|t| t.id);
            if let Some(track) = tracks.into_iter().find(|t| Some(t.id) == current) {
                c.with_app(|app| {
                    let (mut now, new) = (app.get_now(), track_item(&track));
                    (now.favorite, now.plays) = (new.favorite, new.plays);
                    app.set_now(now);
                });
                c.listening.borrow_mut().track = Some(track);
            }
        });
    }

    fn favorites_changed(&self, ids: Vec<i64>) {
        self.tracks_changed(ids);
        if self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_page() == Page::Favorites) {
            self.show_tracks("Favorites", TrackQuery::Favorites);
        }
    }

    /// Picks up favorites that were changed elsewhere, such as in the server's own interface.
    pub(super) fn refresh_favorites(&self) {
        self.spawn(
            |library| {
                let sources = library.db().sources().unwrap_or_default();
                let refresh = |id| {
                    library.refresh_favorites(id).unwrap_or_else(|e| {
                        log::info!("favorites of source {id} weren't refreshed: {e}");
                        Vec::new()
                    })
                };
                sources.into_iter().flat_map(|s| refresh(s.id)).collect::<Vec<_>>()
            },
            |c, changed| {
                if !changed.is_empty() {
                    c.favorites_changed(changed);
                }
            },
        );
    }

    fn show_favorite(&self, id: i64, favorite: bool) {
        let mut listening = self.listening.borrow_mut();
        if let Some(track) = listening.track.as_mut().filter(|t| t.id == id) {
            track.favorite = favorite;
            self.with_app(|app| {
                let mut now = app.get_now();
                now.favorite = favorite;
                app.set_now(now);
            });
        }
    }
}
