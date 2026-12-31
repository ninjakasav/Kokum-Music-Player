//! The library and what plays. They belong to the whole process: Android may take the screen away and
//! make a new one at any time, and the music goes on.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use kokum_app::phone::{self, Notice, Playback};
use kokum_core::db::Db;
use kokum_core::{Library, ProviderRegistry};
use kokum_player::Options;

use crate::secrets::Secrets;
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
    let secrets = Arc::new(Secrets::new(folder));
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
