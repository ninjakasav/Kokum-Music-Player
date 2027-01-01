//! An artist's page, and which names are one artist.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kokum_core::db::{MERGE_ARTISTS, SPLIT_ARTISTS};
use kokum_core::{Group, Library, Result, TrackQuery};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::Controller;
use crate::art::Artwork;
use crate::choice::yes_or_no;
use crate::model::{ItemModel, Rows};
use crate::{App, ArtistRule, ArtistTab, Page};

/// Artists offered for merging.
const MATCHES: usize = 5;

/// The page of one artist.
pub(super) struct ArtistPage {
    /// Whose page was opened last.
    shown: RefCell<Option<Group>>,
    /// The tab that is open there. One for each time a page is opened.
    tab: RefCell<Rc<Cell<ArtistTab>>>,
    matches: RefCell<Rc<ItemModel>>,
}

impl ArtistPage {
    pub(super) fn new(artwork: &Rc<Artwork>) -> Self {
        let empty = ItemModel::new(Rows::Groups(Vec::new()), artwork);
        Self { shown: RefCell::default(), tab: RefCell::default(), matches: RefCell::new(empty) }
    }
}

impl Controller {
    pub fn open_artist(&self, artist: Group) {
        // Some are only named by albums.
        let tab = if artist.track_count == 0 { ArtistTab::Albums } else { ArtistTab::Tracks };
        self.open_artist_at(artist, tab);
    }

    fn open_artist_at(&self, artist: Group, tab: ArtistTab) {
        self.uncover_page();
        self.with_app(|app| {
            app.set_page(Page::Artist);
            app.set_search_text("".into());
            app.set_playlist(-1);
            app.set_artist_names_open(false);
        });
        // The user may choose the other tab before opening something from it.
        let (again, last) = (artist.clone(), Rc::new(Cell::new(tab)));
        *self.artist.tab.borrow_mut() = last.clone();
        self.opened(move |c| c.open_artist_at(again.clone(), last.get()));
        let (key, shown) = (artist.key.clone(), artist.name.clone());
        *self.artist.shown.borrow_mut() = Some(artist);
        self.show_artist(tab);
        self.query(
            move |library| library.db().artist_names(&key),
            move |c, names| {
                if c.artist.shown.borrow().as_ref().is_some_and(|a| a.name == shown) {
                    let others = names.into_iter().filter(|n| *n != shown).map(SharedString::from);
                    let others = VecModel::from_iter(others);
                    c.with_app(|app| app.set_artist_names(ModelRc::new(others)));
                }
            },
        );
    }

    pub fn show_artist(&self, tab: ArtistTab) {
        let Some(artist) = self.artist.shown.borrow().clone() else { return };
        self.artist.tab.borrow().set(tab);
        self.with_app(|app| app.set_artist_tab(tab));
        match tab {
            ArtistTab::Tracks => self.show_tracks(&artist.name, TrackQuery::Artist(artist.key)),
            ArtistTab::Albums => self.show_list(&artist.name, None, move |library| {
                Ok(Rows::Groups(library.db().artist_albums(&artist.key)?))
            }),
        }
    }

    pub fn edit_artist_names(&self) {
        self.with_app(|app| app.set_artist_names_open(true));
        self.find_artists(String::new());
    }

    pub(super) fn find_artists(&self, text: String) {
        let Some(key) = self.artist.shown.borrow().as_ref().map(|a| a.key.clone()) else { return };
        self.query(
            move |library| library.db().artist_matches(&key, &text, MATCHES),
            |c, matches| {
                let model = ItemModel::new(Rows::Groups(matches), &c.artwork);
                c.with_app(|app| app.set_artist_matches(model.clone().into()));
                *c.artist.matches.borrow_mut() = model;
            },
        );
    }

    pub(super) fn merge_artist(&self, row: usize) {
        let (artist, into) = (self.artist.shown.borrow().clone(), self.artist.matches.borrow().group(row));
        if let (Some(artist), Some(into)) = (artist, into) {
            let name = into.name.clone();
            self.change_artists(Some(name), move |library| library.db().merge_artist(&artist.key, &into.key));
        }
    }

    pub(super) fn separate_artist(&self, name: String) {
        let shown = self.artist.shown.borrow().as_ref().map(|a| a.name.clone());
        self.change_artists(shown, move |library| library.db().separate_artist(&name));
    }

    pub(super) fn remove_artist_rule(&self, name: String) {
        self.change_artists(None, move |library| library.db().remove_artist_rule(&name));
    }

    pub(super) fn save_artist_options(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let (split, merge) = (yes_or_no(app.get_split_artists()), yes_or_no(app.get_merge_artists()));
        self.change_artists(None, move |library| {
            let mut db = library.db();
            db.set_preference(SPLIT_ARTISTS, split)?;
            db.set_preference(MERGE_ARTISTS, merge)?;
            db.update_artists()
        });
    }

    /// Changes who is one artist, then opens the one with this name again.
    fn change_artists(
        &self,
        name: Option<String>,
        change: impl FnOnce(&Library) -> Result<()> + Send + 'static,
    ) {
        self.query(
            move |library| {
                change(library)?;
                name.map_or(Ok(None), |name| library.db().artist_named(&name))
            },
            |c, artist| {
                c.refresh_artist_rules();
                if let Some(artist) = artist.filter(|_| c.is_on(Page::Artist)) {
                    c.open_artist(artist);
                }
            },
        );
    }

    pub(super) fn refresh_artist_rules(&self) {
        self.query(
            |library| library.db().artist_rules(),
            |c, rules| {
                let rules = rules.into_iter().map(|r| ArtistRule {
                    note: if r.name == r.artist {
                        "kept separate".into()
                    } else {
                        format!("merged with {}", r.artist).into()
                    },
                    name: r.name.into(),
                });
                let rules = VecModel::from_iter(rules);
                c.with_app(|app| app.set_artist_rules(ModelRc::new(rules)));
            },
        );
    }

    pub fn open_artist_named(&self, name: String) {
        self.query(
            move |library| library.db().artist_named(&name),
            |c, artist| {
                if let Some(artist) = artist {
                    c.leave_mini();
                    c.open_artist(artist);
                }
            },
        );
    }
}
