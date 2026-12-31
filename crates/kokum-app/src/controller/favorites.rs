//! Favorites, and showing a changed track wherever it appears.

use std::collections::HashSet;

use kokum_core::{FavoriteChange, LibraryTrack, TrackQuery};

use super::Controller;
use super::playlists::existing;
use crate::Page;
use crate::model::track_item;

impl Controller {
    pub(super) fn toggle_favorite(&self) {
        let Some(track) = self.playback.song() else { return };
        let favorite = !track.favorite;
        self.set_favorites(vec![track], favorite);
    }

    pub(super) fn set_favorites(&self, mut tracks: Vec<LibraryTrack>, favorite: bool) {
        tracks.retain(|t| t.favorite != favorite);
        let ids: Vec<_> = tracks.iter().map(|t| t.id).collect();
        ids.iter().for_each(|&id| self.show_favorite(id, favorite));
        self.spawn(
            move |library| library.set_favorites(&tracks, favorite),
            move |c, FavoriteChange { changed, error }| {
                if let Some(e) = error {
                    let failed: Vec<_> = {
                        let changed: HashSet<_> = changed.iter().collect();
                        ids.iter().filter(|id| !changed.contains(id)).collect()
                    };
                    log::warn!("{} of {} favorites not changed: {e}", failed.len(), ids.len());
                    failed.iter().for_each(|&&id| c.show_favorite(id, !favorite));
                    c.message(&match ids.len() {
                        1 => format!("Couldn't change the favorite: {e}"),
                        all => format!("Couldn't change {} of {all} favorites: {e}", failed.len()),
                    });
                }
                c.favorites_changed(changed);
            },
        );
    }

    /// Shows the new state of these tracks wherever they appear.
    pub(super) fn tracks_changed(&self, ids: Vec<i64>) {
        self.query(
            move |library| Ok(existing(library, &ids)),
            |c, tracks| {
                crate::model::tracks_changed(&tracks);
                c.show_selection();
                let current = c.showing.get();
                if let Some(track) = tracks.into_iter().find(|t| Some(t.id) == current) {
                    c.with_app(|app| {
                        let (mut now, new) = (app.get_now(), track_item(&track));
                        (now.favorite, now.plays) = (new.favorite, new.plays);
                        app.set_now(now);
                    });
                    c.playback.update(track);
                }
            },
        );
    }

    fn favorites_changed(&self, ids: Vec<i64>) {
        self.tracks_changed(ids);
        self.refresh_smart();
        if self.is_on(Page::Favorites) {
            self.show_tracks("Favorites", TrackQuery::Favorites);
        }
    }

    /// Picks up favorites that were changed elsewhere, such as in the server's own interface.
    pub(super) fn refresh_favorites(&self) {
        // Servers send all of them every time.
        if self.library.is_metered() {
            return;
        }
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
        self.playback.set_favorite(id, favorite);
        if self.showing.get() == Some(id) {
            self.with_app(|app| {
                let mut now = app.get_now();
                now.favorite = favorite;
                app.set_now(now);
            });
        }
    }
}
