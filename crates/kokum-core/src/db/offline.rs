//! What the user keeps offline, and which copies there are.

use std::collections::HashSet;

use rusqlite::{Transaction, params};

use super::Db;
use crate::Result;
use crate::offline::{Kept, Key, Want, Wanted};

/// The most that copies may take together, in bytes, or "none".
pub const OFFLINE_LIMIT: &str = "offline-limit";
pub const OFFLINE_QUALITY: &str = "offline-quality";
/// How good music is that comes over a network whose data is dear.
pub const METERED_QUALITY: &str = "metered-quality";
/// The user has stopped copying.
pub(crate) const OFFLINE_STOPPED: &str = "offline-stopped";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfflineNumbers {
    pub copies: u32,
    pub bytes: u64,
    /// The tracks, albums and playlists that are to be there.
    pub marks: u32,
}

/// Until the user chooses another limit.
pub const DEFAULT_LIMIT: u64 = 20_000_000_000;

impl Db {
    /// Marks these, or takes the marks away.
    pub fn keep_offline(&mut self, wants: &[Want], keep: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        for want in wants {
            match (want, keep) {
                (Want::Track(id), true) => tx.execute(
                    "INSERT OR IGNORE INTO offline_wants (source_id, remote_id)
                     SELECT source_id, remote_id FROM tracks WHERE id = ?",
                    [id],
                ),
                (Want::Track(id), false) => tx.execute(
                    "DELETE FROM offline_wants
                     WHERE (source_id, remote_id) = (SELECT source_id, remote_id FROM tracks WHERE id = ?)",
                    [id],
                ),
                (Want::Album { name, artist }, true) => tx.execute(
                    "INSERT OR IGNORE INTO offline_wants (album, album_artist) VALUES (?, ?)",
                    [name, artist],
                ),
                (Want::Album { name, artist }, false) => tx.execute(
                    "DELETE FROM offline_wants WHERE album = ? AND album_artist = ?",
                    [name, artist],
                ),
                // It may have been removed meanwhile.
                (Want::Playlist(id), true) => tx.execute(
                    "INSERT OR IGNORE INTO offline_wants (playlist_id) SELECT id FROM playlists WHERE id = ?",
                    [id],
                ),
                (Want::Playlist(id), false) => {
                    tx.execute("DELETE FROM offline_wants WHERE playlist_id = ?", [id])
                }
            }?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Takes the marks from albums that only this source has. Those of tracks go with the source itself.
    pub(super) fn unmark_albums(tx: &Transaction, source: i64) -> Result<()> {
        // Without another source, also from albums that are missing at the moment.
        tx.execute(
            "DELETE FROM offline_wants AS w WHERE w.album IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM tracks t WHERE t.source_id <> ?1
                     AND t.album = w.album AND t.album_artist = w.album_artist)
                 AND (EXISTS (SELECT 1 FROM tracks t WHERE t.source_id = ?1
                         AND t.album = w.album AND t.album_artist = w.album_artist)
                     OR NOT EXISTS (SELECT 1 FROM sources WHERE id <> ?1))",
            [source],
        )?;
        Ok(())
    }

    pub fn offline_numbers(&self) -> Result<OfflineNumbers> {
        Ok(self.conn.query_row(
            "SELECT count(*), ifnull(sum(size), 0), (SELECT count(*) FROM offline_wants) FROM offline_files",
            [],
            |r| Ok(OfflineNumbers { copies: r.get(0)?, bytes: r.get::<_, i64>(1)? as u64, marks: r.get(2)? }),
        )?)
    }

    /// The tracks that are marked themselves, by their ids in the library.
    pub fn tracks_kept_offline(&self) -> Result<Vec<i64>> {
        let mut statement = self
            .conn
            .prepare("SELECT t.id FROM offline_wants w JOIN tracks t USING (source_id, remote_id)")?;
        Ok(statement.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// Takes every mark away.
    pub fn keep_nothing_offline(&self) -> Result<()> {
        self.conn.execute("DELETE FROM offline_wants", [])?;
        Ok(())
    }

    /// The tracks of these sources that should be there, those that were marked first at the beginning.
    /// One can be among them twice.
    pub fn wanted_offline(&self, sources: &[i64]) -> Result<Vec<Wanted>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT t.source_id, t.remote_id, t.version, w.id AS mark, t.disc_no, t.track_no
                 FROM offline_wants w JOIN tracks t USING (source_id, remote_id)
             UNION ALL
             SELECT t.source_id, t.remote_id, t.version, w.id, t.disc_no, t.track_no
                 FROM offline_wants w JOIN tracks t USING (album, album_artist)
             UNION ALL
             SELECT t.source_id, t.remote_id, t.version, w.id, e.position, 0
                 FROM offline_wants w JOIN playlist_entries e USING (playlist_id)
                 JOIN tracks t ON t.source_id = e.source_id AND t.remote_id = e.remote_id
             ORDER BY mark, 5, 6, 2",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(Wanted { key: Key { source: r.get(0)?, remote_id: r.get(1)? }, version: r.get(2)? })
        })?;
        let mut wanted = rows.collect::<Result<Vec<_>, _>>()?;
        wanted.retain(|w| sources.contains(&w.key.source));
        Ok(wanted)
    }

    pub fn copies(&self) -> Result<Vec<Kept>> {
        let mut statement =
            self.conn.prepare_cached("SELECT source_id, remote_id, size, version FROM offline_files")?;
        let rows = statement.query_map([], |r| {
            Ok(Kept {
                key: Key { source: r.get(0)?, remote_id: r.get(1)? },
                size: r.get::<_, i64>(2)? as u64,
                version: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The tracks that have one, by their ids in the library.
    pub(crate) fn copied_tracks(&self) -> Result<HashSet<i64>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT t.id FROM offline_files f JOIN tracks t USING (source_id, remote_id)")?;
        Ok(statement.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// Notes a copy that is there now, perhaps in place of an older one. Fails if its source is gone.
    pub fn add_copy(&self, copy: &Kept) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO offline_files (source_id, remote_id, size, version) VALUES (?, ?, ?, ?)",
            params![copy.key.source, copy.key.remote_id, copy.size as i64, copy.version],
        )?;
        Ok(())
    }

    pub fn remove_copy(&self, key: &Key) -> Result<()> {
        self.conn.execute(
            "DELETE FROM offline_files WHERE source_id = ? AND remote_id = ?",
            params![key.source, key.remote_id],
        )?;
        Ok(())
    }

    /// Copies whose version wasn't known are taken to be as their source has them now.
    pub fn name_copies(&self) -> Result<()> {
        self.conn.execute(
            "UPDATE offline_files SET version = t.version FROM tracks t
             WHERE offline_files.version IS NULL AND t.version IS NOT NULL
                 AND t.source_id = offline_files.source_id AND t.remote_id = offline_files.remote_id",
            [],
        )?;
        Ok(())
    }

    /// The track with this id at its source; `None` once the library doesn't have it any more.
    pub(crate) fn track_id(&self, key: &Key) -> Result<Option<i64>> {
        let mut statement =
            self.conn.prepare_cached("SELECT id FROM tracks WHERE source_id = ? AND remote_id = ?")?;
        let mut rows = statement.query(params![key.source, key.remote_id])?;
        Ok(rows.next()?.map(|r| r.get(0)).transpose()?)
    }
}
