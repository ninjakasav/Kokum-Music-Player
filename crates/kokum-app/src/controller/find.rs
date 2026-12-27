//! The search for everything, over any page.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kokum_core::smart::SmartPlaylist;
use kokum_core::{Found, Station, radio};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::Controller;
use crate::latest::Latest;
use crate::model::{ItemModel, Rows};
use crate::{Find, FoundSection, MainWindow};

#[derive(Default)]
pub(super) struct Finding {
    found: RefCell<Vec<Found>>,
    asked: Latest,
    /// The library is still looking for what was typed last.
    searching: Cell<bool>,
    /// Enter was pressed meanwhile.
    accepted: Cell<bool>,
}

impl Controller {
    pub(super) fn connect_find(self: &Rc<Self>, ui: &MainWindow) {
        let find = ui.global::<Find>();
        connect!(self, find.on_search, |c, text| c.find(&text));
        connect!(self, find.on_open, |c, row| c.open_found(row as usize));
        connect!(self, find.on_accept, |c| c.accept_found());
    }

    fn with_find<T>(&self, f: impl FnOnce(Find) -> T) -> Option<T> {
        self.ui.upgrade().map(|ui| f(ui.global::<Find>()))
    }

    /// Until there is an answer, what was found before stays.
    fn find(&self, typed: &str) {
        let ticket = self.finding.asked.next();
        self.finding.accepted.set(false);
        if typed.trim().is_empty() {
            self.finding.searching.set(false);
            return self.show_found(Vec::new(), false);
        }
        self.finding.searching.set(true);
        let typed = typed.to_owned();
        self.query(
            move |library| library.db().find(&typed),
            move |c, found| {
                if c.finding.asked.is(ticket) {
                    c.finding.searching.set(false);
                    c.show_found(found, true);
                    if c.finding.accepted.take() {
                        c.open_found(0);
                    }
                }
            },
        );
    }

    fn show_found(&self, found: Vec<Found>, typed: bool) {
        let mut first = 0;
        let mut sections = Vec::with_capacity(found.len());
        for kind in &found {
            let (title, rows) = match kind.clone() {
                Found::Artists(artists) => ("ARTISTS", Rows::Groups(artists)),
                Found::Albums(albums) => ("ALBUMS", Rows::Groups(albums)),
                Found::Playlists(playlists) => ("PLAYLISTS", Rows::Playlists(playlists)),
                Found::Smart(playlists) => {
                    let row = |p: SmartPlaylist| {
                        let covers = p.picture.map(radio::picture).into_iter().collect();
                        (p, None, covers)
                    };
                    ("SMART PLAYLISTS", Rows::Smart(playlists.into_iter().map(row).collect()))
                }
                Found::Stations(stations) => {
                    ("RADIO STATIONS", Rows::Stations(stations.iter().map(Station::track).collect()))
                }
                Found::Tracks(tracks) => ("TRACKS", Rows::Tracks(tracks)),
            };
            sections.push(FoundSection {
                title: title.into(),
                first: first as i32,
                tracks: matches!(rows, Rows::Tracks(_)),
                items: ItemModel::new(rows, &self.artwork).into(),
            });
            first += kind.len();
        }
        self.with_find(|find| {
            find.set_nothing(typed && found.is_empty());
            find.set_sections(ModelRc::new(VecModel::from(sections)));
            find.set_count(first as i32);
            find.set_current(0);
        });
        *self.finding.found.borrow_mut() = found;
    }

    fn accept_found(&self) {
        if self.finding.searching.get() {
            self.finding.accepted.set(true);
        } else if let Some(row) = self.with_find(|find| find.get_current()) {
            self.open_found(row as usize);
        }
    }

    /// Plays a track or a station, and shows the page of anything else.
    fn open_found(&self, row: usize) {
        let found = self.finding.found.borrow().clone();
        let Some((kind, row)) = place(found.iter().map(Found::len), row) else { return };
        self.with_find(|find| find.set_shown(false));
        match &found[kind] {
            Found::Artists(artists) => self.open_artist(artists[row].clone()),
            Found::Albums(albums) => self.show_album(albums[row].clone()),
            Found::Playlists(playlists) => self.open_playlist(playlists[row].0.id as i32),
            Found::Smart(playlists) => self.open_smart(playlists[row].id),
            Found::Stations(stations) => {
                let station = self.stations.borrow().iter().position(|s| s.id == stations[row].id);
                station.into_iter().for_each(|index| self.play_station(index));
            }
            Found::Tracks(tracks) => self.play_from(vec![tracks[row].clone()], 0, false),
        }
    }

    /// For the demo.
    pub fn show_find(&self) {
        self.with_find(|find| find.set_shown(true));
    }

    pub fn type_to_find(&self, text: &str) {
        self.with_find(|find| find.set_text(text.into()));
        self.find(text);
    }
}

/// The section of a row, and its place in there.
fn place(sections: impl Iterator<Item = usize>, mut row: usize) -> Option<(usize, usize)> {
    for (section, rows) in sections.enumerate() {
        if row < rows {
            return Some((section, row));
        }
        row -= rows;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_counted_through_all_sections() {
        let at = |row| place([2, 1, 3].into_iter(), row);
        assert_eq!(
            [0, 1, 2, 3, 5].map(at),
            [Some((0, 0)), Some((0, 1)), Some((1, 0)), Some((2, 0)), Some((2, 2))]
        );
        assert_eq!((at(6), place([].into_iter(), 0)), (None, None));
    }
}
