//! The dialog for playlists and stations, and the artwork that the user picks.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use slint::{ComponentHandle, Image, Model};

use super::Controller;
use super::texts::removal_note;
use super::texts::rename_note;
use crate::art;
use crate::{App, Dialog, Entry, EntryAction, Item, Smart};

/// What the dialog is about.
#[derive(Default)]
pub(super) struct Editor {
    /// The playlist or station, or 0 for a new one.
    pub(super) edited: Cell<i64>,
    /// The tracks that a new playlist begins with.
    pub(super) first_tracks: RefCell<Vec<i64>>,
    pub(super) new_art: RefCell<NewArt>,
    /// The desktop's file dialog is open.
    choosing: Cell<bool>,
}

/// What a dialog does with the artwork.
#[derive(Default)]
pub(super) enum NewArt {
    #[default]
    Keep,
    Remove,
    Picture(Vec<u8>),
}

impl Controller {
    /// Something from the menu of a playlist or station.
    pub fn edit(self: &Rc<Self>, entry: Entry, id: i32, action: EntryAction) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let playlist = entry == Entry::Playlist;
        let items = match entry {
            Entry::Playlist => app.get_playlists(),
            Entry::Smart => ui.global::<Smart>().get_playlists(),
            Entry::Station => app.get_stations(),
        };
        let Some(item) = items.iter().find(|i| i.id == id) else { return };
        // Stations have the ids of their tracks.
        let id = if entry == Entry::Station { -i64::from(id) } else { i64::from(id) };
        match action {
            EntryAction::ChooseArt => {
                self.choose_picture(move |c, (data, _)| c.save_picture(entry, id, Some(data)));
            }
            EntryAction::RemoveArt => self.save_picture(entry, id, None),
            EntryAction::Copy => self.copy_smart(id),
            EntryAction::Edit if entry == Entry::Smart => self.edit_smart(Some(id)),
            EntryAction::Remove if entry == Entry::Smart => self.ask_to_remove_smart(id, &item),
            EntryAction::Edit | EntryAction::Remove => {
                let stations = self.stations.borrow();
                let url = stations.iter().find(|s| !playlist && s.id == id).map_or("", |s| &s.url);
                let dialog = match (action, playlist) {
                    (EntryAction::Edit, true) => Dialog::RenamePlaylist,
                    (EntryAction::Edit, false) => Dialog::EditStation,
                    (_, true) => Dialog::RemovePlaylist,
                    (_, false) => Dialog::RemoveStation,
                };
                if !playlist {
                    self.editor.edited.set(id);
                    self.open_dialog(dialog, &item, url);
                    if dialog == Dialog::RemoveStation {
                        let note = format!("\u{201c}{}\u{201d} will be removed from the list.", item.title);
                        app.set_dialog_note(note.into());
                    }
                    return;
                }
                self.open_playlist_dialog(dialog, id);
            }
        }
    }

    /// For renaming or removing, once it is known what that means for the servers.
    fn open_playlist_dialog(&self, dialog: Dialog, id: i64) {
        self.query(
            move |library| library.playlist_servers(id),
            move |c, servers| {
                // It may have been renamed or removed meanwhile.
                let Some(ui) = c.ui.upgrade() else { return };
                let app = ui.global::<App>();
                let Some(item) = app.get_playlists().iter().find(|i| i64::from(i.id) == id) else {
                    return;
                };
                c.editor.edited.set(id);
                c.open_dialog(dialog, &item, "");
                let removing = dialog == Dialog::RemovePlaylist;
                app.set_dialog_on_server(removing && !servers.told.is_empty());
                let note = if removing { removal_note(&item.title, &servers) } else { rename_note(&servers) };
                app.set_dialog_note(note.into());
            },
        );
    }

    pub(super) fn open_dialog(&self, dialog: Dialog, item: &Item, url: &str) {
        *self.editor.new_art.borrow_mut() = NewArt::Keep;
        self.with_app(|app| {
            app.set_dialog_name(item.title.clone());
            app.set_dialog_url(url.into());
            app.set_dialog_error("".into());
            app.set_dialog_art(item.art.clone());
            app.set_dialog_has_art(item.has_art);
            app.set_dialog_busy(false);
            app.set_dialog_note("".into());
            app.set_dialog_on_server(false);
            app.set_dialog_queue(0);
            app.set_dialog_use_queue(false);
            app.set_dialog(dialog);
        });
    }

    /// Lets the user pick a picture with the desktop's own dialog.
    pub(super) fn choose_picture(
        self: &Rc<Self>,
        then: impl FnOnce(&Rc<Self>, (Vec<u8>, art::Pixels)) + Send + 'static,
    ) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.editor.choosing.replace(true) {
            return;
        }
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose artwork")
            .add_filter("Pictures", &["jpg", "jpeg", "png", "webp"])
            .set_parent(&ui.window().window_handle())
            .pick_file();
        let weak = Rc::downgrade(self);
        let picked = slint::spawn_local(async move {
            let file = dialog.await;
            let Some(c) = weak.upgrade() else { return };
            c.editor.choosing.set(false);
            if let Some(file) = file {
                c.import_picture(file.path(), then);
            }
        });
        if picked.is_err() {
            self.editor.choosing.set(false);
        }
    }

    fn import_picture(
        &self,
        path: &Path,
        then: impl FnOnce(&Rc<Self>, (Vec<u8>, art::Pixels)) + Send + 'static,
    ) {
        let path = path.to_owned();
        self.spawn(
            move |_| art::import(&path),
            |c, picture| match picture {
                Ok(picture) => then(c, picture),
                Err(e) => {
                    log::info!("a picture couldn't be used: {e:#}");
                    let text = "Kokum can\u{2019}t read this picture. It takes JPEG, PNG and WebP files.";
                    c.with_app(|app| match app.get_dialog() {
                        Dialog::None => c.message(text),
                        _ => app.set_dialog_error(text.into()),
                    });
                }
            },
        );
    }

    pub(super) fn show_dialog_art(&self, picture: Option<(Vec<u8>, art::Pixels)>) {
        self.with_app(|app| {
            app.set_dialog_error("".into());
            app.set_dialog_has_art(picture.is_some());
            *self.editor.new_art.borrow_mut() = match picture {
                Some((data, pixels)) => {
                    app.set_dialog_art(Image::from_rgba8(pixels));
                    NewArt::Picture(data)
                }
                None => NewArt::Remove,
            };
        });
    }

    fn save_picture(&self, entry: Entry, id: i64, picture: Option<Vec<u8>>) {
        self.query(
            move |library| {
                let mut db = library.db();
                match entry {
                    Entry::Playlist => db.set_playlist_picture(id, picture.as_deref()),
                    Entry::Smart => db.set_smart_picture(id, picture.as_deref()),
                    Entry::Station => db.set_station_picture(id, picture.as_deref()),
                }
            },
            move |c, ()| match entry {
                Entry::Playlist => c.refresh_playlists(),
                Entry::Smart => c.refresh_smart(),
                Entry::Station => c.refresh_stations(),
            },
        );
    }

    pub(super) fn accept_dialog(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let (id, name) = (self.editor.edited.get(), app.get_dialog_name().trim().to_owned());
        let close = |app: &App| app.set_dialog(Dialog::None);
        match app.get_dialog() {
            Dialog::None => {}
            Dialog::NewStation | Dialog::EditStation => {
                self.save_station(id, name, app.get_dialog_url().into());
            }
            Dialog::NewPlaylist | Dialog::RenamePlaylist if name.is_empty() => {}
            Dialog::NewPlaylist => {
                close(&app);
                let first = self.editor.first_tracks.take();
                let stay = !first.is_empty();
                let tracks = if app.get_dialog_use_queue() { self.queued() } else { first };
                self.create_playlist(name, tracks, stay);
            }
            Dialog::RenamePlaylist => {
                close(&app);
                self.change_playlist(id, move |library| library.db().rename_playlist(id, &name));
            }
            Dialog::RemovePlaylist => {
                close(&app);
                self.change_playlist(id, move |library| library.remove_playlist(id));
            }
            Dialog::RemoveSmart => {
                close(&app);
                self.remove_smart(id);
            }
            Dialog::DeleteHistory => {
                close(&app);
                self.delete_history();
            }
            Dialog::RemoveCopies => {
                close(&app);
                self.remove_copies();
            }
            Dialog::RemoveStation => {
                close(&app);
                self.query(move |library| library.db().remove_station(id), |c, ()| c.refresh_stations());
            }
        }
    }
}
