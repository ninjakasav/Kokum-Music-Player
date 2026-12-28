//! Master playlists, and the version of them that each source has.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use super::Db;
use super::merge::{Entry, interleave, merge, move_entry};
use crate::{Error, LibraryTrack, Move, Playlist, PlaylistSync, RemotePlaylist, Result, TrackQuery, radio};

/// What a server has to do to have the same as Kokum.
#[derive(Debug, Clone, PartialEq)]
pub enum PlaylistChange {
    Create { playlist: i64, name: String, tracks: Vec<String> },
    Rename { remote_id: String, name: String },
    SetTracks { remote_id: String, name: String, from: Vec<String>, to: Vec<String> },
    Delete { remote_id: String, name: String },
}

struct Version {
    playlist: Option<i64>,
    name: String,
    tracks: Vec<String>,
    removed: bool,
}

fn entries(conn: &Connection, id: i64) -> Result<Vec<Entry>> {
    let mut statement = conn.prepare_cached(
        "SELECT source_id, remote_id FROM playlist_entries WHERE playlist_id = ? ORDER BY position",
    )?;
    Ok(statement.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
}

fn set_entries(conn: &Connection, id: i64, entries: &[Entry]) -> Result<()> {
    conn.execute("DELETE FROM playlist_entries WHERE playlist_id = ?", [id])?;
    let mut insert = conn.prepare_cached("INSERT INTO playlist_entries VALUES (?, ?, ?, ?)")?;
    for (position, (source, remote_id)) in entries.iter().enumerate() {
        insert.execute(params![id, position as i64, source, remote_id])?;
    }
    Ok(())
}

/// Where the library has these tracks.
fn entries_of(conn: &Connection, tracks: &[i64]) -> Result<Vec<Entry>> {
    let mut find = conn.prepare_cached("SELECT source_id, remote_id FROM tracks WHERE id = ?")?;
    let found = tracks.iter().map(|id| find.query_row([id], |r| Ok((r.get(0)?, r.get(1)?))).optional());
    Ok(found.filter_map(Result::transpose).collect::<Result<_, _>>()?)
}

fn insert(conn: &Connection, name: &str, entries: &[Entry]) -> Result<i64> {
    conn.execute("INSERT INTO playlists (name) VALUES (?)", [name])?;
    let id = conn.last_insert_rowid();
    set_entries(conn, id, entries)?;
    Ok(id)
}

fn name(conn: &Connection, id: i64) -> Result<String> {
    let name = conn.query_row("SELECT name FROM playlists WHERE id = ?", [id], |r| r.get(0)).optional()?;
    name.ok_or(Error::NotFound("playlist"))
}

/// The first tracks that have artwork and are from different albums.
pub(super) fn covers(tracks: Vec<LibraryTrack>, count: usize) -> Vec<LibraryTrack> {
    let mut covers: Vec<LibraryTrack> = Vec::with_capacity(count);
    for track in tracks {
        let same = |c: &LibraryTrack| {
            c.source_id == track.source_id
                && (c.artwork_id == track.artwork_id || (!c.album.is_empty() && c.album == track.album))
        };
        if covers.len() < count && track.artwork_id.is_some() && !covers.iter().any(same) {
            covers.push(track);
        }
    }
    covers
}

impl Db {
    /// The first tracks of a playlist that have artwork and are from different albums.
    pub fn playlist_covers(&self, id: i64, count: usize) -> Result<Vec<LibraryTrack>> {
        Ok(covers(self.tracks(&TrackQuery::Playlist(id), None)?, count))
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, name, (SELECT count(*) FROM playlist_entries e JOIN tracks t USING (source_id, remote_id)
                 WHERE e.playlist_id = playlists.id), picture,
                 EXISTS (SELECT 1 FROM offline_wants w WHERE w.playlist_id = playlists.id)
             FROM playlists ORDER BY id",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(Playlist {
                id: r.get(0)?,
                name: r.get(1)?,
                track_count: r.get(2)?,
                picture: r.get(3)?,
                kept: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// With the tracks that its artwork is made from: the user's own picture, or up to three covers.
    pub fn with_covers(&self, playlist: Playlist) -> Result<(Playlist, Vec<LibraryTrack>)> {
        let covers = match playlist.picture {
            Some(picture) => vec![radio::picture(picture)],
            None => self.playlist_covers(playlist.id, 3)?,
        };
        Ok((playlist, covers))
    }

    pub fn create_playlist(&mut self, name: &str, tracks: &[i64]) -> Result<i64> {
        let tx = self.conn.transaction()?;
        let id = insert(&tx, name, &entries_of(&tx, tracks)?)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<()> {
        match self.conn.execute("UPDATE playlists SET name = ?2 WHERE id = ?1", params![id, name])? {
            0 => Err(Error::NotFound("playlist")),
            _ => Ok(()),
        }
    }

    /// Puts tracks at the end, but none that is in it already. Returns how many were added.
    pub fn add_to_playlist(&mut self, id: i64, tracks: &[i64]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        name(&tx, id)?;
        let mut all = entries(&tx, id)?;
        let before = all.len();
        for entry in entries_of(&tx, tracks)? {
            if !all.contains(&entry) {
                all.push(entry);
            }
        }
        set_entries(&tx, id, &all)?;
        tx.commit()?;
        Ok(all.len() - before)
    }

    /// Takes tracks out, however often they are in it.
    pub fn remove_from_playlist(&mut self, id: i64, tracks: &[i64]) -> Result<()> {
        self.conn.execute(
            "DELETE FROM playlist_entries WHERE playlist_id = ?1 AND (source_id, remote_id) IN
                 (SELECT source_id, remote_id FROM tracks WHERE id IN (SELECT value FROM json_each(?2)))",
            params![id, serde_json::to_string(tracks)?],
        )?;
        Ok(())
    }

    /// Moves tracks to other rows of the list that is shown. Returns false, and leaves everything as it
    /// is, if another track is in one of their rows by now.
    pub fn move_in_playlist(&mut self, id: i64, moves: &[Move]) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let mut shown: Vec<(usize, i64)> = tx
            .prepare_cached(
                "SELECT p.position, t.id FROM playlist_entries p JOIN tracks t USING (source_id, remote_id)
                 WHERE p.playlist_id = ? ORDER BY p.position",
            )?
            .query_map([id], |r| Ok((r.get::<_, i64>(0)? as usize, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        // Removed tracks leave gaps in the positions.
        let positions: Vec<usize> = tx
            .prepare_cached("SELECT position FROM playlist_entries WHERE playlist_id = ? ORDER BY position")?
            .query_map([id], |r| Ok(r.get::<_, i64>(0)? as usize))?
            .collect::<Result<_, _>>()?;
        let rows: Vec<_> = shown.iter().filter_map(|row| positions.binary_search(&row.0).ok()).collect();
        let mut all = entries(&tx, id)?;
        for &Move { track, from, to } in moves {
            if shown.get(from).is_none_or(|row| row.1 != track) || !move_entry(&mut all, &rows, from, to) {
                return Ok(false);
            }
            let row = shown.remove(from);
            shown.insert(to, row);
        }
        set_entries(&tx, id, &all)?;
        tx.commit()?;
        Ok(true)
    }

    /// Removes a playlist. The versions of the sources in `told` are deleted there with the next sync,
    /// unless they are somebody else's; the others are only hidden.
    pub fn remove_playlist(&mut self, id: i64, told: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE playlist_versions SET playlist_id = NULL, removed =
                 iif(NOT read_only AND source_id IN (SELECT value FROM json_each(?2)), 2, 1)
             WHERE playlist_id = ?1",
            params![id, serde_json::to_string(told)?],
        )?;
        tx.execute("DELETE FROM playlists WHERE id = ?", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// The sources that have a version of it, and whether it can't be changed there.
    pub fn playlist_versions(&self, id: i64) -> Result<Vec<(i64, bool)>> {
        let sql =
            "SELECT source_id, read_only FROM playlist_versions WHERE playlist_id = ? ORDER BY source_id";
        let mut statement = self.conn.prepare_cached(sql)?;
        Ok(statement.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
    }

    /// The sources with a version or a track of it.
    pub fn playlist_sources(&self, id: i64) -> Result<Vec<i64>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT source_id FROM playlist_versions WHERE playlist_id = ?1
             UNION SELECT source_id FROM playlist_entries WHERE playlist_id = ?1",
        )?;
        Ok(statement.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// How many playlists of servers were removed only here.
    pub fn hidden_playlists(&self) -> Result<u32> {
        let sql = "SELECT count(*) FROM playlist_versions WHERE removed = 1";
        Ok(self.conn.query_row(sql, [], |r| r.get(0))?)
    }

    /// Brings them back as the servers had them.
    pub fn show_hidden_playlists(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        let hidden: Vec<(i64, String, String, String)> = tx
            .prepare("SELECT source_id, remote_id, name, tracks FROM playlist_versions WHERE removed = 1")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        for (source, remote_id, name, tracks) in hidden {
            let tracks: Vec<String> = serde_json::from_str(&tracks)?;
            let entries: Vec<_> = tracks.into_iter().map(|t| (source, t)).collect();
            let id = insert(&tx, &name, &entries)?;
            tx.execute(
                "UPDATE playlist_versions SET playlist_id = ?, removed = 0 WHERE source_id = ? AND remote_id = ?",
                params![id, source, remote_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // Syncing with one source

    pub fn set_playlist_sync(&self, source_id: i64, mode: PlaylistSync) -> Result<()> {
        self.conn
            .execute("UPDATE sources SET playlist_sync = ? WHERE id = ?", params![mode.name(), source_id])?;
        if mode != PlaylistSync::Both {
            // What was to be deleted there stays there, also when the choice changes back.
            self.conn.execute(
                "UPDATE playlist_versions SET removed = 1 WHERE source_id = ? AND removed = 2",
                [source_id],
            )?;
        }
        Ok(())
    }

    pub fn finish_playlist_sync(&self, source_id: i64, now: i64, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE sources SET playlists_error = ?2,
                 playlists_synced_at = iif(?2 IS NULL, ?3, playlists_synced_at) WHERE id = ?1",
            params![source_id, error, now],
        )?;
        Ok(())
    }

    /// Takes over all playlists of a source, and returns what its server lacks if `both` ways are wanted.
    /// Tracks of other sources aren't touched.
    #[expect(clippy::too_many_lines, reason = "to be divided when it changes")]
    pub fn merge_playlists(
        &mut self,
        source_id: i64,
        playlists: &[RemotePlaylist],
        both: bool,
    ) -> Result<Vec<PlaylistChange>> {
        let tx = self.conn.transaction()?;
        let mut versions = versions(&tx, source_id)?;
        let known: HashSet<String> = tx
            .prepare("SELECT remote_id FROM tracks WHERE source_id = ?")?
            .query_map([source_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut changes = Vec::new();
        for remote in playlists {
            let own = |id: &String| (source_id, id.clone());
            let Some(version) = versions.remove(&remote.remote_id) else {
                let entries: Vec<_> = remote.track_ids.iter().map(own).collect();
                let id = insert(&tx, &remote.name, &entries)?;
                save_version(&tx, source_id, remote, Some(id))?;
                continue;
            };
            save_version(&tx, source_id, remote, version.playlist)?;
            let push = both && !remote.read_only;
            let Some(id) = version.playlist else {
                if version.removed && push {
                    let (remote_id, name) = (remote.remote_id.clone(), remote.name.clone());
                    changes.push(PlaylistChange::Delete { remote_id, name });
                }
                continue;
            };
            let master = entries(&tx, id)?;
            let local: Vec<_> = master.iter().filter(|e| e.0 == source_id).map(|e| e.1.clone()).collect();
            let merged = merge(&version.tracks, &local, &remote.track_ids);
            if merged != local {
                set_entries(&tx, id, &interleave(&master, source_id, &merged))?;
            }
            let mut name = name(&tx, id)?;
            // Unless it has a new name here.
            if name == version.name && name != remote.name {
                tx.execute("UPDATE playlists SET name = ? WHERE id = ?", params![remote.name, id])?;
                name = remote.name.clone();
            }
            if push && name != remote.name {
                changes
                    .push(PlaylistChange::Rename { remote_id: remote.remote_id.clone(), name: name.clone() });
            }
            // The server can't add what it no longer has.
            let there: HashSet<_> = remote.track_ids.iter().collect();
            let to: Vec<_> = merged.into_iter().filter(|t| there.contains(t) || known.contains(t)).collect();
            if push && to != remote.track_ids {
                let (remote_id, from) = (remote.remote_id.clone(), remote.track_ids.clone());
                changes.push(PlaylistChange::SetTracks { remote_id, name, from, to });
            }
        }
        // Gone from the server: its tracks leave the playlist, and an empty one goes, too.
        for (remote_id, version) in versions {
            tx.execute(
                "DELETE FROM playlist_versions WHERE source_id = ? AND remote_id = ?",
                params![source_id, remote_id],
            )?;
            if let Some(id) = version.playlist {
                tx.execute(
                    "DELETE FROM playlist_entries WHERE playlist_id = ? AND source_id = ?",
                    [id, source_id],
                )?;
                tx.execute(
                    "DELETE FROM playlists WHERE id = ?1
                         AND NOT EXISTS (SELECT 1 FROM playlist_entries WHERE playlist_id = ?1)",
                    [id],
                )?;
            }
        }
        if both {
            let missing: Vec<(i64, String)> = tx
                .prepare(
                    "SELECT id, name FROM playlists WHERE id NOT IN
                         (SELECT playlist_id FROM playlist_versions
                          WHERE source_id = ?1 AND playlist_id IS NOT NULL) ORDER BY id",
                )?
                .query_map([source_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            for (playlist, name) in missing {
                let tracks: Vec<_> = entries(&tx, playlist)?
                    .into_iter()
                    .filter(|(source, id)| *source == source_id && known.contains(id))
                    .map(|e| e.1)
                    .collect();
                if !tracks.is_empty() {
                    changes.push(PlaylistChange::Create { playlist, name, tracks });
                }
            }
        }
        tx.commit()?;
        Ok(changes)
    }

    /// The server made an empty playlist for this one.
    pub fn playlist_created(&self, source_id: i64, playlist: i64, remote_id: &str, name: &str) -> Result<()> {
        // Removed here meanwhile, it has to go there, too.
        self.conn.execute(
            "INSERT INTO playlist_versions (source_id, remote_id, playlist_id, name, tracks, removed)
             SELECT ?1, ?2, p.id, ?4, '[]', iif(p.id IS NULL, 2, 0)
             FROM (SELECT 1) LEFT JOIN playlists p ON p.id = ?3",
            params![source_id, remote_id, playlist, name],
        )?;
        Ok(())
    }

    pub fn playlist_name_kept(&self, source_id: i64, remote_id: &str, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE playlist_versions SET name = ? WHERE source_id = ? AND remote_id = ?",
            params![name, source_id, remote_id],
        )?;
        Ok(())
    }

    pub fn playlist_tracks_kept(&self, source_id: i64, remote_id: &str, tracks: &[String]) -> Result<()> {
        self.conn.execute(
            "UPDATE playlist_versions SET tracks = ? WHERE source_id = ? AND remote_id = ?",
            params![serde_json::to_string(tracks)?, source_id, remote_id],
        )?;
        Ok(())
    }

    pub fn playlist_deleted(&self, source_id: i64, remote_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM playlist_versions WHERE source_id = ? AND remote_id = ? AND removed",
            params![source_id, remote_id],
        )?;
        Ok(())
    }

    /// Takes a source's tracks out of all playlists. Those with nothing else go with it.
    pub(super) fn remove_from_playlists(conn: &Connection, source_id: i64) -> Result<()> {
        conn.execute(
            "DELETE FROM playlists WHERE id IN (SELECT playlist_id FROM playlist_entries WHERE source_id = ?1
                     UNION SELECT playlist_id FROM playlist_versions WHERE source_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM playlist_entries
                     WHERE playlist_id = playlists.id AND source_id <> ?1)",
            [source_id],
        )?;
        Ok(())
    }
}

fn versions(conn: &Connection, source_id: i64) -> Result<HashMap<String, Version>> {
    let mut statement = conn.prepare(
        "SELECT remote_id, playlist_id, name, tracks, removed = 2 FROM playlist_versions WHERE source_id = ?",
    )?;
    let rows = statement.query_map([source_id], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, String>(3)?, r.get(4)?))
    })?;
    rows.map(|row| {
        let (remote_id, playlist, name, tracks, removed) = row?;
        Ok((remote_id, Version { playlist, name, tracks: serde_json::from_str(&tracks)?, removed }))
    })
    .collect()
}

/// Remembers what the server has now.
fn save_version(
    conn: &Connection,
    source: i64,
    remote: &RemotePlaylist,
    playlist: Option<i64>,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO playlist_versions (source_id, remote_id, playlist_id, name, tracks, read_only)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (source_id, remote_id) DO UPDATE SET name = ?4, tracks = ?5, read_only = ?6",
    )?
    .execute(params![
        source,
        remote.remote_id,
        playlist,
        remote.name,
        serde_json::to_string(&remote.track_ids)?,
        remote.read_only
    ])?;
    Ok(())
}
