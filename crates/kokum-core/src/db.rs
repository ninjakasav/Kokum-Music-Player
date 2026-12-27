//! The SQLite index over every source.

mod artists;
mod autoplay;
mod credits;
mod find;
mod history;
mod merge;
mod pictures;
mod playlists;
mod preferences;
mod scan;
mod schema;
mod sources;
mod stations;
mod tracks;

use std::path::Path;

use rusqlite::Connection;

use crate::artists::RULES;
use crate::{Error, Result};

use artists::ARTISTS_STATE;
use schema::STEPS;

pub use artists::{MERGE_ARTISTS, SPLIT_ARTISTS};
pub use playlists::PlaylistChange;
pub use sources::Source;

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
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
