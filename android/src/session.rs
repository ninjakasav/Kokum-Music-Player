//! The library and the player. They belong to the whole process: Android may take the screen away and
//! make a new one at any time, and the music goes on.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use kokum_core::db::Db;
use kokum_core::secrets::SecretStore;
use kokum_core::{Library, LibraryTrack, ProviderRegistry, Settings, locked};
use kokum_player::{Event, Options, Player};

use crate::art::{self, Disk};
use crate::background;
use crate::certificates;

pub struct Session {
    pub library: Arc<Library>,
    pub player: Player,
    pub covers: Disk,
}

/// What a new screen has to know.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub track: Option<LibraryTrack>,
    pub playing: bool,
    pub ms: u64,
    pub duration_ms: u64,
    pub status: String,
    /// The file with the track's cover, once it is there.
    pub cover: Option<PathBuf>,
}

type Listener = Box<dyn Fn(State) + Send>;

static SESSION: OnceLock<Session> = OnceLock::new();
static STATE: Mutex<Option<State>> = Mutex::new(None);
/// The screen that is there now.
static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

/// The same one for every screen. `folder` is only for this app.
pub fn open(folder: &Path) -> anyhow::Result<&'static Session> {
    if let Some(session) = SESSION.get() {
        return Ok(session);
    }
    let secrets = Arc::new(PrivateFile(folder.join("secrets.json")));
    let library =
        Library::new(Db::open(&folder.join("library.db"))?, ProviderRegistry::with_builtin(), secrets);
    let library = Arc::new(library);
    let resolver = library.clone();
    let player = Player::new(
        &Options { certificates: certificates::bundle(folder), ..Options::default() },
        move |track| resolver.stream(track).map_err(|e| e.to_string()),
        |event| change(|state| apply(state, event)),
    )?;
    let session = Session { library, player, covers: Disk::new(Some(folder.join("covers"))) };
    Ok(SESSION.get_or_init(|| session))
}

/// `None` before the first screen.
pub fn current() -> Option<&'static Session> {
    SESSION.get()
}

/// Tells `listener` about the state now, and whenever it changes. It takes the place of the last one.
pub fn listen(listener: impl Fn(State) + Send + 'static) {
    *locked(&LISTENER) = Some(Box::new(listener));
    change(|_| {});
}

pub fn change(how: impl FnOnce(&mut State)) {
    let state = {
        let mut state = locked(&STATE);
        let state = state.get_or_insert_default();
        how(state);
        state.clone()
    };
    background::tell(&state);
    if let Some(listener) = &*locked(&LISTENER) {
        listener(state);
    }
}

fn apply(state: &mut State, event: Event) {
    match event {
        Event::Started(track) => {
            log::info!("plays {}", track.title);
            fetch_cover(track.clone());
            *state = State {
                duration_ms: track.duration_ms,
                track: Some(track),
                playing: true,
                ..State::default()
            };
        }
        Event::Position { ms, duration_ms } => {
            state.ms = ms;
            state.duration_ms = duration_ms;
        }
        Event::Paused(paused) => state.playing = !paused,
        Event::Stopped => {
            log::info!("the queue has ended");
            state.playing = false;
            state.ms = 0;
        }
        Event::Failed { track, reason } => {
            log::warn!("{} can't be played: {reason}", track.title);
            state.status = format!("{}: {reason}", track.title);
        }
        Event::Devices(devices) => log::info!("outputs: {devices:?}"),
        _ => {}
    }
}

/// For the lock screen, whether or not there is a screen of Kokum's own.
fn fetch_cover(track: LibraryTrack) {
    std::thread::spawn(move || {
        let Some(session) = current() else { return };
        art::prepare(&session.library, &session.covers, &track);
        let cover = session.covers.cover(&track);
        change(|state| {
            if state.track.as_ref().is_some_and(|t| t.id == track.id) {
                state.cover = cover;
            }
        });
    });
}

/// For the experiment only: a file that no other app can read. A real app would encrypt the passwords
/// with a key from Android's keystore.
struct PrivateFile(PathBuf);

impl PrivateFile {
    fn read(&self) -> Settings {
        fs::read(&self.0).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    }

    fn write(&self, secrets: &Settings) -> kokum_core::Result<()> {
        let mut file =
            OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&self.0)?;
        Ok(file.write_all(&serde_json::to_vec(secrets)?)?)
    }
}

impl SecretStore for PrivateFile {
    fn get(&self, key: &str) -> kokum_core::Result<Option<String>> {
        Ok(self.read().get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> kokum_core::Result<()> {
        let mut secrets = self.read();
        secrets.insert(key.into(), value.into());
        self.write(&secrets)
    }

    fn delete(&self, key: &str) -> kokum_core::Result<()> {
        let mut secrets = self.read();
        secrets.remove(key);
        self.write(&secrets)
    }
}
