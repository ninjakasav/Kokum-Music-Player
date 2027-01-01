//! Pages, their lists, search, and the order of a list.

use std::cell::RefCell;
use std::rc::Rc;

use kokum_core::{Group, GroupBy, Library, LibraryTrack, Result, TrackQuery};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::Controller;
use crate::art::Artwork;
use crate::autoplay;
use crate::latest::Latest;
use crate::model::{ItemModel, Rows};
use crate::order::Order;
use crate::platform;
use crate::{App, Page, TrackList};

/// The list of the page that is open.
pub(super) struct Browser {
    /// All of it, and what the search leaves.
    whole: RefCell<Rc<ItemModel>>,
    list: RefCell<Rc<ItemModel>>,
    /// What it shows, if it has tracks.
    query: RefCell<Option<TrackQuery>>,
    /// Of the pages where it was changed.
    orders: RefCell<Vec<(Page, Order)>>,
    /// Which rows were asked for last.
    asked: Latest,
}

impl Browser {
    pub(super) fn new(artwork: &Rc<Artwork>) -> Self {
        let empty = ItemModel::new(Rows::Tracks(Vec::new()), artwork);
        Self {
            whole: RefCell::new(empty.clone()),
            list: RefCell::new(empty),
            query: RefCell::default(),
            orders: RefCell::default(),
            asked: Latest::default(),
        }
    }

    /// The tracks that are shown.
    pub(super) fn tracks(&self) -> Vec<LibraryTrack> {
        self.list.borrow().tracks()
    }

    pub(super) fn shown(&self) -> Rc<ItemModel> {
        self.list.borrow().clone()
    }

    /// Whether the list is meant to be heard as it is.
    pub(super) fn has_an_order(&self) -> bool {
        self.query.borrow().as_ref().is_some_and(autoplay::has_an_order)
    }
}

impl Controller {
    pub fn navigate(&self, page: Page) {
        self.with_app(|app| {
            if app.get_page() != page {
                app.set_search_text("".into());
            }
            app.set_page(page);
            app.set_playlist(-1);
        });
        self.at_page(page);
        match page {
            Page::Home => {
                self.title("Home");
                self.refresh_home(true);
            }
            Page::Settings => {
                self.title("Settings");
                self.with_app(|app| app.set_tray_available(platform::has_tray()));
                self.refresh_sources();
                self.refresh_artist_rules();
                self.refresh_history();
                self.count_offsets();
            }
            Page::Favorites => {
                self.show_tracks("Favorites", TrackQuery::Favorites);
                self.refresh_favorites();
            }
            Page::Tracks => {
                let typed = self.typed();
                let all = typed.trim().is_empty();
                self.show_tracks("Tracks", if all { TrackQuery::All } else { TrackQuery::Search(typed) });
            }
            Page::Artists => self.show_groups("Artists", GroupBy::Artist),
            Page::Albums => self.show_groups("Albums", GroupBy::Album),
            Page::Genres => self.show_groups("Genres", GroupBy::Genre),
            Page::Stats => {
                self.title("Statistics");
                self.refresh_stats();
            }
            // These have their own entry points.
            Page::Playlist | Page::Smart | Page::List | Page::Search | Page::Artist => {}
        }
    }

    pub(super) fn page(&self) -> Option<Page> {
        self.ui.upgrade().map(|ui| ui.global::<App>().get_page())
    }

    pub(super) fn is_on(&self, page: Page) -> bool {
        self.page() == Some(page)
    }

    /// The order of the page's list, if it can be changed.
    fn order(&self) -> Option<Order> {
        let page = self.page()?;
        let orders = self.browser.orders.borrow();
        orders.iter().find(|(p, _)| *p == page).map(|(_, order)| order.clone()).or_else(|| Order::of(page))
    }

    fn change_order(&self, change: impl FnOnce(&mut Order)) {
        let (Some(page), Some(mut order)) = (self.page(), self.order()) else { return };
        change(&mut order);
        let mut orders = self.browser.orders.borrow_mut();
        orders.retain(|(p, _)| *p != page);
        orders.push((page, order));
        drop(orders);
        self.navigate(page);
    }

    /// Every time in another order.
    pub fn shuffle_list(&self) {
        self.change_order(Order::shuffle);
    }

    pub fn sort_list(&self, choice: usize) {
        self.change_order(|order| order.choose(choice));
    }

    pub(super) fn title(&self, title: &str) {
        self.with_app(|app| app.set_list_title(title.into()));
    }

    pub(super) fn show_tracks(&self, title: &str, query: TrackQuery) {
        // Random and similar lists have no natural end.
        let limit = matches!(query, TrackQuery::Random | TrackQuery::Similar(_) | TrackQuery::Search(_));
        let shown = Some(query.clone());
        self.show_list(title, shown, move |library| {
            Ok(Rows::Tracks(library.db().tracks(&query, limit.then_some(500))?))
        });
    }

    /// Brings an open list up to date. If it still has these tracks, it keeps its place.
    pub(super) fn refresh_tracks(&self, title: &str, tracks: &[LibraryTrack], query: TrackQuery) {
        if self.browser.whole.borrow().has_same(tracks) {
            self.title(title);
        } else {
            self.show_tracks(title, query);
        }
    }

    fn show_groups(&self, title: &str, by: GroupBy) {
        self.show_list(title, None, move |library| Ok(Rows::Groups(library.db().groups(by)?)));
    }

    pub(super) fn show_list(
        &self,
        title: &str,
        // Without one it shows groups.
        query: Option<TrackQuery>,
        rows: impl FnOnce(&Library) -> Result<Rows> + Send + 'static,
    ) {
        let ticket = self.browser.asked.next();
        self.title(title);
        let order = self.order();
        self.with_app(|app| {
            app.set_shuffled(order.as_ref().is_some_and(Order::is_shuffled));
            let options = order.as_ref().map(Order::options).unwrap_or_default();
            app.set_sorted_by(options.iter().find(|o| o.chosen).cloned().unwrap_or_default());
            app.set_sort_options(ModelRc::new(VecModel::from(options)));
        });
        let found = matches!(query, Some(TrackQuery::Search(_)));
        let rows = move |library: &Library| {
            let mut rows = rows(library)?;
            if let Some(order) = order {
                order.apply(&mut rows, found, library)?;
            }
            Ok(rows)
        };
        self.query(rows, move |c, rows| {
            if c.browser.asked.is(ticket) {
                *c.browser.whole.borrow_mut() = ItemModel::new(rows, &c.artwork);
                c.with_app(|app| app.set_list_is_groups(query.is_none()));
                *c.browser.query.borrow_mut() = query;
                c.search_list();
            }
        });
    }

    pub fn open_playlist(&self, id: i32) {
        self.query(
            |library| library.db().playlists(),
            move |c, playlists| {
                let row = playlists.iter().position(|p| p.id == i64::from(id));
                if let Some((row, playlist)) = row.and_then(|r| Some((r, playlists.get(r)?))) {
                    c.uncover_page();
                    c.with_app(|app| {
                        app.set_page(Page::Playlist);
                        app.set_search_text("".into());
                        app.set_playlist(id);
                        app.set_playlist_row(row as i32);
                    });
                    c.opened(move |c| c.open_playlist(id));
                    c.show_tracks(&playlist.name, TrackQuery::Playlist(playlist.id));
                }
            },
        );
    }

    pub(super) fn open_group(&self, row: usize) {
        let list = self.browser.list.borrow().clone();
        let Some(group) = list.group(row) else { return };
        match self.page() {
            Some(Page::Albums | Page::Artist) => self.show_album(group),
            Some(Page::Artists) => self.open_artist(group),
            _ => self.show_page(&group.name, TrackQuery::Genre(group.name.clone())),
        }
    }

    pub(super) fn show_album(&self, album: Group) {
        self.show_page(&album.name.clone(), TrackQuery::Album { name: album.name, artist: album.artist });
    }

    /// The album that a track is on.
    pub fn open_album_of(&self, track: i64) {
        self.query(
            move |library| library.db().album_of(track),
            |c, album| {
                if let Some(TrackQuery::Album { name, artist }) = album {
                    c.leave_mini();
                    c.show_page(&name.clone(), TrackQuery::Album { name, artist });
                }
            },
        );
    }

    /// Tracks that aren't one of the sidebar's pages.
    pub(super) fn show_page(&self, title: &str, query: TrackQuery) {
        self.uncover_page();
        self.with_app(|app| {
            app.set_page(Page::List);
            app.set_search_text("".into());
            app.set_playlist(-1);
        });
        let again = (title.to_owned(), query.clone());
        self.opened(move |c| c.show_page(&again.0, again.1.clone()));
        self.show_tracks(title, query);
    }

    fn typed(&self) -> String {
        self.ui.upgrade().map(|ui| ui.global::<App>().get_search_text().into()).unwrap_or_default()
    }

    pub fn type_search(&self, text: &str) {
        self.with_app(|app| app.set_search_text(text.into()));
        self.search(text);
    }

    /// Shows what the search leaves of the page's list.
    fn search_list(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let typed = app.get_search_text();
        let whole = self.browser.whole.borrow().clone();
        // The library has searched for these.
        let done = matches!(app.get_page(), Page::Tracks | Page::Search);
        let list = if done || typed.trim().is_empty() {
            whole
        } else {
            ItemModel::new(whole.search(&typed), &self.artwork)
        };
        app.set_list(list.clone().into());
        *self.browser.list.borrow_mut() = list;
        self.keep_selection(TrackList::Page);
    }

    pub fn search(&self, text: &str) {
        let Some(page) = self.page() else { return };
        match page {
            // They have no list of their own.
            Page::Home | Page::Settings | Page::Stats | Page::Search => {}
            Page::Tracks => return self.navigate(Page::Tracks),
            _ => return self.search_list(),
        }
        if text.trim().is_empty() {
            return self.navigate(Page::Home);
        }
        self.with_app(|app| {
            app.set_page(Page::Search);
            app.set_playlist(-1);
        });
        self.show_tracks("Search", TrackQuery::Search(text.into()));
    }

    /// Refreshes whatever shows the library.
    pub fn library_changed(&self) {
        self.refresh_sources();
        self.refresh_playlists();
        self.refresh_smart();
        self.refresh_recent_albums();
        let Some(page) = self.page() else { return };
        match page {
            Page::Home => self.refresh_home(false),
            Page::Favorites => self.show_tracks("Favorites", TrackQuery::Favorites),
            Page::Artists | Page::Tracks | Page::Albums | Page::Genres => self.navigate(page),
            Page::Playlist => self.refresh_open_playlist(),
            Page::Stats => self.refresh_stats(),
            _ => {}
        }
    }
}
