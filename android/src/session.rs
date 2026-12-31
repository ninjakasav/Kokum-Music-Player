//! The library and what plays. They belong to the whole process: Android may take the screen away and
//! make a new one at any time, and the music goes on.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use kokum_app::phone::{self, Copier, Notice, Playback};
use kokum_core::db::Db;
use kokum_core::{Library, ProviderRegistry, locked};
use kokum_player::Options;

use crate::secrets::Secrets;
use crate::{background, certificates, copies, network};

pub struct Session {
    pub playback: Playback,
    pub copier: Copier,
    /// The folder with the artwork.
    pub covers: PathBuf,
}

static SESSION: OnceLock<Session> = OnceLock::new();
/// Held while it is made: a screen and CopyService may come at the same time.
static OPENING: Mutex<()> = Mutex::new(());

/// The same one for everybody. `folder` is only for this app.
pub fn open(folder: &Path) -> anyhow::Result<&'static Session> {
    let _alone = locked(&OPENING);
    if let Some(session) = SESSION.get() {
        return Ok(session);
    }
    let secrets = Arc::new(Secrets::new(folder));
    let db = Db::open(&folder.join("library.db"))?;
    let library =
        Library::new(db, ProviderRegistry::with_builtin(), secrets).with_copies(folder.join("offline"));
    let options = Options { certificates: certificates::bundle(folder), ..Options::default() };
    let library = Arc::new(library);
    let covers = folder.join("covers");
    let playback = Playback::new(library.clone(), &options, tell)?;
    let copier = Copier::new(library, Some(covers.clone()), |news| {
        copies::follow(&news);
        phone::show_copying(news);
    });
    let session = SESSION.get_or_init(|| Session { playback, copier, covers });
    // Now, so that no news is lost in between.
    network::tell(&session.playback);
    Ok(session)
}

/// `None` before anything has opened it.
pub fn current() -> Option<&'static Session> {
    SESSION.get()
}

fn tell(notice: Notice) {
    background::follow(&notice);
    phone::show(notice);
}
