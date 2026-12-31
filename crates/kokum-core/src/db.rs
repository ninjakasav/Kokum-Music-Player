//! The SQLite index over every source.

mod artists;
mod credits;
mod find;
mod history;
mod lyrics;
mod merge;
mod offline;
mod pictures;
mod playlists;
mod preferences;
mod scan;
mod schema;
mod smart;
mod songs;
mod sources;
mod stations;
mod stats;
mod tracks;

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::artists::RULES;
use crate::{Error, Result};

use artists::ARTISTS_STATE;
use schema::STEPS;

pub use artists::{MERGE_ARTISTS, SPLIT_ARTISTS};
pub use history::Play;
pub(crate) use offline::OFFLINE_STOPPED;
pub use offline::{DEFAULT_LIMIT, METERED_QUALITY, OFFLINE_LIMIT, OFFLINE_QUALITY, OfflineNumbers};
pub use playlists::PlaylistChange;
pub use sources::Source;

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        keep_copy(&conn, path);
        Self::init(conn)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        let version = version(&conn)?;
        match usize::try_from(version).ok().and_then(|v| STEPS.get(v..)) {
            Some([]) => {}
            Some(missing) => conn.execute_batch(&format!("BEGIN; {} COMMIT;", missing.join(" ")))?,
            None => return Err(Error::Settings("The library was made by a newer version of Kokum".into())),
        }
        let mut db = Self { conn };
        // Made by other rules, or not at all.
        let state = db.preference(ARTISTS_STATE)?.unwrap_or_default();
        if !state.starts_with(&format!("{RULES}-")) {
            db.update_artists()?;
        }
        Ok(db)
    }
}

fn version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Keeps a library as it was before a new version of Kokum changes its tables, such as "library.db.v8".
/// The change itself is made as a whole or not at all, so a disk without room for a copy doesn't stop it.
fn keep_copy(conn: &Connection, path: &Path) {
    let copy = || -> Result<()> {
        let version = version(conn)?;
        if version == 0 || version >= STEPS.len() as i64 {
            return Ok(());
        }
        let name = |end: &str| {
            let mut name = path.as_os_str().to_owned();
            name.push(format!(".v{version}{end}"));
            PathBuf::from(name)
        };
        // Only a whole one gets the name.
        let part = name(".part");
        if part.exists() {
            std::fs::remove_file(&part)?;
        }
        conn.execute("VACUUM INTO ?", [part.to_string_lossy()])?;
        std::fs::rename(&part, name(""))?;
        Ok(())
    };
    if let Err(e) = copy() {
        log::warn!("the library couldn't be copied before its upgrade: {e}");
    }
}
