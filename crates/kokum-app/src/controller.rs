//! Connects the interface to the library and the player.
//!
//! The controller lives on the interface thread. Queries run in order on one worker thread; calls
//! that may wait for a server or a disk get a thread of their own. Both report back with [`post`].

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kokum_core::db::{MERGE_ARTISTS, SPLIT_ARTISTS, Source};
use kokum_core::{
    Error, FieldKind, Group, GroupBy, Library, LibraryTrack, PlaybackReport, Playlist, PlaylistServers,
    PlaylistSync, Result, Settings, Station, TrackQuery, radio,
};
use kokum_player::{BANDS, Event, Levels, Options, Player, Repeat, Snapshot};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, LogicalSize, Model, ModelRc, SharedString, VecModel,
};

use crate::art::{self, Artwork};
use crate::autoplay::{self, Autoplay};
use crate::media::Media;
use crate::model::{ItemModel, Rows, count, time, track_item};
use crate::order::Order;
use crate::place::{self, Anchor};
use crate::pointer::Pointer;
use crate::saved::{self, Place};
use crate::visual::{self, Visual};
use crate::{
    Accent, App, ArtistRule, ArtistTab, CloseAction, Dialog, Entry, EntryAction, FieldItem, Item, MainWindow,
    Page, ProviderItem, RepeatMode, Section, SectionChoice, SettingsTab, SourceItem, StartAction, Theme,
    TrackAction, Tray, ViewMode, VisualizerMode,
};
use crate::{accent, session, tray};

/// Tracks a Home section queues when one of them is played; four are shown.
const SECTION: u32 = 50;
/// A play counts after half the track or four minutes, as scrobblers do.
const PLAYED_MS: u64 = 4 * 60 * 1000;
/// Whoever leaves a track earlier doesn't want more like it.
const SKIPPED_MS: u64 = 20 * 1000;
/// How often the servers' favorites are fetched.
const FAVORITES_EVERY: Duration = Duration::from_secs(60);
/// The preferences' names.
const VISUALIZER: &str = "visualizer";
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
const VOLUME: &str = "volume";
const REPEAT: &str = "repeat";
const QUEUE: &str = "queue";
const PLACE: &str = "queue-place";
const HIDDEN_SECTIONS: &str = "hidden-sections";
/// The sections of Home, and what the preferences call them.
const SECTIONS: [(&str, &str); 5] = [
    ("Recently Played", "recently-played"),
    ("Most Played", "most-played"),
    ("Recently Added", "recently-added"),
    ("Similar", "similar"),
    ("Random Tracks", "random"),
];
/// Which of them are hidden.
type Hidden = [bool; SECTIONS.len()];
/// Artists offered for merging.
const MATCHES: usize = 5;
/// Albums in the sidebar.
const RECENT_ALBUMS: u32 = 12;
const MINI: LogicalSize = LogicalSize::new(359.0, 513.0);
/// Clicking the tray icon may take the focus from the window just before.
const CLICK: Duration = Duration::from_millis(400);
/// From a new window's first picture until the system can minimize it or put it in front.
const NEW_WINDOW: Duration = Duration::from_millis(50);
/// Each takes 8 ms.
const RESIZE_TRIES: u32 = 90;

thread_local! {
    static CONTROLLER: RefCell<Option<Rc<Controller>>> = const { RefCell::new(None) };
}

/// Runs something on the interface thread, unless the app is closing.
pub fn post(f: impl FnOnce(&Rc<Controller>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        let controller = CONTROLLER.with_borrow(Clone::clone);
        if let Some(controller) = controller {
            f(&controller);
        }
    });
}

fn repeat_name(mode: RepeatMode) -> &'static str {
    match mode {
        RepeatMode::Off => "off",
        RepeatMode::All => "all",
        RepeatMode::One => "one",
    }
}

fn hidden_names(hidden: Hidden) -> String {
    let names = SECTIONS.iter().zip(hidden).filter(|(_, hidden)| *hidden).map(|((_, name), _)| *name);
    names.collect::<Vec<_>>().join(" ")
}

fn hidden_sections(names: &str) -> Hidden {
    SECTIONS.map(|(_, name)| names.split(' ').any(|n| n == name))
}

type Job = Box<dyn FnOnce(&Library) + Send>;

/// What a dialog does with the artwork.
#[derive(Default)]
enum NewArt {
    #[default]
    Keep,
    Remove,
    Picture(Vec<u8>),
}

struct HomeSection {
    title: &'static str,
    query: TrackQuery,
    model: Rc<ItemModel>,
}

/// The current track's progress towards counting as played.
#[derive(Default)]
struct Listening {
    track: Option<LibraryTrack>,
    position_ms: u64,
    heard_ms: u64,
    counted: bool,
    /// The queue is over, and would begin its last track again.
    ended: bool,
}

pub struct Controller {
    ui: slint::Weak<MainWindow>,
    library: Arc<Library>,
    player: Player,
    artwork: Rc<Artwork>,
    media: RefCell<Option<Media>>,
    jobs: Sender<Job>,
    sections: RefCell<Vec<HomeSection>>,
    hidden_sections: Cell<Hidden>,
    /// The page's list, and what the search leaves of it.
    whole_list: RefCell<Rc<ItemModel>>,
    list: RefCell<Rc<ItemModel>>,
    /// What it shows, if it has tracks.
    list_query: RefCell<Option<TrackQuery>>,
    /// Of the pages where it was changed.
    orders: RefCell<Vec<(Page, Order)>>,
    /// The Home section that fills the page.
    expanded: RefCell<Rc<ItemModel>>,
    recent_albums: RefCell<Rc<ItemModel>>,
    /// The artist whose page was opened last.
    artist: RefCell<Option<Group>>,
    artist_matches: RefCell<Rc<ItemModel>>,
    stations: RefCell<Vec<Station>>,
    /// The playlist or station in the dialog.
    edited: Cell<i64>,
    /// The track that a new playlist begins with, or 0.
    first_track: Cell<i64>,
    new_art: RefCell<NewArt>,
    /// The desktop's file dialog is open.
    choosing: Cell<bool>,
    queue: RefCell<Vec<LibraryTrack>>,
    autoplay: RefCell<Autoplay>,
    listening: RefCell<Listening>,
    /// The player's queue, once there was one.
    snapshot: RefCell<Option<Snapshot>>,
    /// What was last saved of it, and the place in it.
    saved_queue: RefCell<(String, String)>,
    /// Waits until the volume stays the same.
    volume_timer: slint::Timer,
    /// The accent color comes from the cover.
    auto_accent: Cell<bool>,
    cover_accent: Cell<Option<accent::Rgb>>,
    form: RefCell<Settings>,
    syncing: RefCell<HashSet<i64>>,
    /// Sources whose playlists are being synced, once per request.
    playlist_syncs: RefCell<Vec<i64>>,
    /// Rises with every change of the list, so that late results are dropped.
    list_version: Cell<u32>,
    message_version: Cell<u32>,
    full_size: Cell<Option<LogicalSize>>,
    was_maximized: Cell<bool>,
    /// The window is changing its size, between the animation and the mini player.
    resizing: Cell<bool>,
    /// What was asked for last, perhaps while resizing.
    wants_mini: Cell<bool>,
    pointer: Rc<Pointer>,
    tray: RefCell<Option<Tray>>,
    /// Neither minimized nor in the tray, as far as Kokum knows.
    on_screen: Cell<bool>,
    /// In the tray.
    hidden: Cell<bool>,
    /// Minimize it as soon as it is there.
    start_minimized: Cell<bool>,
    /// Bring it to the front as soon as it is there.
    raise_new: Cell<bool>,
    /// When the window lost the focus; `None` while it has it.
    unfocused: Cell<Option<Instant>>,
    anchor: Anchor,
    corner: Cell<slint::PhysicalPosition>,
    favorites_timer: slint::Timer,
    visual: RefCell<Visual>,
    /// The visualizer's levels in the interface.
    levels: Rc<VecModel<f32>>,
    /// Runs only while something moves.
    visual_timer: slint::Timer,
}

/// `covers` is the folder that keeps artwork.
pub fn start(
    ui: &MainWindow,
    library: Arc<Library>,
    covers: Option<PathBuf>,
    silent: bool,
) -> anyhow::Result<()> {
    let resolver = library.clone();
    let player = Player::new(
        Options { silent },
        move |track| resolver.stream(track).map_err(|e| e.to_string()),
        |event| post(move |c| c.player_event(event)),
    )?;
    let artwork = Rc::new(Artwork::new(&library, art::Disk(covers), |key, outcome| {
        post(move |c| {
            let retry = c.artwork.store(key.clone(), outcome);
            crate::model::artwork_changed(&key);
            if let Some(delay) = retry {
                slint::Timer::single_shot(delay, move || {
                    post(move |c| {
                        c.artwork.retry(&key);
                        crate::model::artwork_changed(&key);
                    });
                });
            }
        });
    }));
    let (jobs, queue) = channel::<Job>();
    let worker = library.clone();
    std::thread::spawn(move || queue.into_iter().for_each(|job| job(&worker)));

    let anchor = Anchor::detect();
    let controller = Rc::new(Controller {
        ui: ui.as_weak(),
        player,
        whole_list: RefCell::new(ItemModel::new(Rows::Tracks(Vec::new()), &artwork)),
        list: RefCell::new(ItemModel::new(Rows::Tracks(Vec::new()), &artwork)),
        expanded: RefCell::new(ItemModel::new(Rows::Tracks(Vec::new()), &artwork)),
        recent_albums: RefCell::new(ItemModel::new(Rows::Groups(Vec::new()), &artwork)),
        artist: RefCell::default(),
        artist_matches: RefCell::new(ItemModel::new(Rows::Groups(Vec::new()), &artwork)),
        stations: RefCell::default(),
        edited: Cell::default(),
        first_track: Cell::default(),
        new_art: RefCell::default(),
        choosing: Cell::default(),
        artwork,
        // The demo shouldn't take over the media keys.
        media: RefCell::new(if silent { None } else { Media::new() }),
        jobs,
        library,
        sections: RefCell::default(),
        hidden_sections: Cell::default(),
        queue: RefCell::default(),
        autoplay: RefCell::default(),
        list_query: RefCell::default(),
        orders: RefCell::default(),
        listening: RefCell::default(),
        snapshot: RefCell::default(),
        saved_queue: RefCell::default(),
        volume_timer: slint::Timer::default(),
        auto_accent: Cell::default(),
        cover_accent: Cell::default(),
        form: RefCell::default(),
        syncing: RefCell::default(),
        playlist_syncs: RefCell::default(),
        list_version: Cell::default(),
        message_version: Cell::default(),
        full_size: Cell::default(),
        was_maximized: Cell::default(),
        resizing: Cell::default(),
        wants_mini: Cell::default(),
        pointer: Rc::default(),
        tray: RefCell::default(),
        on_screen: Cell::default(),
        hidden: Cell::default(),
        start_minimized: Cell::default(),
        raise_new: Cell::default(),
        unfocused: Cell::new(Some(Instant::now())),
        anchor,
        corner: Cell::default(),
        favorites_timer: slint::Timer::default(),
        visual: RefCell::default(),
        levels: Rc::new(VecModel::from(vec![0.0; BANDS])),
        visual_timer: slint::Timer::default(),
    });
    ui.global::<App>().set_anchored(anchor != Anchor::Unsupported);
    CONTROLLER.set(Some(controller.clone()));
    controller.connect(ui);
    controller.show_providers();
    controller.start_visualizer(ui);
    controller.with_app(|app| app.set_version(env!("CARGO_PKG_VERSION").into()));
    controller.restore_layout();
    controller.restore_settings();
    controller.restore_playback();
    controller.refresh_stations();
    controller.navigate(Page::Home);
    controller.library_changed();
    for source in controller.library.db().sources()? {
        controller.sync(source.id);
    }
    controller.favorites_timer.start(slint::TimerMode::Repeated, FAVORITES_EVERY, || {
        post(|c| c.refresh_favorites());
    });
    Ok(())
}

/// Shows the window as the settings say; call it right before the event loop.
pub fn open_window() -> anyhow::Result<()> {
    CONTROLLER.with_borrow(Clone::clone).map_or(Ok(()), |c| c.open_window())
}

/// Ends playback; call it after the event loop.
pub fn stop() {
    if let Some(controller) = CONTROLLER.take() {
        controller.save_now();
        controller.tray.take();
        // Ending them properly takes up to a second, in which a new Kokum would find this one.
        std::mem::forget(controller.media.take());
    }
}

impl Controller {
    pub fn player(&self) -> &Player {
        &self.player
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    fn with_app(&self, f: impl FnOnce(App)) {
        if let Some(ui) = self.ui.upgrade() {
            f(ui.global::<App>());
        }
    }

    fn connect(self: &Rc<Self>, ui: &MainWindow) {
        let app = ui.global::<App>();
        // A weak reference, because the window outlives the controller.
        macro_rules! on {
            ($callback:ident, |$c:ident $(, $arg:ident)*| $body:expr) => {{
                let weak = Rc::downgrade(self);
                app.$callback(move |$($arg),*| {
                    if let Some($c) = weak.upgrade() { $body; }
                });
            }};
        }
        on!(on_navigate, |c, page| c.navigate(page));
        on!(on_shuffle_list, |c| c.shuffle_list());
        on!(on_sort_list, |c, choice| c.sort_list(choice as usize));
        on!(on_open_playlist, |c, id| c.open_playlist(id));
        on!(on_see_all, |c, section| c.see_all(section as usize));
        on!(on_open_group, |c, row| c.open_group(row as usize));
        on!(on_show_artist, |c, tab| c.show_artist(tab));
        on!(on_open_album_of, |c, id| c.open_album_of(id.into()));
        on!(on_open_artist, |c, name| c.open_artist_named(name.into()));
        on!(on_find_artists, |c, text| c.find_artists(text.into()));
        on!(on_merge_artist, |c, row| c.merge_artist(row as usize));
        on!(on_separate_artist, |c, name| c.separate_artist(name.into()));
        on!(on_toggle_section, |c, section| c.toggle_section(section as usize));
        on!(on_save_artist_options, |c| c.save_artist_options());
        on!(on_remove_artist_rule, |c, name| c.remove_artist_rule(name.into()));
        on!(on_search, |c, text| c.search(&text));
        on!(on_play, |c, section, index| c.play(section, index as usize));
        on!(on_track_action, |c, action, track| c.track_action(action, track.into()));
        on!(on_add_to_playlist, |c, track, playlist| c.add_to_playlist(track.into(), playlist.into()));
        on!(on_new_playlist, |c, track| c.new_playlist(track.into()));
        on!(on_sync_playlists, |c, id| c.sync_playlists(id.into(), false));
        on!(on_set_playlist_sync, |c, id, mode| c.set_playlist_sync(id.into(), mode));
        on!(on_expand, |c, title| c.expand(&title));
        on!(on_save_layout, |c| c.save_layout());
        on!(on_open_recent_album, |c, row| c.open_recent_album(row as usize));
        on!(on_play_station, |c, row| c.play_station(row as usize));
        on!(on_edit, |c, entry, id, action| c.edit(entry, id, action));
        on!(on_new_station, |c| c.new_station());
        on!(on_choose_dialog_art, |c| c.choose_picture(|c, picture| c.show_dialog_art(Some(picture))));
        on!(on_remove_dialog_art, |c| c.show_dialog_art(None));
        on!(on_accept_dialog, |c| c.accept_dialog());
        on!(on_show_hidden_playlists, |c| c.show_hidden_playlists());
        on!(on_toggle, |c| c.player.toggle());
        on!(on_next, |c| c.player.next());
        on!(on_previous, |c| c.player.previous());
        on!(on_seek, |c, ms| c.player.seek(ms.max(0.0) as u64));
        on!(on_seek_by, |c, ms| c.player.seek_by(ms.into()));
        on!(on_set_volume, |c, volume| c.set_volume(volume));
        on!(on_toggle_shuffle, |c| c.toggle_shuffle());
        on!(on_cycle_repeat, |c| c.cycle_repeat());
        on!(on_toggle_favorite, |c| c.toggle_favorite());
        on!(on_cycle_visualizer, |c| c.cycle_visualizer());
        on!(on_set_visualizer, |c, mode| c.set_visualizer(mode));
        on!(on_open_settings, |c, tab| c.open_settings(tab));
        on!(on_save_window_options, |c| c.save_window_options());
        on!(on_set_accent, |c, code| c.set_accent(&code));
        on!(on_set_auto_accent, |c| c.set_auto_accent());
        on!(on_set_field, |c, key, value| c.form.borrow_mut().insert(key.into(), value.into()));
        on!(on_clear_source_form, |c| c.clear_form());
        on!(on_add_source, |c, kind, name| c.add_source(kind.into(), name.into()));
        on!(on_sync_source, |c, id| c.sync(id.into()));
        on!(on_remove_source, |c, id| c.remove_source(id.into()));
        on!(on_set_mini, |c, mini| c.set_mini(mini));
        on!(on_collapsed, |c| c.collapsed());
        on!(on_minimize, |c| c.minimize());
        on!(on_close, |c| c.close());
        let weak = Rc::downgrade(self);
        // From the taskbar or the keyboard, or because the session ends.
        ui.window().on_close_requested(move || {
            if let Some(c) = weak.upgrade() {
                if session::is_ending() { drop(slint::quit_event_loop()) } else { c.close() }
            }
            CloseRequestResponse::KeepWindowShown
        });
        let weak = Rc::downgrade(self);
        ui.window().on_winit_window_event(move |window, event| match weak.upgrade() {
            Some(c) => {
                if let WinitEvent::Focused(focused) = event {
                    c.focus_changed(*focused);
                }
                if matches!(event, WinitEvent::RedrawRequested) {
                    if c.raise_new.take() {
                        slint::Timer::single_shot(NEW_WINDOW, || post(|c| c.raise()));
                    }
                    if c.start_minimized.take() {
                        slint::Timer::single_shot(NEW_WINDOW, || post(|c| c.minimize()));
                    }
                }
                c.pointer.event(window, event)
            }
            None => EventResult::Propagate,
        });
    }

    /// Runs a query, then shows its result.
    fn query<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Library) -> Result<T> + Send + 'static,
        show: impl FnOnce(&Rc<Self>, T) + Send + 'static,
    ) {
        let _ = self.jobs.send(Box::new(move |library| {
            let result = work(library);
            post(move |c| match result {
                Ok(value) => show(c, value),
                Err(e) => c.message(&e.to_string()),
            });
        }));
    }

    /// Runs something that may take long.
    fn spawn<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Library) -> T + Send + 'static,
        done: impl FnOnce(&Rc<Self>, T) + Send + 'static,
    ) {
        let library = self.library.clone();
        std::thread::spawn(move || {
            let result = work(&library);
            post(move |c| done(c, result));
        });
    }

    fn message(&self, text: &str) {
        self.with_app(|app| app.set_message(text.into()));
        let version = self.message_version.get() + 1;
        self.message_version.set(version);
        slint::Timer::single_shot(Duration::from_secs(6), move || {
            post(move |c| {
                if c.message_version.get() == version {
                    c.with_app(|app| app.set_message("".into()));
                }
            });
        });
    }

    // Browsing

    pub fn navigate(&self, page: Page) {
        self.with_app(|app| {
            if app.get_page() != page {
                app.set_search_text("".into());
            }
            app.set_page(page);
            app.set_playlist(-1);
        });
        match page {
            Page::Home => {
                self.title("Home");
                self.refresh_home(true);
            }
            Page::Settings => {
                self.title("Settings");
                self.with_app(|app| app.set_tray_available(tray::available()));
                self.refresh_sources();
                self.refresh_artist_rules();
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
            // These have their own entry points.
            Page::Playlist | Page::List | Page::Search | Page::Artist => {}
        }
    }

    fn page(&self) -> Option<Page> {
        self.ui.upgrade().map(|ui| ui.global::<App>().get_page())
    }

    /// The order of the page's list, if it can be changed.
    fn order(&self) -> Option<Order> {
        let page = self.page()?;
        let orders = self.orders.borrow();
        orders.iter().find(|(p, _)| *p == page).map(|(_, order)| order.clone()).or_else(|| Order::of(page))
    }

    fn change_order(&self, change: impl FnOnce(&mut Order)) {
        let (Some(page), Some(mut order)) = (self.page(), self.order()) else { return };
        change(&mut order);
        let mut orders = self.orders.borrow_mut();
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

    fn title(&self, title: &str) {
        self.with_app(|app| app.set_list_title(title.into()));
    }

    fn show_tracks(&self, title: &str, query: TrackQuery) {
        // Random and similar lists have no natural end.
        let limit = matches!(query, TrackQuery::Random | TrackQuery::Similar(_) | TrackQuery::Search(_));
        let shown = Some(query.clone());
        self.show_list(title, shown, move |library| {
            Ok(Rows::Tracks(library.db().tracks(&query, limit.then_some(500))?))
        });
    }

    fn show_groups(&self, title: &str, by: GroupBy) {
        self.show_list(title, None, move |library| Ok(Rows::Groups(library.db().groups(by)?)));
    }

    fn show_list(
        &self,
        title: &str,
        // Without one it shows groups.
        query: Option<TrackQuery>,
        rows: impl FnOnce(&Library) -> Result<Rows> + Send + 'static,
    ) {
        let version = self.list_version.get() + 1;
        self.list_version.set(version);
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
            if c.list_version.get() == version {
                *c.whole_list.borrow_mut() = ItemModel::new(rows, &c.artwork);
                c.with_app(|app| app.set_list_is_groups(query.is_none()));
                *c.list_query.borrow_mut() = query;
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
                    c.with_app(|app| {
                        app.set_page(Page::Playlist);
                        app.set_search_text("".into());
                        app.set_playlist(id);
                        app.set_playlist_row(row as i32);
                    });
                    c.show_tracks(&playlist.name, TrackQuery::Playlist(playlist.id));
                }
            },
        );
    }

    fn open_group(&self, row: usize) {
        let list = self.list.borrow().clone();
        let Some(group) = list.group(row) else { return };
        match self.ui.upgrade().map(|ui| ui.global::<App>().get_page()) {
            Some(Page::Albums | Page::Artist) => self.show_album(group),
            Some(Page::Artists) => self.open_artist(group),
            _ => self.show_page(&group.name, TrackQuery::Genre(group.name.clone())),
        }
    }

    pub fn open_artist(&self, artist: Group) {
        // Some are only named by albums.
        let tab = if artist.track_count == 0 { ArtistTab::Albums } else { ArtistTab::Tracks };
        self.with_app(|app| {
            app.set_page(Page::Artist);
            app.set_search_text("".into());
            app.set_playlist(-1);
            app.set_artist_names_open(false);
        });
        let (key, shown) = (artist.key.clone(), artist.name.clone());
        *self.artist.borrow_mut() = Some(artist);
        self.show_artist(tab);
        self.query(
            move |library| library.db().artist_names(&key),
            move |c, names| {
                if c.artist.borrow().as_ref().is_some_and(|a| a.name == shown) {
                    let others = names.into_iter().filter(|n| *n != shown).map(SharedString::from);
                    let others = VecModel::from_iter(others);
                    c.with_app(|app| app.set_artist_names(ModelRc::new(others)));
                }
            },
        );
    }

    pub fn show_artist(&self, tab: ArtistTab) {
        let Some(artist) = self.artist.borrow().clone() else { return };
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

    fn find_artists(&self, text: String) {
        let Some(key) = self.artist.borrow().as_ref().map(|a| a.key.clone()) else { return };
        self.query(
            move |library| library.db().artist_matches(&key, &text, MATCHES),
            |c, matches| {
                let model = ItemModel::new(Rows::Groups(matches), &c.artwork);
                c.with_app(|app| app.set_artist_matches(model.clone().into()));
                *c.artist_matches.borrow_mut() = model;
            },
        );
    }

    fn merge_artist(&self, row: usize) {
        let (artist, into) = (self.artist.borrow().clone(), self.artist_matches.borrow().group(row));
        if let (Some(artist), Some(into)) = (artist, into) {
            let name = into.name.clone();
            self.change_artists(Some(name), move |library| library.db().merge_artist(&artist.key, &into.key));
        }
    }

    fn separate_artist(&self, name: String) {
        let shown = self.artist.borrow().as_ref().map(|a| a.name.clone());
        self.change_artists(shown, move |library| library.db().separate_artist(&name));
    }

    fn remove_artist_rule(&self, name: String) {
        self.change_artists(None, move |library| library.db().remove_artist_rule(&name));
    }

    fn save_artist_options(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let value = |on| if on { "yes" } else { "no" };
        let (split, merge) = (value(app.get_split_artists()), value(app.get_merge_artists()));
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
                let on_page = c.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_page() == Page::Artist);
                if let Some(artist) = artist.filter(|_| on_page) {
                    c.open_artist(artist);
                }
            },
        );
    }

    fn refresh_artist_rules(&self) {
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

    fn open_recent_album(&self, row: usize) {
        let album = self.recent_albums.borrow().group(row);
        if let Some(album) = album {
            self.show_album(album);
        }
    }

    fn show_album(&self, album: Group) {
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

    /// Tracks that aren't one of the sidebar's pages.
    fn show_page(&self, title: &str, query: TrackQuery) {
        self.with_app(|app| {
            app.set_page(Page::List);
            app.set_search_text("".into());
            app.set_playlist(-1);
        });
        self.show_tracks(title, query);
    }

    fn see_all(&self, section: usize) {
        let Some((title, query)) = self.sections.borrow().get(section).map(|s| (s.title, s.query.clone()))
        else {
            return;
        };
        self.show_page(title, query);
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
        let whole = self.whole_list.borrow().clone();
        // The library has searched for these.
        let done = matches!(app.get_page(), Page::Tracks | Page::Search);
        let list = if done || typed.trim().is_empty() {
            whole
        } else {
            ItemModel::new(whole.search(&typed), &self.artwork)
        };
        app.set_list(list.clone().into());
        *self.list.borrow_mut() = list;
    }

    pub fn search(&self, text: &str) {
        let Some(page) = self.ui.upgrade().map(|ui| ui.global::<App>().get_page()) else { return };
        match page {
            // They have no list of their own.
            Page::Home | Page::Settings | Page::Search => {}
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

    /// `all` also draws new random tracks.
    fn refresh_home(&self, all: bool) {
        let current = self.listening.borrow().track.as_ref().filter(|t| !t.is_radio()).map(|t| t.id);
        let mut wanted = vec![
            ("Recently Played", TrackQuery::RecentlyPlayed),
            ("Most Played", TrackQuery::MostPlayed),
            ("Recently Added", TrackQuery::RecentlyAdded),
        ];
        wanted.extend(current.map(|id| ("Similar", TrackQuery::Similar(id))));
        wanted.push(("Random Tracks", TrackQuery::Random));
        let hidden = self.hidden_sections.get();
        wanted.retain(|(title, _)| !SECTIONS.iter().zip(hidden).any(|((t, _), hidden)| t == title && hidden));
        // Random order must not change under the pointer, so those lists are kept while they apply.
        let kept: Vec<_> = self
            .sections
            .borrow()
            .iter()
            .filter(|s| !all && matches!(s.query, TrackQuery::Random | TrackQuery::Similar(_)))
            .map(|s| (s.query.clone(), s.model.tracks()))
            .collect();
        let load = move |library: &Library| {
            let db = library.db();
            let empty = db.tracks(&TrackQuery::RecentlyAdded, Some(1))?.is_empty();
            let sections = wanted
                .into_iter()
                .map(|(title, query)| {
                    let tracks = match kept.iter().find(|(q, t)| *q == query && !t.is_empty()) {
                        Some((_, tracks)) => tracks.clone(),
                        None => db.tracks(&query, Some(SECTION))?,
                    };
                    Ok((title, query, tracks))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok((sections, empty))
        };
        self.query(load, |c, (loaded, empty)| {
            let sections: Vec<_> = loaded
                .into_iter()
                .filter(|(_, _, tracks)| !tracks.is_empty())
                .map(|(title, query, tracks)| HomeSection {
                    title,
                    query,
                    model: ItemModel::new(Rows::Tracks(tracks), &c.artwork),
                })
                .collect();
            let items: Vec<_> = sections
                .iter()
                .map(|s| Section {
                    title: s.title.into(),
                    show_plays: s.query == TrackQuery::MostPlayed,
                    items: s.model.clone().into(),
                })
                .collect();
            c.with_app(|app| {
                app.set_library_empty(empty);
                app.set_sections(ModelRc::new(VecModel::from(items)));
            });
            *c.sections.borrow_mut() = sections;
            c.refresh_expanded();
        });
    }

    pub fn expand(&self, title: &str) {
        self.with_app(|app| app.set_expanded(title.into()));
        self.refresh_expanded();
    }

    /// Follows the section's changes. As long as it has the same tracks, its scroll position stays.
    fn refresh_expanded(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let title = app.get_expanded();
        if title.is_empty() || title == app.get_queue_title() {
            return;
        }
        let Some(tracks) =
            self.sections.borrow().iter().find(|s| s.title == title.as_str()).map(|s| s.model.tracks())
        else {
            return app.set_expanded("".into());
        };
        let ids = |tracks: &[LibraryTrack]| tracks.iter().map(|t| t.id).collect::<Vec<_>>();
        if ids(&self.expanded.borrow().tracks()) == ids(&tracks) {
            crate::model::tracks_changed(&tracks);
        } else {
            *self.expanded.borrow_mut() = ItemModel::new(Rows::Tracks(tracks), &self.artwork);
        }
        app.set_expanded_items(self.expanded.borrow().clone().into());
    }

    fn refresh_recent_albums(&self) {
        self.query(
            |library| library.db().recent_albums(RECENT_ALBUMS),
            |c, albums| {
                let model = ItemModel::new(Rows::Groups(albums), &c.artwork);
                c.with_app(|app| app.set_recent_albums(model.clone().into()));
                *c.recent_albums.borrow_mut() = model;
            },
        );
    }

    fn refresh_playlists(&self) {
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

    /// Refreshes whatever shows the library.
    fn library_changed(&self) {
        self.refresh_sources();
        self.refresh_playlists();
        self.refresh_recent_albums();
        let Some(page) = self.ui.upgrade().map(|ui| ui.global::<App>().get_page()) else { return };
        match page {
            Page::Home => self.refresh_home(false),
            Page::Favorites => self.show_tracks("Favorites", TrackQuery::Favorites),
            Page::Artists | Page::Tracks | Page::Albums | Page::Genres => self.navigate(page),
            Page::Playlist => self.refresh_open_playlist(),
            _ => {}
        }
    }

    /// Shows what changed in the playlist that is open. Without a change the list keeps its place.
    fn refresh_open_playlist(&self) {
        let Some(id) = self.ui.upgrade().map(|ui| i64::from(ui.global::<App>().get_playlist())) else {
            return;
        };
        let load = move |library: &Library| {
            let db = library.db();
            let playlist = db.playlists()?.into_iter().find(|p| p.id == id);
            Ok((playlist, db.tracks(&TrackQuery::Playlist(id), None)?))
        };
        self.query(load, move |c, (playlist, tracks)| {
            if !c.shows_playlist(id) {
                return;
            }
            let Some(playlist) = playlist else { return c.navigate(Page::Home) };
            let ids = |tracks: &[LibraryTrack]| tracks.iter().map(|t| t.id).collect::<Vec<_>>();
            if ids(&tracks) == ids(&c.whole_list.borrow().tracks()) {
                c.title(&playlist.name);
            } else {
                c.show_tracks(&playlist.name, TrackQuery::Playlist(id));
            }
        });
    }

    // Playing

    /// See `App.play` for the meaning of `section`.
    fn play(&self, section: i32, index: usize) {
        let mut has_an_order = false;
        let mut tracks = match section {
            -1 => return self.player.jump(index),
            -2 => {
                has_an_order = self.list_query.borrow().as_ref().is_some_and(autoplay::has_an_order);
                self.list.borrow().tracks()
            }
            -3 => self.expanded.borrow().tracks(),
            _ => match self.sections.borrow().get(section as usize) {
                Some(section) => section.model.tracks(),
                None => return,
            },
        };
        if index >= tracks.len() {
            return;
        }
        self.autoplay.borrow_mut().restart(!has_an_order);
        if has_an_order {
            self.player.play(tracks, index);
        } else {
            // Autoplay finds the rest as soon as it plays.
            self.player.play(vec![tracks.swap_remove(index)], 0);
        }
    }

    // Autoplay

    /// Looks for more tracks if the queue is about to end.
    fn extend_queue(&self) {
        // A queue that waits for its first track isn't about to end.
        if self.listening.borrow().track.is_none() {
            return;
        }
        let Some(request) = self.autoplay.borrow().request(&self.queue.borrow(), self.repeats()) else {
            return;
        };
        self.autoplay.borrow_mut().pending = true;
        let after = request.after;
        self.spawn(
            move |library| library.autoplay(&request.seeds, &request.heard, request.count),
            move |c, found| {
                c.autoplay.borrow_mut().pending = false;
                if c.queue.borrow().last().map(|t| t.id) != Some(after) {
                    // It has changed meanwhile.
                    return c.extend_queue();
                }
                match found {
                    Ok(tracks) if tracks.is_empty() || !c.autoplay.borrow().is_on() => {}
                    Ok(tracks) => {
                        c.autoplay.borrow_mut().offered(&tracks);
                        c.player.extend(tracks, after);
                    }
                    Err(e) => log::warn!("Autoplay found nothing: {e}"),
                }
            },
        );
    }

    fn repeats(&self) -> bool {
        self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_repeat() != RepeatMode::Off)
    }

    /// Takes out what Autoplay added and nobody has heard yet.
    fn drop_autoplay(&self) {
        let waiting = self.autoplay.borrow().waiting(&self.queue.borrow());
        if !waiting.is_empty() {
            self.player.remove_upcoming(waiting);
        }
    }

    /// From a track's menu.
    fn track_action(&self, action: TrackAction, id: i64) {
        self.query(
            move |library| library.db().track(id),
            move |c, track| match action {
                TrackAction::Favorite => {
                    let favorite = !track.favorite;
                    c.set_favorite(track, favorite);
                }
                TrackAction::PlayNext | TrackAction::PlayLast => {
                    let next = action == TrackAction::PlayNext;
                    let place = if next { "plays next" } else { "is at the end of the queue" };
                    c.message(&format!("\u{201c}{}\u{201d} {place}", track.title));
                    if !next && !c.repeats() {
                        // The user's own tracks come before those, and others follow.
                        c.drop_autoplay();
                    }
                    c.autoplay.borrow_mut().adopt(track.id);
                    c.player.add(vec![track], next);
                }
                TrackAction::RemoveFromPlaylist => c.remove_from_playlist(track),
            },
        );
    }

    fn toggle_shuffle(&self) {
        self.with_app(|app| {
            let on = !app.get_shuffle();
            app.set_shuffle(on);
            self.player.set_shuffle(on);
        });
    }

    fn cycle_repeat(&self) {
        self.with_app(|app| {
            let (mode, repeat) = match app.get_repeat() {
                RepeatMode::Off => (RepeatMode::All, Repeat::All),
                RepeatMode::All => (RepeatMode::One, Repeat::One),
                RepeatMode::One => (RepeatMode::Off, Repeat::Off),
            };
            app.set_repeat(mode);
            self.player.set_repeat(repeat);
            self.save(vec![(REPEAT, repeat_name(mode).into())]);
        });
        self.extend_queue();
    }

    fn set_volume(&self, volume: f32) {
        self.player.set_volume(volume);
        self.volume_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(1), || {
            post(|c| c.save(vec![(VOLUME, c.volume())]));
        });
    }

    fn volume(&self) -> String {
        self.ui.upgrade().map_or(1.0, |ui| ui.global::<App>().get_volume()).to_string()
    }

    // After a restart

    fn restore_playback(&self) {
        self.with_app(|app| {
            let volume = self.saved(VOLUME).and_then(|v| v.parse().ok()).filter(|v| (0.0..=1.0).contains(v));
            if let Some(volume) = volume {
                app.set_volume(volume);
            }
            self.player.set_volume(app.get_volume());
            let (mode, repeat) = match self.saved(REPEAT).as_deref() {
                Some("all") => (RepeatMode::All, Repeat::All),
                Some("one") => (RepeatMode::One, Repeat::One),
                _ => (RepeatMode::Off, Repeat::Off),
            };
            app.set_repeat(mode);
            self.player.set_repeat(repeat);
        });
        self.query(
            |library| {
                let db = library.db();
                let Some(text) = db.preference(QUEUE)? else { return Ok(None) };
                let queue: saved::Queue = match serde_json::from_str(&text) {
                    Ok(queue) => queue,
                    Err(e) => {
                        log::warn!("the last queue can't be read: {e}");
                        return Ok(None);
                    }
                };
                let place = db.preference(PLACE)?.and_then(|p| Place::parse(&p)).unwrap_or_default();
                let tracks = db.tracks_by_id(&queue.tracks)?;
                Ok(Some((queue, place, tracks)))
            },
            |c, found| {
                let Some((queue, place, tracks)) = found else { return };
                // The user was faster.
                if c.snapshot.borrow().is_some() {
                    return;
                }
                c.with_app(|app| app.set_shuffle(queue.shuffle));
                c.player.restore(queue.snapshot(place), tracks, place.ms);
                c.autoplay.borrow_mut().restore(queue.autoplay);
            },
        );
    }

    /// Shows the track that waits to be played.
    fn restored(&self, track: LibraryTrack, ms: u64) {
        self.with_app(|app| {
            app.set_now(self.item_now(&track));
            app.set_live(track.is_radio());
            app.set_has_track(true);
            app.set_playing(false);
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(&track);
        }
        *self.listening.borrow_mut() =
            Listening { track: Some(track.clone()), position_ms: ms, ..Listening::default() };
        self.position(ms, track.duration_ms);
        self.update_media(Some(false));
        self.load_cover(track);
        if self.page() == Some(Page::Home) {
            self.refresh_home(false);
        }
    }

    /// What has changed of the queue and the place in it since this was last called.
    fn unsaved(&self) -> Vec<(&'static str, String)> {
        let snapshot = self.snapshot.borrow();
        let Some(snapshot) = &*snapshot else { return Vec::new() };
        let listening = self.listening.borrow();
        // It is just being restored.
        if listening.track.is_none() && !snapshot.tracks.is_empty() {
            return Vec::new();
        }
        let ms = if listening.ended { 0 } else { listening.position_ms };
        let place = Place { position: snapshot.position, ms }.text();
        let queue = saved::Queue::new(snapshot, self.autoplay.borrow().save());
        let queue = serde_json::to_string(&queue).unwrap_or_default();
        let mut saved = self.saved_queue.borrow_mut();
        let mut values = Vec::new();
        if saved.0 != queue {
            saved.0.clone_from(&queue);
            values.push((QUEUE, queue));
        }
        if saved.1 != place {
            saved.1.clone_from(&place);
            values.push((PLACE, place));
        }
        values
    }

    fn save_queue(&self) {
        let values = self.unsaved();
        if !values.is_empty() {
            self.save(values);
        }
    }

    /// Before Kokum ends, when nothing else would get to it.
    fn save_now(&self) {
        let mut values = self.unsaved();
        if self.volume_timer.running() {
            values.push((VOLUME, self.volume()));
        }
        let db = self.library.db();
        if let Err(e) = values.iter().try_for_each(|(key, value)| db.set_preference(key, value)) {
            log::warn!("the queue wasn't saved: {e}");
        }
    }

    // Radio

    fn refresh_stations(&self) {
        self.query(
            |library| library.db().stations(),
            |c, stations| {
                let tracks: Vec<_> = stations.iter().map(Station::track).collect();
                *c.stations.borrow_mut() = stations;
                // Those in the queue.
                crate::model::tracks_changed(&tracks);
                c.station_changed(&tracks);
                let model = ItemModel::new(Rows::Stations(tracks), &c.artwork);
                c.with_app(|app| app.set_stations(model.into()));
            },
        );
    }

    /// Shows the new name and artwork of the station that is playing.
    fn station_changed(&self, stations: &[LibraryTrack]) {
        let Some(old) = self.listening.borrow().track.clone().filter(LibraryTrack::is_radio) else { return };
        let Some(new) = stations.iter().find(|s| s.id == old.id && **s != old).cloned() else { return };
        self.listening.borrow_mut().track = Some(new.clone());
        self.with_app(|app| {
            // The song stays.
            let subtitle = app.get_now().subtitle;
            app.set_now(Item { subtitle, ..self.item_now(&new) });
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(&new);
        }
        self.update_media(Some(self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_playing())));
        self.load_cover(new);
    }

    /// The player keeps stations as they were when they were queued.
    fn current_station(&self, track: LibraryTrack) -> LibraryTrack {
        let stations = self.stations.borrow();
        let station = stations.iter().find(|s| track.is_radio() && -s.id == track.id);
        station.map_or(track, Station::track)
    }

    /// The others go into the queue, so that "next" changes the station.
    fn play_station(&self, index: usize) {
        let tracks: Vec<_> = self.stations.borrow().iter().map(Station::track).collect();
        if index < tracks.len() {
            self.autoplay.borrow_mut().restart(false);
            self.player.play(tracks, index);
        }
    }

    // Editing playlists and stations

    pub fn new_station(&self) {
        self.edited.set(0);
        self.open_dialog(Dialog::NewStation, &Item::default(), "");
    }

    /// Something from the menu of a playlist or station.
    pub fn edit(self: &Rc<Self>, entry: Entry, id: i32, action: EntryAction) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let playlist = entry == Entry::Playlist;
        let items = if playlist { app.get_playlists() } else { app.get_stations() };
        let Some(item) = items.iter().find(|i| i.id == id) else { return };
        // Stations have the ids of their tracks.
        let id = if playlist { i64::from(id) } else { -i64::from(id) };
        match action {
            EntryAction::ChooseArt => {
                self.choose_picture(move |c, (data, _)| c.save_picture(playlist, id, Some(data)));
            }
            EntryAction::RemoveArt => self.save_picture(playlist, id, None),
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
                    self.edited.set(id);
                    self.open_dialog(dialog, &item, url);
                    if dialog == Dialog::RemoveStation {
                        let note = format!("\u{201c}{}\u{201d} will be removed from the list.", item.title);
                        app.set_dialog_note(note.into());
                    }
                    return;
                }
                self.query(
                    move |library| library.playlist_servers(id),
                    move |c, servers| {
                        // It may have been renamed or removed meanwhile.
                        let Some(ui) = c.ui.upgrade() else { return };
                        let app = ui.global::<App>();
                        let Some(item) = app.get_playlists().iter().find(|i| i64::from(i.id) == id) else {
                            return;
                        };
                        c.edited.set(id);
                        c.open_dialog(dialog, &item, "");
                        let removing = dialog == Dialog::RemovePlaylist;
                        app.set_dialog_on_server(removing && !servers.told.is_empty());
                        let note = if removing {
                            removal_note(&item.title, &servers)
                        } else {
                            rename_note(&servers)
                        };
                        app.set_dialog_note(note.into());
                    },
                );
            }
        }
    }

    /// For the demo: a right click on a track, then on "Add to playlist".
    pub fn show_track_menu(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let click = |x, y, button| {
            let position = slint::LogicalPosition::new(x, y);
            for event in [
                WindowEvent::PointerMoved { position },
                WindowEvent::PointerPressed { position, button },
                WindowEvent::PointerReleased { position, button },
            ] {
                ui.window().dispatch_event(event);
            }
        };
        click(300.0, 455.0, PointerEventButton::Right);
        click(340.0, 455.0 + 5.0 * 28.0, PointerEventButton::Left);
    }

    /// Asks for the name of a new playlist, which begins with this track unless it is 0.
    pub fn new_playlist(&self, track: i64) {
        let queue = if track == 0 { self.queued().len() } else { 0 };
        self.query(
            move |library| Ok(if track == 0 { None } else { library.db().track(track).ok() }),
            move |c, first| {
                c.edited.set(0);
                c.first_track.set(first.as_ref().map_or(0, |t| t.id));
                c.open_dialog(Dialog::NewPlaylist, &Item::default(), "");
                c.with_app(|app| {
                    app.set_dialog_queue(queue as i32);
                    if let Some(first) = first {
                        let note = format!("\u{201c}{}\u{201d} will be its first track.", first.title);
                        app.set_dialog_note(note.into());
                    }
                });
            },
        );
    }

    /// The tracks in the queue, without radio stations.
    fn queued(&self) -> Vec<i64> {
        self.queue.borrow().iter().filter(|t| !t.is_radio()).map(|t| t.id).collect()
    }

    fn create_playlist(&self, name: String, tracks: Vec<i64>) {
        let from_menu = self.first_track.get() != 0;
        self.query(
            move |library| {
                let mut db = library.db();
                let id = db.create_playlist(&name, &tracks)?;
                Ok((id, name, db.playlist_sources(id)?))
            },
            move |c, (id, name, sources)| {
                c.playlists_changed(sources);
                if from_menu {
                    // The user stays where the track is.
                    c.message(&format!("Added to the new playlist \u{201c}{name}\u{201d}"));
                } else {
                    c.open_playlist(id as i32);
                }
            },
        );
    }

    fn add_to_playlist(&self, track: i64, playlist: i64) {
        self.query(
            move |library| {
                let mut db = library.db();
                let added = db.add_to_playlist(playlist, &[track])? > 0;
                let name = db.playlists()?.into_iter().find(|p| p.id == playlist).map(|p| p.name);
                Ok((added, db.track(track)?, name.unwrap_or_default()))
            },
            |c, (added, track, name)| {
                let how = if added { "was added to" } else { "is already in" };
                c.message(&format!("\u{201c}{}\u{201d} {how} \u{201c}{name}\u{201d}", track.title));
                if added {
                    c.playlists_changed(vec![track.source_id]);
                }
            },
        );
    }

    /// Takes it out of the playlist that is open.
    fn remove_from_playlist(&self, track: LibraryTrack) {
        let Some(playlist) = self.ui.upgrade().map(|ui| i64::from(ui.global::<App>().get_playlist())) else {
            return;
        };
        self.query(
            move |library| library.db().remove_from_playlist(playlist, track.id),
            move |c, ()| c.playlists_changed(vec![track.source_id]),
        );
    }

    /// Shows the change, and tells the sources that it is about.
    fn playlists_changed(&self, sources: Vec<i64>) {
        self.refresh_playlists();
        if self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_page() == Page::Playlist) {
            self.refresh_open_playlist();
        }
        sources.into_iter().for_each(|id| self.sync_playlists(id, true));
    }

    /// Syncs one source's playlists. A failure is always shown with the source; `tell` also says so at
    /// once, because the user has just changed something.
    fn sync_playlists(&self, id: i64, tell: bool) {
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

    fn set_playlist_sync(&self, id: i64, mode: i32) {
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

    fn open_dialog(&self, dialog: Dialog, item: &Item, url: &str) {
        *self.new_art.borrow_mut() = NewArt::Keep;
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
    fn choose_picture(
        self: &Rc<Self>,
        then: impl FnOnce(&Rc<Self>, (Vec<u8>, art::Pixels)) + Send + 'static,
    ) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.choosing.replace(true) {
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
            c.choosing.set(false);
            if let Some(file) = file {
                c.import_picture(file.path(), then);
            }
        });
        if picked.is_err() {
            self.choosing.set(false);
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

    fn show_dialog_art(&self, picture: Option<(Vec<u8>, art::Pixels)>) {
        self.with_app(|app| {
            app.set_dialog_error("".into());
            app.set_dialog_has_art(picture.is_some());
            *self.new_art.borrow_mut() = match picture {
                Some((data, pixels)) => {
                    app.set_dialog_art(Image::from_rgba8(pixels));
                    NewArt::Picture(data)
                }
                None => NewArt::Remove,
            };
        });
    }

    fn save_picture(&self, playlist: bool, id: i64, picture: Option<Vec<u8>>) {
        self.query(
            move |library| {
                let mut db = library.db();
                if playlist {
                    db.set_playlist_picture(id, picture.as_deref())
                } else {
                    db.set_station_picture(id, picture.as_deref())
                }
            },
            move |c, ()| if playlist { c.refresh_playlists() } else { c.refresh_stations() },
        );
    }

    fn accept_dialog(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let (id, name) = (self.edited.get(), app.get_dialog_name().trim().to_owned());
        let close = |app: &App| app.set_dialog(Dialog::None);
        match app.get_dialog() {
            Dialog::None => {}
            Dialog::NewStation | Dialog::EditStation => {
                self.save_station(id, name, app.get_dialog_url().into())
            }
            Dialog::NewPlaylist | Dialog::RenamePlaylist if name.is_empty() => {}
            Dialog::NewPlaylist => {
                close(&app);
                let tracks = match self.first_track.get() {
                    0 if app.get_dialog_use_queue() => self.queued(),
                    0 => Vec::new(),
                    track => vec![track],
                };
                self.create_playlist(name, tracks);
            }
            Dialog::RenamePlaylist => {
                close(&app);
                self.change_playlist(id, move |library| library.db().rename_playlist(id, &name));
            }
            Dialog::RemovePlaylist => {
                close(&app);
                self.change_playlist(id, move |library| library.remove_playlist(id));
            }
            Dialog::RemoveStation => {
                close(&app);
                self.query(move |library| library.db().remove_station(id), |c, ()| c.refresh_stations());
            }
        }
    }

    fn change_playlist(&self, id: i64, change: impl FnOnce(&Library) -> Result<()> + Send + 'static) {
        self.query(
            move |library| {
                // Before it is gone.
                let sources = library.db().playlist_sources(id)?;
                change(library).map(|()| sources)
            },
            |c, sources| c.playlists_changed(sources),
        );
    }

    fn shows_playlist(&self, id: i64) -> bool {
        self.ui.upgrade().is_some_and(|ui| {
            let app = ui.global::<App>();
            app.get_page() == Page::Playlist && i64::from(app.get_playlist()) == id
        })
    }

    /// Adds a station when `id` is 0. The dialog stays open until the address has answered.
    fn save_station(&self, id: i64, name: String, url: String) {
        let art = self.new_art.take();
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
                        && c.edited.get() == id
                        && app.get_dialog_busy();
                    match &result {
                        Ok(_) if same => app.set_dialog(Dialog::None),
                        Ok(_) => {}
                        Err(e) if same => {
                            app.set_dialog_busy(false);
                            app.set_dialog_error(sentence(e).into());
                            // Unless another was picked meanwhile.
                            let mut new = c.new_art.borrow_mut();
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

    fn show_hidden_playlists(&self) {
        self.query(|library| library.db().show_hidden_playlists(), |c, ()| c.playlists_changed(Vec::new()));
    }

    // Layout

    fn restore_layout(&self) {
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

    fn save_layout(&self) {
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

    // Settings

    fn saved(&self, key: &str) -> Option<String> {
        self.library.db().preference(key).unwrap_or_else(|e| {
            log::warn!("{e}");
            None
        })
    }

    fn save(&self, values: Vec<(&'static str, String)>) {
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

    fn restore_settings(self: &Rc<Self>) {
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

    pub fn toggle_section(&self, section: usize) {
        let mut hidden = self.hidden_sections.get();
        let Some(changed) = hidden.get_mut(section) else { return };
        *changed = !*changed;
        self.show_sections(hidden);
        self.save(vec![(HIDDEN_SECTIONS, hidden_names(hidden))]);
        self.refresh_home(false);
    }

    fn show_sections(&self, hidden: Hidden) {
        self.hidden_sections.set(hidden);
        let choice = |((title, _), hidden): (&(&str, &str), bool)| SectionChoice {
            title: (*title).into(),
            shown: !hidden,
        };
        let choices = VecModel::from_iter(SECTIONS.iter().zip(hidden).map(choice));
        self.with_app(|app| {
            app.set_section_choices(ModelRc::new(choices));
            app.set_queue_only(hidden.iter().all(|h| *h));
        });
    }

    fn save_window_options(self: &Rc<Self>) {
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

    fn set_accent(&self, code: &str) {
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
    fn follow_cover(&self) {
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

    // Tray

    /// Adds or removes the icon, as the settings say.
    fn refresh_tray(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        let wanted = app.get_show_tray()
            || app.get_close_action() == CloseAction::Tray
            || app.get_start_action() == StartAction::Tray;
        // The demo leaves the desktop alone.
        if !wanted || self.media.borrow().is_none() && cfg!(target_os = "linux") {
            self.tray.take();
            return;
        }
        let missing = self.tray.borrow().is_none();
        if missing && tray::available() {
            match self.new_tray() {
                Ok(tray) => *self.tray.borrow_mut() = Some(tray),
                Err(e) => log::warn!("no tray icon: {e}"),
            }
            self.update_tray();
        }
    }

    fn new_tray(self: &Rc<Self>) -> std::result::Result<Tray, slint::PlatformError> {
        let tray = Tray::new()?;
        macro_rules! on {
            ($callback:ident, |$c:ident| $body:expr) => {{
                let weak = Rc::downgrade(self);
                tray.$callback(move || {
                    if let Some($c) = weak.upgrade() {
                        $body;
                    }
                });
            }};
        }
        on!(on_icon_clicked, |c| c.tray_clicked());
        on!(on_toggle, |c| c.player.toggle());
        on!(on_next, |c| c.player.next());
        on!(on_previous, |c| c.player.previous());
        on!(on_show_window, |c| c.show_window());
        on!(on_hide_window, |c| c.hide_window());
        on!(on_settings, |c| {
            c.navigate(Page::Settings);
            c.show_window();
        });
        tray.on_quit(|| drop(slint::quit_event_loop()));
        tray.show()?;
        Ok(tray)
    }

    fn update_tray(&self) {
        let (tray, Some(ui)) = (self.tray.borrow(), self.ui.upgrade()) else { return };
        let Some(tray) = &*tray else { return };
        let app = ui.global::<App>();
        let now = app.get_now();
        tray.set_song(if now.subtitle.is_empty() {
            now.title
        } else {
            format!("{} \u{2013} {}", now.title, now.subtitle).into()
        });
        tray.set_has_track(app.get_has_track());
        tray.set_playing(app.get_playing());
        tray.set_window_shown(self.on_screen.get());
    }

    fn tray_clicked(self: &Rc<Self>) {
        // Behind other windows it should come to the front first.
        let in_front = self.unfocused.get().is_none_or(|since| since.elapsed() < CLICK);
        if self.on_screen.get() && in_front { self.hide_window() } else { self.show_window() }
    }

    // Visualizer

    fn start_visualizer(self: &Rc<Self>, ui: &MainWindow) {
        let app = ui.global::<App>();
        app.set_levels(self.levels.clone().into());
        let weak = Rc::downgrade(self);
        app.on_wave(move |_, layer, width, height| {
            let path = weak.upgrade().map(|c| c.visual.borrow().wave(layer as usize, width, height));
            path.unwrap_or_default().into()
        });
        let saved = self.saved(VISUALIZER);
        self.show_visualizer(match saved.as_deref() {
            Some("off") => VisualizerMode::Off,
            Some("bars") => VisualizerMode::Bars,
            _ => VisualizerMode::Waves,
        });
    }

    fn show_visualizer(&self, mode: VisualizerMode) {
        self.with_app(|app| app.set_visualizer(mode));
        self.player.measure_levels(mode != VisualizerMode::Off);
    }

    pub fn cycle_visualizer(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.set_visualizer(match ui.global::<App>().get_visualizer() {
            VisualizerMode::Waves => VisualizerMode::Bars,
            VisualizerMode::Bars => VisualizerMode::Off,
            VisualizerMode::Off => VisualizerMode::Waves,
        });
    }

    fn set_visualizer(&self, mode: VisualizerMode) {
        self.show_visualizer(mode);
        let name = match mode {
            VisualizerMode::Waves => "waves",
            VisualizerMode::Bars => "bars",
            VisualizerMode::Off => "off",
        };
        self.save(vec![(VISUALIZER, name.into())]);
    }

    fn show_levels(&self, levels: &Levels) {
        self.visual.borrow_mut().hear(levels, Instant::now());
        if !self.visual_timer.running() {
            self.visual_timer.start(slint::TimerMode::Repeated, visual::FRAME, || post(|c| c.draw_levels()));
        }
    }

    fn draw_levels(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let moving = self.visual.borrow_mut().step(Instant::now());
        if !moving {
            self.visual_timer.stop();
        } else if self.hidden.get() || ui.window().with_winit_window(|w| w.is_minimized()) == Some(Some(true))
        {
            return;
        }
        for (i, level) in self.visual.borrow().levels().iter().enumerate() {
            self.levels.set_row_data(i, *level);
        }
        let app = ui.global::<App>();
        app.set_frame(if moving { app.get_frame() % 1_000_000 + 1 } else { 0 });
    }

    fn toggle_favorite(&self) {
        let Some(track) = self.listening.borrow().track.clone().filter(|t| !t.is_radio()) else { return };
        let favorite = !track.favorite;
        self.set_favorite(track, favorite);
    }

    fn set_favorite(&self, track: LibraryTrack, favorite: bool) {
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
    fn tracks_changed(&self, ids: Vec<i64>) {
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
    fn refresh_favorites(&self) {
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

    fn player_event(self: &Rc<Self>, event: Event) {
        let changes_tray = !matches!(event, Event::Position { .. } | Event::Levels(_) | Event::Failed { .. });
        match event {
            Event::Queue { upcoming } => {
                let upcoming: Vec<_> = upcoming.into_iter().map(|t| self.current_station(t)).collect();
                if upcoming.is_empty() {
                    self.clear_player();
                }
                if let Some(next) = upcoming.get(1).cloned() {
                    let disk = self.artwork.disk().clone();
                    self.spawn(move |library| art::prepare(library, &disk, &next), |_, ()| {});
                }
                let model = ItemModel::new(Rows::Tracks(upcoming.clone()), &self.artwork);
                self.with_app(|app| app.set_queue(model.into()));
                self.autoplay.borrow_mut().queue_changed(&upcoming);
                let added = self.autoplay.borrow().waiting(&upcoming).len();
                self.with_app(|app| app.set_autoplay_count(added as i32));
                *self.queue.borrow_mut() = upcoming;
                self.extend_queue();
            }
            Event::Changed(snapshot) => {
                *self.snapshot.borrow_mut() = Some(snapshot);
                self.save_queue();
            }
            Event::Restored { track, ms } => self.restored(self.current_station(track), ms),
            Event::Started(track) => self.track_started(self.current_station(track)),
            Event::Position { ms, duration_ms } => self.position(ms, duration_ms),
            Event::Levels(levels) => self.show_levels(&levels),
            Event::Paused(paused) => {
                self.with_app(|app| app.set_playing(!paused && app.get_has_track()));
                self.update_media(Some(!paused));
                if paused {
                    self.save_queue();
                }
            }
            Event::Stopped => {
                self.listening.borrow_mut().ended = true;
                self.save_queue();
                self.with_app(|app| app.set_playing(false));
                self.update_media(None);
            }
            Event::StreamTitle(title) => self.stream_title(&title),
            Event::Failed { track, reason } if track.is_radio() => {
                self.message(&format!("Couldn\u{2019}t play \u{201c}{}\u{201d}: {reason}", track.title));
            }
            Event::Failed { track, reason } => {
                self.message(&format!("Skipped \u{201c}{}\u{201d}: {reason}", track.title));
            }
        }
        if changes_tray {
            self.update_tray();
        }
    }

    fn clear_player(&self) {
        *self.listening.borrow_mut() = Listening::default();
        self.cover_accent.set(None);
        self.follow_cover();
        self.with_app(|app| {
            app.set_has_track(false);
            app.set_live(false);
            app.set_has_backdrop(false);
            app.set_now(Item::default());
            app.set_position_ms(0.0);
            app.set_duration_ms(0.0);
            app.set_position_text(time(0).into());
            app.set_duration_text(time(0).into());
        });
    }

    /// The station stays in the title, and its song takes the artist's place.
    fn stream_title(&self, song: &str) {
        let Some(station) = self.listening.borrow().track.clone().filter(LibraryTrack::is_radio) else {
            return;
        };
        let song = if song.trim().is_empty() { &station.artist } else { song.trim() };
        self.with_app(|app| {
            let mut now = app.get_now();
            now.subtitle = song.into();
            app.set_now(now);
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(&LibraryTrack { artist: song.into(), ..station });
        }
    }

    fn update_media(&self, playing: Option<bool>) {
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.state(playing, self.listening.borrow().position_ms);
        }
    }

    fn track_started(&self, track: LibraryTrack) {
        let changed = self.listening.borrow().track.as_ref().map(|t| t.id) != Some(track.id);
        self.with_app(|app| {
            app.set_now(self.item_now(&track));
            app.set_live(track.is_radio());
            app.set_has_track(true);
            app.set_playing(true);
        });
        if let Some(media) = &mut *self.media.borrow_mut() {
            media.track(&track);
        }
        if !track.is_radio() {
            let last = self.listening.borrow();
            let skipped = last.track.as_ref().filter(|_| !last.counted && last.heard_ms < SKIPPED_MS);
            self.autoplay.borrow_mut().started(track.id, skipped.map(|t| t.id));
        }
        *self.listening.borrow_mut() = Listening { track: Some(track.clone()), ..Listening::default() };
        self.update_media(Some(true));

        let id = track.id;
        self.load_cover(track.clone());
        // The queue's copy may be older than the last change.
        self.tracks_changed(vec![id]);
        self.report(track, PlaybackReport::Started);
        if changed && self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_page() == Page::Home) {
            self.refresh_home(false);
        }
    }

    /// With the thumbnail, if it is there, until the large cover is.
    fn item_now(&self, track: &LibraryTrack) -> Item {
        let mut item = track_item(track);
        if let Some(image) = self.artwork.thumb(track) {
            item.art = image;
            item.has_art = true;
        }
        item
    }

    fn load_cover(&self, track: LibraryTrack) {
        let (id, disk) = (track.id, self.artwork.disk().clone());
        self.spawn(
            move |library| art::cover(library, &disk, &track),
            move |c, cover| c.show_cover(id, cover),
        );
    }

    fn show_cover(&self, id: i64, cover: Option<art::Cover>) {
        if self.listening.borrow().track.as_ref().map(|t| t.id) != Some(id) {
            return;
        }
        self.cover_accent.set(cover.as_ref().and_then(|c| c.accent));
        self.follow_cover();
        self.with_app(|app| {
            app.set_has_backdrop(cover.is_some());
            let now = app.get_now();
            let [top, bottom] = match &cover {
                Some(cover) => cover.colors.map(|[r, g, b]| slint::Color::from_rgb_u8(r, g, b)),
                None => [now.top, now.bottom],
            };
            app.set_visual_top(top);
            app.set_visual_bottom(bottom);
            if let Some(art::Cover { image: cover, backdrop, .. }) = cover {
                let mut now = app.get_now();
                now.art = Image::from_rgba8(cover);
                now.has_art = true;
                app.set_now(now);
                app.set_backdrop(Image::from_rgba8(backdrop));
            }
        });
    }

    fn position(&self, ms: u64, duration_ms: u64) {
        self.with_app(|app| {
            app.set_position_ms(ms as f32);
            app.set_duration_ms(duration_ms as f32);
            app.set_position_text(time(ms).into());
            app.set_duration_text(if app.get_live() { "Live".into() } else { time(duration_ms).into() });
        });
        let mut listening = self.listening.borrow_mut();
        // Seeking isn't listening: only small steps forward count.
        let step = ms.saturating_sub(listening.position_ms);
        listening.position_ms = ms;
        if step < 2000 {
            listening.heard_ms += step;
        }
        if !listening.counted && duration_ms > 0 && listening.heard_ms >= PLAYED_MS.min(duration_ms / 2) {
            listening.counted = true;
            if let Some(track) = listening.track.clone() {
                drop(listening);
                self.report(track, PlaybackReport::Played);
            }
        }
    }

    fn report(&self, track: LibraryTrack, report: PlaybackReport) {
        if track.is_radio() {
            return;
        }
        let id = track.id;
        self.spawn(
            move |library| library.report_playback(&track, report),
            move |c, result| {
                if let Err(e) = result {
                    log::warn!("playback wasn't reported: {e}");
                }
                if report == PlaybackReport::Played {
                    c.tracks_changed(vec![id]);
                    if c.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_page() == Page::Home) {
                        c.refresh_home(false);
                    }
                }
            },
        );
    }

    // Sources

    fn show_providers(&self) {
        let providers: Vec<_> = self
            .library
            .registry()
            .iter()
            .map(|p| {
                let fields: Vec<_> = p
                    .fields
                    .iter()
                    .map(|f| FieldItem {
                        key: f.key.into(),
                        label: f.label.into(),
                        placeholder: f.placeholder.into(),
                        secret: f.kind == FieldKind::Secret,
                    })
                    .collect();
                ProviderItem {
                    kind: p.kind.into(),
                    name: p.name.into(),
                    description: p.description.into(),
                    note: p.note.into(),
                    fields: ModelRc::new(VecModel::from(fields)),
                }
            })
            .collect();
        self.with_app(|app| app.set_providers(ModelRc::new(VecModel::from(providers))));
    }

    fn refresh_sources(&self) {
        self.query(
            |library| {
                let sources = library.db().sources()?;
                Ok(sources.into_iter().map(|s| (library.playlist_sync(&s), s)).collect::<Vec<_>>())
            },
            |c, sources| {
                let (syncing, playlist_syncs) = (c.syncing.borrow(), c.playlist_syncs.borrow());
                let items: Vec<_> = sources
                    .into_iter()
                    .map(|(mode, s)| {
                        let provider = c.library.registry().get(&s.kind).ok();
                        let kind = provider.map_or(s.kind.as_str(), |d| d.name).into();
                        let playlist_syncing = playlist_syncs.contains(&s.id);
                        let syncing = syncing.contains(&s.id);
                        let tracks = count(s.track_count as usize);
                        SourceItem {
                            note: provider.map_or("", |d| d.note).into(),
                            playlist_mode: mode as i32,
                            playlist_most: provider.map_or(PlaylistSync::Off, |d| d.playlists) as i32,
                            playlist_status: playlist_status(mode, &s).into(),
                            playlist_failed: mode != PlaylistSync::Off
                                && s.playlists_error.is_some()
                                && !playlist_syncing,
                            playlist_syncing,
                            id: s.id as i32,
                            name: s.name.into(),
                            kind,
                            failed: s.error.is_some() && !syncing,
                            status: match s.error.filter(|_| !syncing) {
                                Some(error) => format!("{tracks}. {error}").into(),
                                None if s.track_count == 0 && s.synced_at.is_some() && !syncing => {
                                    "No music found. Check that this source has a music library you can open."
                                        .into()
                                }
                                None => SharedString::from(tracks),
                            },
                            syncing,
                        }
                    })
                    .collect();
                c.with_app(|app| app.set_sources(ModelRc::new(VecModel::from(items))));
            },
        );
    }

    fn clear_form(&self) {
        self.form.borrow_mut().clear();
        self.with_app(|app| {
            app.set_source_error("".into());
            app.set_source_name("".into());
        });
    }

    fn add_source(&self, kind: String, name: String) {
        let settings = self.form.borrow().clone();
        self.with_app(|app| {
            app.set_adding(true);
            app.set_source_error("".into());
        });
        self.spawn(
            move |library| library.add_source(&kind, &name, &settings),
            |c, result| {
                c.with_app(|app| app.set_adding(false));
                match result {
                    Ok(id) => {
                        c.clear_form();
                        // New rows reset the form's text fields.
                        c.show_providers();
                        c.sync(id);
                    }
                    Err(e) => c.with_app(|app| app.set_source_error(sentence(&e).into())),
                }
            },
        );
    }

    fn sync(&self, id: i64) {
        if !self.syncing.borrow_mut().insert(id) {
            return;
        }
        self.refresh_sources();
        self.spawn(
            move |library| library.sync(id, &mut |_| post(|c| c.refresh_sources())),
            move |c, result| {
                c.syncing.borrow_mut().remove(&id);
                match result {
                    // Removed during the sync; `remove_source` has refreshed everything.
                    Err(Error::NotFound(_)) => return,
                    Err(e) => log::warn!("source {id} wasn't synced: {e}"),
                    Ok(_) => {}
                }
                c.artwork.retry_missing();
                c.library_changed();
                let current = c.listening.borrow().track.as_ref().map(|t| t.id);
                c.tracks_changed(current.into_iter().collect());
            },
        );
    }

    fn remove_source(&self, id: i64) {
        self.spawn(
            move |library| library.remove_source(id),
            move |c, result| {
                if let Err(e) = result {
                    return c.message(&e.to_string());
                }
                c.player.remove_source(id);
                let disk = c.artwork.disk().clone();
                c.spawn(
                    move |library| {
                        let left = library.db().sources().map(|s| s.iter().map(|s| s.id).collect::<Vec<_>>());
                        if let Ok(left) = left {
                            disk.clean(&left, u64::MAX);
                        }
                    },
                    |_, ()| {},
                );
                // Otherwise Home shows the removed tracks until its next refresh is done.
                c.sections.borrow_mut().clear();
                c.with_app(|app| app.set_sections(ModelRc::default()));
                c.library_changed();
            },
        );
    }

    // Window

    /// Pages are only in the full window.
    fn leave_mini(&self) {
        if self.ui.upgrade().is_some_and(|ui| ui.global::<App>().get_compact()) {
            self.set_mini(false);
        }
    }

    /// Starts the animation; the window has the larger size throughout.
    pub fn set_mini(&self, mini: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (app, window) = (ui.global::<App>(), ui.window());
        self.wants_mini.set(mini);
        if self.resizing.get() {
            // Done when it has the new size.
            return;
        }
        if mini && !app.get_mini() {
            self.was_maximized.set(window.is_maximized());
            if !window.is_maximized() {
                self.full_size.set(Some(window.size().to_logical(window.scale_factor())));
            }
            app.set_compact(true);
        } else if !mini && app.get_mini() {
            let size = self.full_size.get().unwrap_or(LogicalSize::new(1440.0, 900.0));
            self.resizing.set(true);
            self.resize(window, size, self.was_maximized.get());
            self.when_resized(false, size, RESIZE_TRIES);
        } else {
            // It is still on its way: turn round.
            app.set_compact(mini);
        }
    }

    fn open_window(self: &Rc<Self>) -> anyhow::Result<()> {
        let Some(ui) = self.ui.upgrade() else { return Ok(()) };
        self.refresh_tray();
        let mut start = ui.global::<App>().get_start_action();
        if start == StartAction::Tray {
            if self.can_hide() {
                self.hidden.set(true);
                return Ok(());
            }
            start = StartAction::Minimized;
        }
        self.start_minimized.set(start == StartAction::Minimized);
        self.on_screen.set(true);
        ui.show()?;
        self.update_tray();
        Ok(())
    }

    fn focus_changed(&self, focused: bool) {
        self.unfocused.set((!focused).then(Instant::now));
        if focused && !self.hidden.get() {
            self.on_screen.set(true);
            self.update_tray();
        }
    }

    fn close(self: &Rc<Self>) {
        let action = self.ui.upgrade().map(|ui| ui.global::<App>().get_close_action());
        match action {
            Some(CloseAction::Tray) => self.hide_window(),
            Some(CloseAction::Minimize) => self.minimize(),
            Some(CloseAction::Quit) | None => drop(slint::quit_event_loop()),
        }
    }

    /// The tray could have appeared or gone since the start.
    fn can_hide(self: &Rc<Self>) -> bool {
        if !tray::available() {
            self.tray.take();
            return false;
        }
        self.refresh_tray();
        self.tray.borrow().is_some()
    }

    fn hide_window(self: &Rc<Self>) {
        if !self.can_hide() {
            self.message("There is no system tray right now, so the window was minimized.");
            return self.minimize();
        }
        self.hidden.set(true);
        self.on_screen.set(false);
        self.update_tray();
        if self.anchor == Anchor::Kwin {
            place::show_with_kwin(false, |worked| {
                post(move |c| {
                    if !worked && c.hidden.get() {
                        c.hide_with_slint();
                    }
                });
            });
        } else {
            self.hide_with_slint();
        }
    }

    fn hide_with_slint(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        // On Wayland a new window takes its place later; without this it would get the first size.
        let window = ui.window();
        if !window.is_maximized() {
            window.set_size(window.size());
        }
        if let Err(e) = ui.hide() {
            log::warn!("the window wasn't hidden: {e}");
        }
    }

    /// Brings the window to the front, wherever it was.
    pub fn show_window(self: &Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let minimized = !self.on_screen.get() && !self.hidden.get();
        self.start_minimized.set(false);
        self.hidden.set(false);
        self.on_screen.set(true);
        self.update_tray();
        // Other Wayland desktops don't let an app undo that, but a new window isn't minimized.
        if minimized && self.anchor == Anchor::Unsupported {
            self.hide_with_slint();
        }
        self.raise_new.set(ui.window().with_winit_window(|_| ()).is_none());
        if let Err(e) = ui.show() {
            log::warn!("the window wasn't shown: {e}");
        }
        self.raise();
    }

    fn raise(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        if self.hidden.get() {
            return;
        }
        if self.anchor == Anchor::Kwin {
            place::show_with_kwin(true, |_| {});
        } else {
            ui.window().with_winit_window(|w| {
                if self.anchor == Anchor::Position {
                    w.set_minimized(false);
                }
                w.focus_window();
            });
        }
    }

    /// Not through Slint, which would remember it: on Wayland nobody tells an app that its window
    /// is back, so it would count as minimized forever and couldn't be minimized again.
    pub fn minimize(&self) {
        if let Some(ui) = self.ui.upgrade() {
            ui.window().with_winit_window(|w| w.set_minimized(true));
            self.on_screen.set(false);
            self.update_tray();
        }
    }

    fn collapsed(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let app = ui.global::<App>();
        if app.get_compact() && !app.get_mini() {
            app.set_mini(true);
            self.resizing.set(true);
            self.resize(ui.window(), MINI, false);
            self.when_resized(true, MINI, RESIZE_TRIES);
        }
    }

    fn resize(&self, window: &slint::Window, size: LogicalSize, maximized: bool) {
        if self.anchor != Anchor::Unsupported {
            self.pointer.resizing(window);
        }
        if self.anchor == Anchor::Kwin {
            return place::with_kwin(size, maximized);
        }
        self.corner.set(place::top_right(window));
        window.set_maximized(false);
        self.resize_self(window, size);
        if maximized {
            window.set_maximized(true);
        }
    }

    fn resize_self(&self, window: &slint::Window, size: LogicalSize) {
        if self.anchor == Anchor::Position {
            place::move_to(window, self.corner.get(), size);
        }
        window.set_size(size);
    }

    /// The system takes a moment to resize the window.
    fn when_resized(&self, mini: bool, size: LogicalSize, tries: u32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let window = ui.window();
        let small = window.size().to_logical(window.scale_factor()).width <= MINI.width + 1.0;
        // Leaving the maximized state, the system may restore the earlier size after ours was set.
        let settled = !mini || self.anchor == Anchor::Kwin || tries < RESIZE_TRIES / 2;
        if (small == mini && settled) || tries == 0 {
            self.resizing.set(false);
            // Not earlier: the larger minimum would resize the window by itself.
            ui.global::<App>().set_mini(mini);
            ui.global::<App>().set_compact(mini);
            self.pointer.resized(window);
            if self.wants_mini.get() != mini {
                self.set_mini(!mini);
            }
            return;
        }
        // KWin gets some time before the app does it without the anchor.
        if small != mini
            && (self.anchor != Anchor::Kwin || tries < RESIZE_TRIES / 3)
            && tries.is_multiple_of(4)
        {
            self.resize_self(window, size);
        }
        slint::Timer::single_shot(Duration::from_millis(8), move || {
            post(move |c| c.when_resized(mini, size, tries - 1));
        });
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

/// What removing a playlist does, and where.
fn removal_note(name: &str, servers: &PlaylistServers) -> String {
    let mut note = format!("\u{201c}{name}\u{201d} will be deleted for good");
    if !servers.told.is_empty() {
        let told = servers.told.join(" and ");
        note += &format!(", also from {told}, for everyone who uses it there");
    }
    note += ". Its tracks stay in the library.";
    if !servers.others.is_empty() {
        let others = servers.others.join(" and ");
        note += &format!(
            " {others} keeps its version. You can bring that back in Settings, under Library sources."
        );
    }
    note
}

fn rename_note(servers: &PlaylistServers) -> String {
    let mut parts = Vec::new();
    if !servers.told.is_empty() {
        parts.push(format!("It is also renamed on {}.", servers.told.join(" and ")));
    }
    if !servers.others.is_empty() {
        parts.push(format!("{} keeps the old name.", servers.others.join(" and ")));
    }
    parts.join(" ")
}

fn playlist_status(mode: PlaylistSync, source: &Source) -> String {
    let count = match source.playlist_count {
        1 => "1 playlist".to_owned(),
        count => format!("{count} playlists"),
    };
    match (mode, &source.playlists_error, source.playlists_synced_at) {
        (PlaylistSync::Off, ..) => format!("{count}, not synced"),
        (_, Some(error), _) => format!("{count}. {error}"),
        (_, None, Some(at)) => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
            format!("{count}, synced {}", ago(now - at))
        }
        (_, None, None) => count,
    }
}

fn ago(seconds: i64) -> String {
    let (count, unit) = match seconds {
        ..60 => return "just now".into(),
        60..3600 => (seconds / 60, "minute"),
        3600..86_400 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

fn sentence(error: &Error) -> String {
    let text = error.to_string();
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_texts() {
        let servers = |told: &[&str], others: &[&str]| PlaylistServers {
            told: told.iter().map(ToString::to_string).collect(),
            others: others.iter().map(ToString::to_string).collect(),
        };
        assert_eq!(
            removal_note("Mix", &servers(&[], &[])),
            "\u{201c}Mix\u{201d} will be deleted for good. Its tracks stay in the library."
        );
        let both = servers(&["Home"], &["Jelly"]);
        assert!(removal_note("Mix", &both).contains("also from Home, for everyone"));
        assert_eq!(rename_note(&both), "It is also renamed on Home. Jelly keeps the old name.");
        assert_eq!(
            [-5, 59, 60, 7300, 90_000].map(ago),
            ["just now", "just now", "1 minute ago", "2 hours ago", "1 day ago"]
        );
    }

    #[test]
    fn hidden_sections_are_remembered() {
        assert_eq!(hidden_sections(""), [false; 5]);
        assert_eq!(hidden_sections("similar gone"), [false, false, false, true, false]);
        for hidden in [[false; 5], [true; 5], [true, false, true, false, true]] {
            assert_eq!(hidden_sections(&hidden_names(hidden)), hidden);
        }
    }
}
