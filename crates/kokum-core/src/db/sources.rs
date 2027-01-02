//! The configured sources, and how their last sync went.

use rusqlite::params;

use super::Db;
use crate::provider::Settings;
use crate::{Error, PlaylistSync, Result};

/// A configured source, without its secrets.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub settings: Settings,
    pub synced_at: Option<i64>,
    pub error: Option<String>,
    pub track_count: u32,
    /// What the user chose; the provider may do less.
    pub playlist_sync: PlaylistSync,
    pub playlists_synced_at: Option<i64>,
    pub playlists_error: Option<String>,
    /// Its versions of playlists.
    pub playlist_count: u32,
}

impl Db {
    pub fn add_source(&self, kind: &str, name: &str, settings: &Settings) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO sources (kind, name, settings) VALUES (?, ?, ?)",
            params![kind, name, serde_json::to_string(settings)?],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn edit_source(&self, id: i64, name: &str, settings: &Settings) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE sources SET name = ?, settings = ? WHERE id = ?",
            params![name, serde_json::to_string(settings)?, id],
        )?;
        if changed == 0 { Err(Error::NotFound("source")) } else { Ok(()) }
    }

    /// The source's ids of a few of its tracks, picked at random.
    pub fn some_tracks(&self, id: i64, count: usize) -> Result<Vec<String>> {
        let mut statement = self
            .conn
            .prepare("SELECT remote_id FROM tracks WHERE source_id = ? ORDER BY random() LIMIT ?")?;
        Ok(statement.query_map(params![id, count as i64], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// The playlists that the source has, by its ids, and whether they can't be changed there.
    pub fn source_playlists(&self, id: i64) -> Result<Vec<(String, bool)>> {
        let mut statement =
            self.conn.prepare("SELECT remote_id, read_only FROM playlist_versions WHERE source_id = ?")?;
        Ok(statement.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
    }

    pub fn remove_source(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        Self::remove_from_playlists(&tx, id)?;
        Self::unmark_albums(&tx, id)?;
        tx.execute("DELETE FROM sources WHERE id = ?", [id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn sources(&self) -> Result<Vec<Source>> {
        let mut statement = self.conn.prepare(
            "SELECT *, (SELECT count(*) FROM tracks WHERE source_id = sources.id) AS track_count,
                    (SELECT count(playlist_id) FROM playlist_versions WHERE source_id = sources.id)
                        AS playlist_count
             FROM sources ORDER BY id",
        )?;
        let rows = statement.query_map([], |r| {
            let source = Source {
                id: r.get("id")?,
                kind: r.get("kind")?,
                name: r.get("name")?,
                settings: Settings::new(),
                synced_at: r.get("synced_at")?,
                error: r.get("error")?,
                track_count: r.get("track_count")?,
                playlist_sync: PlaylistSync::named(&r.get::<_, String>("playlist_sync")?),
                playlists_synced_at: r.get("playlists_synced_at")?,
                playlists_error: r.get("playlists_error")?,
                playlist_count: r.get("playlist_count")?,
            };
            Ok((r.get::<_, String>("settings")?, source))
        })?;
        rows.map(|row| {
            let (settings, mut source) = row?;
            source.settings = serde_json::from_str(&settings)?;
            Ok(source)
        })
        .collect()
    }
}
