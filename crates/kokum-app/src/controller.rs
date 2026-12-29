//! Connects the interface to the library and the player.
//!
//! The controller lives on the interface thread. Queries run in order on one worker thread; calls
//! that may wait for a server or a disk get a thread of their own. Both report back with [`post`].

/// Lets the controller answer a callback of the interface. With a weak reference, because the window
/// outlives the controller.
macro_rules! connect {
    ($controller:expr, $global:ident.$callback:ident, |$c:ident $(, $arg:ident)*| $body:expr) => {{
        let weak = std::rc::Rc::downgrade($controller);
        $global.$callback(move |$($arg),*| {
            if let Some($c) = weak.upgrade() { $body; }
        });
    }};
}

mod accent;
mod artists;
mod browse;
mod dialogs;
mod equalizer;
mod events;
mod favorites;
mod find;
mod folders;
mod history;
mod home;
mod lyrics;
mod moves;
mod offline;
mod playback;
mod playlists;
mod resume;
mod selection;
mod settings;
mod sleep;
mod smart;
mod sound;
mod sources;
mod stations;
mod stats;
mod surround;
mod texts;
mod updates;
mod visualizer;
mod window;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use kokum_core::{Library, LibraryTrack, Result, Settings, Station, TrackQuery};
use kokum_player::{Options, Player, Snapshot};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle};

use self::accent::AccentChoice;
use self::artists::ArtistPage;
use self::browse::Browser;
use self::dialogs::Editor;
use self::equalizer::EqualizerState;
use self::find::Finding;
use self::folders::Folders;
use self::lyrics::LyricsView;
use self::moves::Moves;
use self::offline::OfflineState;
use self::selection::Selecting;
use self::sleep::SleepState;
use self::smart::SmartState;
use self::sound::SoundState;
use self::stats::StatsState;
use self::updates::Updates;
use self::visualizer::Visualizer;
use self::window::WindowState;
use crate::art::{self, Artwork};
use crate::autoplay::Autoplay;
use crate::latest::Latest;
use crate::listening::Listening;
use crate::media::Media;
use crate::model::{ItemModel, Rows};
use crate::place::Anchor;
use crate::{App, History, MainWindow, Page, session};

/// How often the servers' favorites are fetched.
const FAVORITES_EVERY: Duration = Duration::from_secs(60);
/// The preferences' names.
const VOLUME: &str = "volume";
const MUTED: &str = "muted";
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

struct HomeSection {
    title: &'static str,
    query: TrackQuery,
    model: Rc<ItemModel>,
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
    browser: Browser,
    /// The Home section that fills the page.
    expanded: RefCell<Rc<ItemModel>>,
    recent_albums: RefCell<Rc<ItemModel>>,
    artist: ArtistPage,
    stations: RefCell<Vec<Station>>,
    editor: Editor,
    queue: RefCell<Vec<LibraryTrack>>,
    autoplay: RefCell<Autoplay>,
    listening: RefCell<Listening>,
    /// The player's queue, once there was one.
    snapshot: RefCell<Option<Snapshot>>,
    /// What was last saved of it, and the place in it.
    saved_queue: RefCell<(String, String)>,
    /// Waits until the volume stays the same.
    volume_timer: slint::Timer,
    accent: AccentChoice,
    form: RefCell<Settings>,
    syncing: RefCell<HashSet<i64>>,
    folders: Folders,
    /// Sources whose playlists are being synced, once per request.
    playlist_syncs: RefCell<Vec<i64>>,
    messages: Latest,
    moves: Moves,
    lyrics: LyricsView,
    finding: Finding,
    selecting: Selecting,
    offline: OfflineState,
    smart: SmartState,
    stats: StatsState,
    sound: SoundState,
    equalizer: EqualizerState,
    sleep: SleepState,
    window: WindowState,
    favorites_timer: slint::Timer,
    visualizer: Visualizer,
    updates: Updates,
}

/// `covers` is the folder that keeps artwork.
#[expect(clippy::too_many_lines, reason = "one field after the other")]
pub fn start(
    ui: &MainWindow,
    library: Arc<Library>,
    covers: Option<PathBuf>,
    silent: bool,
) -> anyhow::Result<()> {
    let resolver = library.clone();
    let player = Player::new(
        &Options { silent },
        move |track| resolver.stream(track).map_err(|e| e.to_string()),
        |event| post(move |c| c.player_event(event)),
    )?;
    let artwork = Rc::new(Artwork::new(&library, art::Disk::new(covers), |key, outcome| {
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
        browser: Browser::new(&artwork),
        artist: ArtistPage::new(&artwork),
        editor: Editor::default(),
        accent: AccentChoice::default(),
        window: WindowState::new(anchor),
        visualizer: Visualizer::default(),
        updates: Updates::default(),
        moves: Moves::default(),
        lyrics: LyricsView::default(),
        finding: Finding::default(),
        selecting: Selecting::default(),
        offline: OfflineState::default(),
        smart: SmartState::default(),
        stats: StatsState::default(),
        sound: SoundState::default(),
        equalizer: EqualizerState::default(),
        sleep: SleepState::default(),
        expanded: RefCell::new(ItemModel::new(Rows::Tracks(Vec::new()), &artwork)),
        recent_albums: RefCell::new(ItemModel::new(Rows::Groups(Vec::new()), &artwork)),
        stations: RefCell::default(),
        artwork,
        // The demo shouldn't take over the media keys.
        media: RefCell::new(if silent { None } else { Media::new() }),
        jobs,
        library,
        sections: RefCell::default(),
        hidden_sections: Cell::default(),
        queue: RefCell::default(),
        autoplay: RefCell::default(),
        listening: RefCell::default(),
        snapshot: RefCell::default(),
        saved_queue: RefCell::default(),
        volume_timer: slint::Timer::default(),
        form: RefCell::default(),
        syncing: RefCell::default(),
        folders: Folders::default(),
        playlist_syncs: RefCell::default(),
        messages: Latest::default(),
        favorites_timer: slint::Timer::default(),
    });
    ui.global::<App>().set_anchored(anchor != Anchor::Unsupported);
    CONTROLLER.set(Some(controller.clone()));
    controller.connect(ui);
    controller.show_providers();
    controller.start_visualizer(ui);
    controller.allow_dragging();
    controller.with_app(|app| app.set_version(env!("CARGO_PKG_VERSION").into()));
    controller.restore_layout();
    controller.restore_settings();
    controller.restore_updates();
    controller.restore_sound();
    controller.restore_equalizer();
    controller.restore_playback();
    controller.refresh_stations();
    controller.navigate(Page::Home);
    controller.library_changed();
    controller.start_offline(silent);
    // First, so that nothing is missed in between.
    controller.watch_folders();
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
        controller.window.remove_tray();
        // Ending them properly takes up to a second, in which a new Kokum would find this one.
        #[cfg_attr(windows, expect(clippy::forget_non_drop, reason = "there is nothing in it yet"))]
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

    pub fn with_app(&self, f: impl FnOnce(App)) {
        if let Some(ui) = self.ui.upgrade() {
            f(ui.global::<App>());
        }
    }

    #[expect(clippy::too_many_lines, reason = "a list of callbacks")]
    fn connect(self: &Rc<Self>, ui: &MainWindow) {
        let app = ui.global::<App>();
        macro_rules! on {
            ($callback:ident, $($handler:tt)*) => { connect!(self, app.$callback, $($handler)*) };
        }
        on!(on_navigate, |c, page| {
            c.uncover_page();
            c.navigate(page);
        });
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
        on!(on_play, |c, list, row| c.play(list, row as usize));
        on!(on_play_in_section, |c, section, row| c.play_in_section(section as usize, row as usize));
        on!(on_move_track, |c, list, track, from, gap| {
            c.move_track(list, track.into(), from as usize, gap as usize);
        });
        on!(on_track_action, |c, action, track| c.track_action(action, vec![track.into()]));
        on!(on_add_to_playlist, |c, track, playlist| {
            c.add_to_playlist(vec![track.into()], playlist.into());
        });
        on!(on_new_playlist, |c| c.new_playlist(Vec::new()));
        on!(on_new_playlist_with, |c, track| c.new_playlist(vec![track.into()]));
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
        on!(on_toggle_mute, |c| c.toggle_mute());
        on!(on_toggle_shuffle, |c| c.toggle_shuffle());
        on!(on_cycle_repeat, |c| c.cycle_repeat());
        on!(on_toggle_favorite, |c| c.toggle_favorite());
        on!(on_cycle_visualizer, |c| c.cycle_visualizer());
        on!(on_set_visualizer, |c, mode| c.set_visualizer(mode));
        on!(on_open_settings, |c, tab| c.open_settings(tab));
        on!(on_save_window_options, |c| c.save_window_options());
        on!(on_set_accent, |c, code| c.set_accent(&code));
        on!(on_set_auto_accent, |c| c.set_auto_accent());
        on!(on_set_auto_update, |c, auto| c.set_auto_update(auto));
        on!(on_check_for_updates, |c| c.check_for_updates(true));
        on!(on_set_mini, |c, mini| c.set_mini(mini));
        on!(on_collapsed, |c| c.collapsed());
        on!(on_minimize, |c| c.minimize());
        on!(on_close, |c| c.close());
        let history = ui.global::<History>();
        connect!(self, history.on_delete, |c| c.ask_to_delete_history());
        self.connect_sources(ui);
        self.connect_lyrics(ui);
        self.connect_selection(ui);
        self.connect_find(ui);
        self.connect_smart(ui);
        self.connect_stats(ui);
        self.connect_sound(ui);
        self.connect_equalizer(ui);
        self.connect_sleep(ui);
        self.connect_offline(ui);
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
            Some(c) => c.window_event(window, event),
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
        let ticket = self.messages.next();
        slint::Timer::single_shot(Duration::from_secs(6), move || {
            post(move |c| {
                if c.messages.is(ticket) {
                    c.with_app(|app| app.set_message("".into()));
                }
            });
        });
    }
}
