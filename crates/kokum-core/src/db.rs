//! The SQLite index over every source.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Params, Row, params};

use crate::provider::{KnownTracks, ScanItem, Settings};
use crate::{Error, Group, GroupBy, LibraryTrack, Playlist, RemotePlaylist, Result, Station, TrackQuery};

const SCHEMA: &str = r#"
CREATE TABLE sources (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    settings TEXT NOT NULL,
    scan INTEGER NOT NULL DEFAULT 0,
    synced_at INTEGER,
    error TEXT
);
CREATE TABLE tracks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    remote_id TEXT NOT NULL,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    album TEXT NOT NULL,
    album_artist TEXT NOT NULL,
    genre TEXT NOT NULL,
    year INTEGER,
    track_no INTEGER,
    disc_no INTEGER,
    duration_ms INTEGER NOT NULL,
    added_at INTEGER NOT NULL,
    artwork_id TEXT,
    favorite INTEGER NOT NULL DEFAULT 0,
    version TEXT,
    scan INTEGER NOT NULL,
    play_count INTEGER NOT NULL DEFAULT 0,
    played_at INTEGER,
    UNIQUE (source_id, remote_id)
);
CREATE INDEX tracks_album ON tracks (album, album_artist);
CREATE INDEX tracks_artist ON tracks (artist);
CREATE INDEX tracks_genre ON tracks (genre);
CREATE INDEX tracks_added ON tracks (added_at);
CREATE INDEX tracks_played ON tracks (played_at) WHERE played_at IS NOT NULL;
CREATE TABLE playlists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- NULL for playlists made in Kokum.
    source_id INTEGER REFERENCES sources(id) ON DELETE CASCADE,
    remote_id TEXT,
    name TEXT NOT NULL,
    UNIQUE (source_id, remote_id)
);
CREATE TABLE playlist_tracks (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    PRIMARY KEY (playlist_id, position)
) WITHOUT ROWID;
CREATE INDEX playlist_tracks_track ON playlist_tracks (track_id);
CREATE VIRTUAL TABLE tracks_fts USING fts5(
    title, artist, album, genre,
    content='tracks', content_rowid='id', tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER tracks_insert AFTER INSERT ON tracks BEGIN
    INSERT INTO tracks_fts (rowid, title, artist, album, genre)
    VALUES (new.id, new.title, new.artist, new.album, new.genre);
END;
CREATE TRIGGER tracks_delete AFTER DELETE ON tracks BEGIN
    INSERT INTO tracks_fts (tracks_fts, rowid, title, artist, album, genre)
    VALUES ('delete', old.id, old.title, old.artist, old.album, old.genre);
END;
CREATE TRIGGER tracks_update AFTER UPDATE OF title, artist, album, genre ON tracks BEGIN
    INSERT INTO tracks_fts (tracks_fts, rowid, title, artist, album, genre)
    VALUES ('delete', old.id, old.title, old.artist, old.album, old.genre);
    INSERT INTO tracks_fts (rowid, title, artist, album, genre)
    VALUES (new.id, new.title, new.artist, new.album, new.genre);
END;
"#;

/// Added in version 2.
const PREFERENCES: &str = "
CREATE TABLE preferences (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
PRAGMA user_version = 2;
";

/// Added in version 3.
const STATIONS: &str = "
CREATE TABLE stations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    url TEXT NOT NULL UNIQUE
);
PRAGMA user_version = 3;
";

const COLUMNS: &str = "t.id, t.source_id, t.remote_id, t.title, t.artist, t.album, t.genre, t.year, \
                       t.duration_ms, t.artwork_id, t.favorite, t.play_count";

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
}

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
        match version {
            0 => conn.execute_batch(&format!("BEGIN; {SCHEMA} {PREFERENCES} {STATIONS} COMMIT;"))?,
            1 => conn.execute_batch(&format!("BEGIN; {PREFERENCES} {STATIONS} COMMIT;"))?,
            2 => conn.execute_batch(&format!("BEGIN; {STATIONS} COMMIT;"))?,
            3 => {}
            _ => return Err(Error::Settings("The library was made by a newer version of Kokum".into())),
        }
        Ok(Self { conn })
    }

    // Preferences

    pub fn preference(&self, key: &str) -> Result<Option<String>> {
        let mut query = self.conn.prepare_cached("SELECT value FROM preferences WHERE key = ?")?;
        Ok(query.query_row([key], |r| r.get(0)).optional()?)
    }

    pub fn set_preference(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO preferences (key, value) VALUES (?, ?)", [key, value])?;
        Ok(())
    }

    // Sources

    pub fn add_source(&self, kind: &str, name: &str, settings: &Settings) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO sources (kind, name, settings) VALUES (?, ?, ?)",
            params![kind, name, serde_json::to_string(settings)?],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn remove_source(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM sources WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn sources(&self) -> Result<Vec<Source>> {
        let mut statement = self.conn.prepare(
            "SELECT id, kind, name, settings, synced_at, error,
                    (SELECT count(*) FROM tracks WHERE source_id = sources.id)
             FROM sources ORDER BY id",
        )?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(3)?,
                Source {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    name: r.get(2)?,
                    settings: Settings::new(),
                    synced_at: r.get(4)?,
                    error: r.get(5)?,
                    track_count: r.get(6)?,
                },
            ))
        })?;
        rows.map(|row| {
            let (settings, mut source) = row?;
            source.settings = serde_json::from_str(&settings)?;
            Ok(source)
        })
        .collect()
    }

    // Syncing

    pub fn known_tracks(&self, source_id: i64) -> Result<KnownTracks> {
        let mut statement = self.conn.prepare("SELECT remote_id, version FROM tracks WHERE source_id = ?")?;
        let rows = statement.query_map([source_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn begin_scan(&self, source_id: i64) -> Result<i64> {
        let scan = self
            .conn
            .query_row("UPDATE sources SET scan = scan + 1 WHERE id = ? RETURNING scan", [source_id], |r| {
                r.get(0)
            })
            .optional()?;
        scan.ok_or(Error::NotFound("source"))
    }

    pub fn store(&mut self, source_id: i64, scan: i64, items: &[ScanItem]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut seen =
                tx.prepare_cached("UPDATE tracks SET scan = ? WHERE source_id = ? AND remote_id = ?")?;
            let mut upsert = tx.prepare_cached(
                "INSERT INTO tracks (source_id, remote_id, title, artist, album, album_artist, genre, year,
                     track_no, disc_no, duration_ms, added_at, artwork_id, favorite, version, scan,
                     play_count, played_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, coalesce(?14, 0), ?15, ?16,
                     coalesce(?17, 0), ?18)
                 ON CONFLICT (source_id, remote_id) DO UPDATE SET
                     title = ?3, artist = ?4, album = ?5, album_artist = ?6, genre = ?7, year = ?8,
                     track_no = ?9, disc_no = ?10, duration_ms = ?11, artwork_id = ?13,
                     favorite = coalesce(?14, favorite), version = ?15, scan = ?16,
                     -- The higher count: a play the server hasn't heard of isn't forgotten.
                     play_count = max(play_count, coalesce(?17, 0)),
                     played_at = coalesce(max(played_at, ?18), played_at, ?18)",
            )?;
            for item in items {
                match item {
                    ScanItem::Unchanged(remote_id) => {
                        seen.execute(params![scan, source_id, remote_id])?;
                    }
                    ScanItem::Track(t) => {
                        let title = if t.title.is_empty() { "Unknown title" } else { &t.title };
                        let album_artist =
                            if t.album_artist.is_empty() { &t.artist } else { &t.album_artist };
                        upsert.execute(params![
                            source_id,
                            t.remote_id,
                            title,
                            t.artist,
                            t.album,
                            album_artist,
                            t.genre,
                            t.year,
                            t.track_no,
                            t.disc_no,
                            t.duration_ms as i64,
                            t.added_at,
                            t.artwork_id,
                            t.favorite,
                            t.version,
                            scan,
                            t.play_count,
                            t.played_at
                        ])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes what a complete scan didn't see.
    pub fn remove_unseen(&self, source_id: i64, scan: i64) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM tracks WHERE source_id = ? AND scan <> ?", [source_id, scan])?)
    }

    pub fn store_playlists(&mut self, source_id: i64, playlists: &[RemotePlaylist]) -> Result<()> {
        let tx = self.conn.transaction()?;
        let ids: Vec<&str> = playlists.iter().map(|p| p.remote_id.as_str()).collect();
        tx.execute(
            "DELETE FROM playlists WHERE source_id = ? AND remote_id NOT IN (SELECT value FROM json_each(?))",
            params![source_id, serde_json::to_string(&ids)?],
        )?;
        for playlist in playlists {
            let id: i64 = tx.query_row(
                "INSERT INTO playlists (source_id, remote_id, name) VALUES (?1, ?2, ?3)
                 ON CONFLICT (source_id, remote_id) DO UPDATE SET name = ?3 RETURNING id",
                params![source_id, playlist.remote_id, playlist.name],
                |r| r.get(0),
            )?;
            tx.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?", [id])?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO playlist_tracks (playlist_id, position, track_id)
                 SELECT ?, ?, id FROM tracks WHERE source_id = ? AND remote_id = ?",
            )?;
            for (position, track) in playlist.track_ids.iter().enumerate() {
                insert.execute(params![id, position as i64, source_id, track])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn finish_sync(&self, source_id: i64, now: i64, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE sources SET error = ?2, synced_at = iif(?2 IS NULL, ?3, synced_at) WHERE id = ?1",
            params![source_id, error, now],
        )?;
        Ok(())
    }

    // Browsing

    pub fn track(&self, id: i64) -> Result<LibraryTrack> {
        self.conn
            .query_row(&format!("SELECT {COLUMNS} FROM tracks t WHERE id = ?"), [id], track)
            .optional()?
            .ok_or(Error::NotFound("track"))
    }

    pub fn tracks(&self, query: &TrackQuery, limit: Option<u32>) -> Result<Vec<LibraryTrack>> {
        const BY_ALBUM: &str =
            "t.album_artist COLLATE NOCASE, t.year, t.album COLLATE NOCASE, t.disc_no, t.track_no, t.title";
        let by_title = "t.title COLLATE NOCASE, t.id";
        match query {
            TrackQuery::All => self.select("", by_title, limit, []),
            TrackQuery::Favorites => self.select("WHERE t.favorite", by_title, limit, []),
            TrackQuery::RecentlyPlayed => {
                self.select("WHERE t.played_at IS NOT NULL", "t.played_at DESC, t.id DESC", limit, [])
            }
            TrackQuery::MostPlayed => {
                self.select("WHERE t.play_count > 0", "t.play_count DESC, t.played_at DESC", limit, [])
            }
            TrackQuery::RecentlyAdded => self.select("", "t.added_at DESC, t.id DESC", limit, []),
            TrackQuery::Random => self.select("", "random()", limit, []),
            TrackQuery::Similar(id) => self.select(
                "JOIN tracks s ON s.id = ?1 AND t.id <> s.id
                 AND ((t.genre = s.genre AND s.genre <> '') OR (t.artist = s.artist AND s.artist <> ''))",
                "random()",
                limit,
                [id],
            ),
            TrackQuery::Search(text) => {
                // Each word is quoted, so nothing the user types is read as FTS syntax.
                let words: Vec<_> =
                    text.split_whitespace().map(|w| format!("\"{}\"*", w.replace('"', "\"\""))).collect();
                if words.is_empty() {
                    return Ok(Vec::new());
                }
                self.select(
                    "JOIN tracks_fts f ON f.rowid = t.id WHERE tracks_fts MATCH ?1",
                    "f.rank",
                    limit,
                    [words.join(" ")],
                )
            }
            TrackQuery::Album { name, artist } => {
                self.select("WHERE t.album = ?1 AND t.album_artist = ?2", BY_ALBUM, limit, [name, artist])
            }
            TrackQuery::Artist(name) => {
                self.select("WHERE t.artist = ?1 OR t.album_artist = ?1", BY_ALBUM, limit, [name])
            }
            TrackQuery::Genre(name) => self.select("WHERE t.genre = ?1", BY_ALBUM, limit, [name]),
            TrackQuery::Playlist(id) => self.select(
                "JOIN playlist_tracks p ON p.track_id = t.id WHERE p.playlist_id = ?1",
                "p.position",
                limit,
                [id],
            ),
        }
    }

    /// `filter` and `order` are SQL from this file, never user input.
    fn select(
        &self,
        filter: &str,
        order: &str,
        limit: Option<u32>,
        params: impl Params,
    ) -> Result<Vec<LibraryTrack>> {
        let limit = limit.map_or(-1, i64::from);
        let sql = format!("SELECT {COLUMNS} FROM tracks t {filter} ORDER BY {order} LIMIT {limit}");
        let mut statement = self.conn.prepare_cached(&sql)?;
        Ok(statement.query_map(params, track)?.collect::<Result<_, _>>()?)
    }

    pub fn groups(&self, by: GroupBy) -> Result<Vec<Group>> {
        self.list_groups(by, None)
    }

    /// The albums with the newest tracks, newest first.
    pub fn recent_albums(&self, limit: u32) -> Result<Vec<Group>> {
        self.list_groups(GroupBy::Album, Some(limit))
    }

    /// Sorted by name, or the `newest` ones.
    fn list_groups(&self, by: GroupBy, newest: Option<u32>) -> Result<Vec<Group>> {
        let (name, artist) = match by {
            GroupBy::Album => ("t.album", "t.album_artist"),
            GroupBy::Artist => ("t.artist", "''"),
            GroupBy::Genre => ("t.genre", "''"),
        };
        let by_name = format!("{name} COLLATE NOCASE, {artist}");
        let (picked, order, limit): (_, _, i64) = match newest {
            None => ("min(t.id)", by_name, -1),
            Some(limit) => ("max(t.added_at)", format!("picked DESC, {by_name}"), limit.into()),
        };
        // SQLite takes the bare columns from the row that holds the one minimum or maximum.
        let sql = format!(
            "SELECT {COLUMNS}, {name}, {artist}, count(*), {picked} AS picked FROM tracks t
             WHERE {name} <> '' GROUP BY {name}, {artist} ORDER BY {order} LIMIT {limit}"
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let rows = statement.query_map([], |r| {
            Ok(Group { sample: track(r)?, name: r.get(12)?, artist: r.get(13)?, track_count: r.get(14)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, name, (SELECT count(*) FROM playlist_tracks WHERE playlist_id = playlists.id)
             FROM playlists ORDER BY id",
        )?;
        let rows = statement
            .query_map([], |r| Ok(Playlist { id: r.get(0)?, name: r.get(1)?, track_count: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The first tracks of a playlist that have artwork and are from different albums.
    pub fn playlist_covers(&self, id: i64, count: usize) -> Result<Vec<LibraryTrack>> {
        let mut covers: Vec<LibraryTrack> = Vec::with_capacity(count);
        for track in self.tracks(&TrackQuery::Playlist(id), None)? {
            let same = |c: &LibraryTrack| {
                c.source_id == track.source_id
                    && (c.artwork_id == track.artwork_id || (!c.album.is_empty() && c.album == track.album))
            };
            if track.artwork_id.is_some() && !covers.iter().any(same) {
                covers.push(track);
                if covers.len() == count {
                    break;
                }
            }
        }
        Ok(covers)
    }

    pub fn stations(&self) -> Result<Vec<Station>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT id, name, url FROM stations ORDER BY name COLLATE NOCASE, id")?;
        let rows =
            statement.query_map([], |r| Ok(Station { id: r.get(0)?, name: r.get(1)?, url: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn add_station(&self, name: &str, url: &str) -> Result<i64> {
        let added =
            self.conn.execute("INSERT OR IGNORE INTO stations (name, url) VALUES (?, ?)", [name, url])?;
        if added == 0 {
            return Err(Error::Settings("This station is already in the list".into()));
        }
        Ok(self.conn.last_insert_rowid())
    }

    pub fn remove_station(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM stations WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn create_playlist(&mut self, name: &str, tracks: &[i64]) -> Result<i64> {
        let tx = self.conn.transaction()?;
        tx.execute("INSERT INTO playlists (name) VALUES (?)", [name])?;
        let id = tx.last_insert_rowid();
        for (position, track) in tracks.iter().enumerate() {
            tx.execute("INSERT INTO playlist_tracks VALUES (?, ?, ?)", params![id, position as i64, track])?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn set_favorite(&self, id: i64, favorite: bool) -> Result<()> {
        self.conn.execute("UPDATE tracks SET favorite = ? WHERE id = ?", params![favorite, id])?;
        Ok(())
    }

    /// Makes these a source's only favorites. Returns the tracks that changed.
    pub fn store_favorites(&self, source_id: i64, remote_ids: &[String]) -> Result<Vec<i64>> {
        let mut statement = self.conn.prepare_cached(
            "UPDATE tracks SET favorite = NOT favorite
             WHERE source_id = ?1 AND favorite <> (remote_id IN (SELECT value FROM json_each(?2)))
             RETURNING id",
        )?;
        let changed =
            statement.query_map(params![source_id, serde_json::to_string(remote_ids)?], |r| r.get(0))?;
        Ok(changed.collect::<Result<_, _>>()?)
    }

    pub fn record_play(&self, id: i64, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET play_count = play_count + 1, played_at = ? WHERE id = ?",
            [now, id],
        )?;
        Ok(())
    }
}

fn track(r: &Row) -> rusqlite::Result<LibraryTrack> {
    Ok(LibraryTrack {
        id: r.get(0)?,
        source_id: r.get(1)?,
        remote_id: r.get(2)?,
        title: r.get(3)?,
        artist: r.get(4)?,
        album: r.get(5)?,
        genre: r.get(6)?,
        year: r.get(7)?,
        duration_ms: r.get::<_, i64>(8)? as u64,
        artwork_id: r.get(9)?,
        favorite: r.get(10)?,
        play_count: r.get(11)?,
    })
}
