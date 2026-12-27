//! Playlists, and their sync with the sources.

use std::collections::BTreeSet;

use kokum_core::{Error, Library, LibraryTrack, Playlist, PlaylistSync, Result, TrackQuery, radio};
use slint::ComponentHandle;

use super::Controller;
use super::texts::added_note;
use crate::model::{ItemModel, Rows};
use crate::{App, Dialog, Item, Page};

/// Those of the tracks that the library still has.
pub(super) fn existing(library: &Library, tracks: &[i64]) -> Vec<LibraryTrack> {
    let db = library.db();
    tracks.iter().filter_map(|&id| db.track(id).ok()).collect()
}

/// Where the tracks are from, each source once.
fn sources(tracks: &[LibraryTrack]) -> Vec<i64> {
    tracks.iter().map(|t| t.source_id).collect::<BTreeSet<_>>().into_iter().collect()
}

impl Controller {
    pub(super) fn refresh_playlists(&self) {
        let load = |library: &Library| {
            let db = library.db();
            let with_covers = |p: Playlist| {
                let covers = match p.picture {
                    Some(picture) => vec![radio::picture(picture)],
                    None => db.playlist_covers(p.id, 3)?,
                };
                Ok((p, covers))
            };
            let playlists = db.playlists()?.into_iter().map(with_covers).collect::<Result<Vec<_>>>()?;
            Ok((playlists, db.hidden_playlists()?))
        };
        self.query(load, |c, (playlists, hidden)| {
            c.with_app(|app| {
                app.set_hidden_playlists(hidden as i32);
                let open = i64::from(app.get_playlist());
                let row = playlists.iter().position(|(p, _)| p.id == open);
                app.set_playlist_row(row.map_or(-1, |r| r as i32));
                app.set_playlists(ItemModel::new(Rows::Playlists(playlists), &c.artwork).into());
            });
        });
    }

    /// The playlist whose page is shown.
    pub(super) fn open_playlist_id(&self) -> Option<i64> {
        let ui = self.ui.upgrade().filter(|_| self.is_on(Page::Playlist))?;
        Some(ui.global::<App>().get_playlist().into())
    }

    /// Shows what changed in the playlist that is open. Without a change the list keeps its place.
    pub(super) fn refresh_open_playlist(&self) {
        let Some(id) = self.open_playlist_id() else { return };
        let load = move |library: &Library| {
            let db = library.db();
            let playlist = db.playlists()?.into_iter().find(|p| p.id == id);
            Ok((playlist, db.tracks(&TrackQuery::Playlist(id), None)?))
        };
        self.query(load, move |c, (playlist, tracks)| {
            if c.open_playlist_id() != Some(id) {
                return;
            }
            let Some(playlist) = playlist else { return c.navigate(Page::Home) };
            let ids = |tracks: &[LibraryTrack]| tracks.iter().map(|t| t.id).collect::<Vec<_>>();
            if ids(&tracks) == ids(&c.browser.all_tracks()) {
                c.title(&playlist.name);
            } else {
                c.show_tracks(&playlist.name, TrackQuery::Playlist(id));
            }
        });
    }

    /// Asks for the name of a new playlist, which begins with these tracks.
    pub fn new_playlist(&self, tracks: Vec<i64>) {
        let queue = if tracks.is_empty() { self.queued().len() } else { 0 };
        self.query(
            move |library| Ok(existing(library, &tracks)),
            move |c, first| {
                c.editor.edited.set(0);
                *c.editor.first_tracks.borrow_mut() = first.iter().map(|t| t.id).collect();
                c.open_dialog(Dialog::NewPlaylist, &Item::default(), "");
                c.with_app(|app| {
                    app.set_dialog_queue(queue as i32);
                    match &*first {
                        [] => {}
                        [one] => {
                            let note = format!("\u{201c}{}\u{201d} will be its first track.", one.title);
                            app.set_dialog_note(note.into());
                        }
                        more => app.set_dialog_note(format!("It begins with {} tracks.", more.len()).into()),
                    }
                });
            },
        );
    }

    /// The tracks in the queue, without radio stations.
    pub(super) fn queued(&self) -> Vec<i64> {
        self.queue.borrow().iter().filter(|t| !t.is_radio()).map(|t| t.id).collect()
    }

    /// With `stay`, the page that is open stays open.
    pub(super) fn create_playlist(&self, name: String, tracks: Vec<i64>, stay: bool) {
        self.query(
            move |library| {
                let mut db = library.db();
                let id = db.create_playlist(&name, &tracks)?;
                Ok((id, name, db.playlist_sources(id)?))
            },
            move |c, (id, name, sources)| {
                c.playlists_changed(sources);
                if stay {
                    c.message(&format!("Added to the new playlist \u{201c}{name}\u{201d}"));
                } else {
                    c.open_playlist(id as i32);
                }
            },
        );
    }

    pub(super) fn add_to_playlist(&self, tracks: Vec<i64>, playlist: i64) {
        self.query(
            move |library| {
                let mut db = library.db();
                let added = db.add_to_playlist(playlist, &tracks)?;
                let name = db.playlists()?.into_iter().find(|p| p.id == playlist).map(|p| p.name);
                drop(db);
                Ok((added, existing(library, &tracks), name.unwrap_or_default()))
            },
            |c, (added, tracks, name)| {
                c.message(&added_note(&tracks, added, &name));
                if added > 0 {
                    c.playlists_changed(sources(&tracks));
                }
            },
        );
    }

    /// Takes them out of the playlist that is open.
    pub(super) fn remove_from_playlist(&self, tracks: &[LibraryTrack]) {
        let (ids, sources) = (tracks.iter().map(|t| t.id).collect::<Vec<_>>(), sources(tracks));
        let Some(playlist) = self.open_playlist_id() else { return };
        self.query(
            move |library| library.db().remove_from_playlist(playlist, &ids),
            move |c, ()| c.playlists_changed(sources),
        );
    }

    /// Shows the change, and tells the sources that it is about.
    fn playlists_changed(&self, sources: Vec<i64>) {
        self.refresh_playlists();
        self.refresh_open_playlist();
        sources.into_iter().for_each(|id| self.sync_playlists(id, true));
    }

    /// Syncs one source's playlists. A failure is always shown with the source; `tell` also says so at
    /// once, because the user has just changed something.
    pub(super) fn sync_playlists(&self, id: i64, tell: bool) {
        self.playlist_syncs.borrow_mut().push(id);
        self.refresh_sources();
        self.spawn(
            move |library| library.sync_playlists(id),
            move |c, result| {
                {
                    let mut syncs = c.playlist_syncs.borrow_mut();
                    if let Some(place) = syncs.iter().position(|s| *s == id) {
                        syncs.remove(place);
                    }
                }
                match result {
                    // Removed meanwhile.
                    Err(Error::NotFound(_)) | Ok(()) => {}
                    Err(e) => {
                        log::warn!("playlists of source {id}: {e}");
                        if tell {
                            c.message(&format!("Saved in Kokum, but not on the server yet: {e}"));
                        }
                    }
                }
                c.refresh_sources();
                c.playlists_changed(Vec::new());
            },
        );
    }

    pub(super) fn set_playlist_sync(&self, id: i64, mode: i32) {
        let mode = match mode {
            0 => PlaylistSync::Off,
            1 => PlaylistSync::FromServer,
            _ => PlaylistSync::Both,
        };
        self.query(
            move |library| library.db().set_playlist_sync(id, mode),
            move |c, ()| {
                c.refresh_playlists();
                c.sync_playlists(id, false);
            },
        );
    }

    pub(super) fn change_playlist(
        &self,
        id: i64,
        change: impl FnOnce(&Library) -> Result<()> + Send + 'static,
    ) {
        self.query(
            move |library| {
                // Before it is gone.
                let sources = library.db().playlist_sources(id)?;
                change(library).map(|()| sources)
            },
            |c, sources| c.playlists_changed(sources),
        );
    }

    pub(super) fn show_hidden_playlists(&self) {
        self.query(|library| library.db().show_hidden_playlists(), |c, ()| c.playlists_changed(Vec::new()));
    }
}
