//! Radio stations.

use kokum_core::{LibraryTrack, Station};
use slint::ComponentHandle;

use super::Controller;
use super::dialogs::NewArt;
use super::texts::sentence;
use crate::model::{ItemModel, Rows};
use crate::{App, Dialog, Item};

impl Controller {
    pub(super) fn refresh_stations(&self) {
        self.query(
            |library| library.db().stations(),
            |c, stations| {
                let tracks: Vec<_> = stations.iter().map(Station::track).collect();
                *c.stations.borrow_mut() = stations;
                // Those in the queue.
                crate::model::tracks_changed(&tracks);
                if let Some(new) = c.playback.update_stations(tracks.clone()) {
                    c.station_changed(&new);
                }
                let model = ItemModel::new(Rows::Stations(tracks), &c.artwork);
                c.with_app(|app| app.set_stations(model.into()));
            },
        );
    }

    /// Shows the new name and artwork of the station that is playing.
    fn station_changed(&self, new: &LibraryTrack) {
        self.with_app(|app| {
            // The song stays.
            let subtitle = app.get_now().subtitle;
            app.set_now(Item { subtitle, ..self.item_now(new) });
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(new, self.artwork.disk().cover(new));
        }
        self.update_media(Some(self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_playing())));
        self.load_cover(new.clone());
    }

    /// The others go into the queue, so that "next" changes the station.
    pub(super) fn play_station(&self, index: usize) {
        let tracks: Vec<_> = self.stations.borrow().iter().map(Station::track).collect();
        self.playback.play(tracks, index, true);
    }

    pub fn new_station(&self) {
        self.editor.edited.set(0);
        self.open_dialog(Dialog::NewStation, &Item::default(), "");
    }

    /// Adds a station when `id` is 0. The dialog stays open until the address has answered.
    pub(super) fn save_station(&self, id: i64, name: String, url: String) {
        let art = self.editor.new_art.take();
        self.with_app(|app| {
            app.set_dialog_busy(true);
            app.set_dialog_error("".into());
        });
        self.spawn(
            move |library| {
                let saved = match id {
                    0 => library.add_station(&name, &url),
                    id => library.edit_station(id, &name, &url).map(|()| id),
                };
                let picture = match &art {
                    NewArt::Keep => return (saved, art),
                    NewArt::Remove => None,
                    NewArt::Picture(data) => Some(data.as_slice()),
                };
                let saved = saved.and_then(|id| library.db().set_station_picture(id, picture));
                (saved.map(|()| id), art)
            },
            move |c, (result, art)| {
                c.refresh_stations();
                c.with_app(|app| {
                    // The user may have closed it, or opened another one.
                    let same = matches!(app.get_dialog(), Dialog::NewStation | Dialog::EditStation)
                        && c.editor.edited.get() == id
                        && app.get_dialog_busy();
                    match &result {
                        Ok(_) if same => app.set_dialog(Dialog::None),
                        Ok(_) => {}
                        Err(e) if same => {
                            app.set_dialog_busy(false);
                            app.set_dialog_error(sentence(e).into());
                            // Unless another was picked meanwhile.
                            let mut new = c.editor.new_art.borrow_mut();
                            if matches!(*new, NewArt::Keep) {
                                *new = art;
                            }
                        }
                        Err(e) => c.message(&sentence(e)),
                    }
                });
            },
        );
    }
}
