//! The library and what plays. They belong to the whole process: Android may take the screen away and
//! make a new one at any time, and the music goes on.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use kokum_app::phone::{self, Notice, Playback};
use kokum_core::db::Db;
use kokum_core::secrets::SecretStore;
use kokum_core::{Library, ProviderRegistry, Settings};
use kokum_player::Options;

use crate::{background, certificates, network};

pub struct Session {
    pub playback: Playback,
    /// The folder with the artwork.
    pub covers: PathBuf,
}

static SESSION: OnceLock<Session> = OnceLock::new();

/// The same one for every screen. `folder` is only for this app.
pub fn open(folder: &Path) -> anyhow::Result<&'static Session> {
    if let Some(session) = SESSION.get() {
        return Ok(session);
    }
    let secrets = Arc::new(PrivateFile(folder.join("secrets.json")));
    let db = Db::open(&folder.join("library.db"))?;
    let library =
        Library::new(db, ProviderRegistry::with_builtin(), secrets).with_copies(folder.join("offline"));
    let options = Options { certificates: certificates::bundle(folder), ..Options::default() };
    let playback = Playback::new(Arc::new(library), &options, tell)?;
    let session = SESSION.get_or_init(|| Session { playback, covers: folder.join("covers") });
    // Now, so that no news is lost in between.
    network::tell(&session.playback);
    Ok(session)
}

/// `None` before the first screen.
pub fn current() -> Option<&'static Session> {
    SESSION.get()
}

fn tell(notice: Notice) {
    background::follow(&notice);
    phone::show(notice);
}

/// For now: a file that no other app can read. Later the passwords are encrypted with a key from Android's
/// keystore.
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
