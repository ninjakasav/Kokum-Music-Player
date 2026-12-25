//! Connects the interface to the library and the player.
//!
//! The controller lives on the interface thread. Queries run in order on one worker thread; calls
//! that may wait for a server or a disk get a thread of their own. Both report back with [`post`].

mod artists;
mod browse;
mod dialogs;
mod events;
mod favorites;
mod home;
mod playback;
mod playlists;
mod resume;
mod settings;
mod sources;
mod stations;
mod texts;
mod visualizer;
mod window;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use kokum_core::{Group, Library, LibraryTrack, Result, Settings, Station, TrackQuery};
use kokum_player::{BANDS, Options, Player, Snapshot};
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, VecModel};

use crate::art::{self, Artwork};
use crate::autoplay::Autoplay;
use crate::media::Media;
use crate::model::{ItemModel, Rows};
use crate::order::Order;
use crate::place::Anchor;
use crate::pointer::Pointer;
use crate::visual::Visual;
use crate::{App, MainWindow, Page, Tray, accent, session};

/// How often the servers' favorites are fetched.
const FAVORITES_EVERY: Duration = Duration::from_secs(60);
/// The preferences' names.
const VOLUME: &str = "volume";
const REPEAT: &str = "repeat";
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
/// From a new window's first picture until the system can minimize it or put it in front.
const NEW_WINDOW: Duration = Duration::from_millis(50);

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
}
