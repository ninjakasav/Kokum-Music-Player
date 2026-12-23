//! The SQLite index over every source.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Params, Row, params};

use crate::artists::{self, Names, Splitter};
use crate::provider::{KnownTracks, ScanItem, Settings};
use crate::{
    ArtistRule, Error, Group, GroupBy, LibraryTrack, Playlist, RemotePlaylist, Result, Station, TrackQuery,
};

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

/// Added in version 4. All but the lists and the rules follows from the tracks.
const ARTISTS: &str = "
-- One artist per line; empty when the provider only gives the text.
ALTER TABLE tracks ADD COLUMN artist_list TEXT NOT NULL DEFAULT '';
ALTER TABLE tracks ADD COLUMN album_artist_list TEXT NOT NULL DEFAULT '';
-- Reads files again, which may list their artists.
UPDATE tracks SET version = NULL;
DELETE FROM preferences WHERE key = 'artists-state';
CREATE TABLE artists (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    track_count INTEGER NOT NULL,
    album_count INTEGER NOT NULL,
    sample INTEGER NOT NULL
);
CREATE TABLE artist_names (
    artist_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (artist_id, name)
) WITHOUT ROWID;
CREATE TABLE track_artists (
    artist_id INTEGER NOT NULL,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    -- The place in the track's credit, from 1; 0 when only the album names the artist.
    credited INTEGER NOT NULL,
    PRIMARY KEY (artist_id, track_id)
) WITHOUT ROWID;
CREATE INDEX track_artists_track ON track_artists (track_id);
CREATE TABLE artist_rules (
    name TEXT PRIMARY KEY,
    artist TEXT NOT NULL
) WITHOUT ROWID;
PRAGMA user_version = 4;
";

/// Added in version 5: what the user changed about playlists and stations.
const PICTURES: &str = "
CREATE TABLE pictures (
    -- Never used again, so that a copy of an old picture isn't taken for a new one.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    data BLOB NOT NULL
);
-- For a server's playlist, whose name and presence follow the server.
ALTER TABLE playlists ADD COLUMN own_name TEXT;
ALTER TABLE playlists ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
ALTER TABLE playlists ADD COLUMN picture INTEGER;
ALTER TABLE stations ADD COLUMN picture INTEGER;
CREATE TRIGGER playlists_picture AFTER UPDATE OF picture ON playlists WHEN old.picture IS NOT new.picture
BEGIN DELETE FROM pictures WHERE id = old.picture; END;
CREATE TRIGGER playlists_delete AFTER DELETE ON playlists
BEGIN DELETE FROM pictures WHERE id = old.picture; END;
CREATE TRIGGER stations_picture AFTER UPDATE OF picture ON stations WHEN old.picture IS NOT new.picture
BEGIN DELETE FROM pictures WHERE id = old.picture; END;
CREATE TRIGGER stations_delete AFTER DELETE ON stations
BEGIN DELETE FROM pictures WHERE id = old.picture; END;
PRAGMA user_version = 5;
";

/// The preferences for artists' names, which are on unless they say "no".
pub const SPLIT_ARTISTS: &str = "split-artists";
pub const MERGE_ARTISTS: &str = "merge-artists";
/// What the artists were made from.
const ARTISTS_STATE: &str = "artists-state";

const COLUMNS: &str = "t.id, t.source_id, t.remote_id, t.title, t.artist, t.album, t.genre, t.year, \
                       t.duration_ms, t.artwork_id, t.favorite, t.play_count, \
                       (SELECT group_concat(a.name, char(10) ORDER BY c.credited) FROM track_artists c \
                        JOIN artists a ON a.id = c.artist_id WHERE c.track_id = t.id AND c.credited)";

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
        let steps = [SCHEMA, PREFERENCES, STATIONS, ARTISTS, PICTURES];
        match usize::try_from(version).ok().and_then(|v| steps.get(v..)) {
            Some([]) => {}
            Some(missing) => conn.execute_batch(&format!("BEGIN; {} COMMIT;", missing.join(" ")))?,
            None => return Err(Error::Settings("The library was made by a newer version of Kokum".into())),
        }
        let mut db = Self { conn };
        // Made by other rules, or not at all.
        let state = db.preference(ARTISTS_STATE)?.unwrap_or_default();
        if !state.starts_with(&format!("{}-", artists::RULES)) {
            db.update_artists()?;
        }
        Ok(db)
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
                     play_count, played_at, artist_list, album_artist_list)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, coalesce(?14, 0), ?15, ?16,
                     coalesce(?17, 0), ?18, ?19, ?20)
                 ON CONFLICT (source_id, remote_id) DO UPDATE SET
                     title = ?3, artist = ?4, album = ?5, album_artist = ?6, genre = ?7, year = ?8,
                     track_no = ?9, disc_no = ?10, duration_ms = ?11, artwork_id = ?13,
                     artist_list = ?19, album_artist_list = ?20,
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
                        let (album_artist, album_artists) = if t.album_artist.is_empty() {
                            (&t.artist, &t.artists)
                        } else {
                            (&t.album_artist, &t.album_artists)
                        };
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
                            t.played_at,
                            artist_list(&t.artists),
                            artist_list(album_artists)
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

    /// The query for the album that a track is on, if it is on one.
    pub fn album_of(&self, id: i64) -> Result<Option<TrackQuery>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT album, album_artist FROM tracks WHERE id = ? AND album <> ''")?;
        let album = |r: &Row| Ok(TrackQuery::Album { name: r.get(0)?, artist: r.get(1)? });
        Ok(statement.query_row([id], album).optional()?)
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
                 AND ((t.genre = s.genre AND s.genre <> '') OR t.id IN (
                     SELECT other.track_id FROM track_artists own
                     JOIN track_artists other ON other.artist_id = own.artist_id AND other.credited
                     WHERE own.track_id = ?1 AND own.credited))",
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
            TrackQuery::Artist(key) => self.select(
                "JOIN track_artists c ON c.track_id = t.id AND c.credited
                 WHERE c.artist_id = (SELECT id FROM artists WHERE key = ?1)",
                BY_ALBUM,
                limit,
                [key],
            ),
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
        match by {
            GroupBy::Album => self.list_groups("t.album", "t.album_artist", "", None, []),
            GroupBy::Genre => self.list_groups("t.genre", "''", "", None, []),
            GroupBy::Artist => self.artists("", []),
        }
    }

    /// The albums with the newest tracks, newest first.
    pub fn recent_albums(&self, limit: u32) -> Result<Vec<Group>> {
        self.list_groups("t.album", "t.album_artist", "", Some(limit), [])
    }

    /// Sorted by name, or the `newest` ones.
    fn list_groups(
        &self,
        name: &str,
        artist: &str,
        filter: &str,
        newest: Option<u32>,
        params: impl Params,
    ) -> Result<Vec<Group>> {
        let by_name = format!("{name} COLLATE NOCASE, {artist}");
        let (picked, order, limit): (_, _, i64) = match newest {
            None => ("min(t.id)", by_name, -1),
            Some(limit) => ("max(t.added_at)", format!("picked DESC, {by_name}"), limit.into()),
        };
        // SQLite takes the bare columns from the row that holds the one minimum or maximum.
        let sql = format!(
            "SELECT {COLUMNS}, {name}, {artist}, count(*), {picked} AS picked FROM tracks t
             WHERE {name} <> '' {filter} GROUP BY {name}, {artist} ORDER BY {order} LIMIT {limit}"
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let rows = statement.query_map(params, |r| {
            Ok(Group {
                sample: track(r)?,
                name: r.get(13)?,
                artist: r.get(14)?,
                track_count: r.get(15)?,
                album_count: 0,
                key: String::new(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // Artists

    /// `filter` is SQL from this file, never user input.
    fn artists(&self, filter: &str, params: impl Params) -> Result<Vec<Group>> {
        let sql = format!(
            "SELECT {COLUMNS}, a.name, a.track_count, a.album_count, a.key
             FROM artists a JOIN tracks t ON t.id = a.sample {filter} ORDER BY a.name COLLATE NOCASE, a.key"
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let rows = statement.query_map(params, |r| {
            Ok(Group {
                sample: track(r)?,
                name: r.get(13)?,
                artist: String::new(),
                track_count: r.get(14)?,
                album_count: r.get(15)?,
                key: r.get(16)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The artist that a name belongs to.
    pub fn artist_named(&self, name: &str) -> Result<Option<Group>> {
        let filter = "WHERE a.id = (SELECT artist_id FROM artist_names WHERE name = ?1)";
        Ok(self.artists(filter, [name])?.pop())
    }

    /// The whole albums that an artist is credited or plays on.
    pub fn artist_albums(&self, key: &str) -> Result<Vec<Group>> {
        let filter = "AND (t.album, t.album_artist) IN (
            SELECT own.album, own.album_artist FROM track_artists c JOIN tracks own ON own.id = c.track_id
            WHERE c.artist_id = (SELECT id FROM artists WHERE key = ?1))";
        self.list_groups("t.album", "t.album_artist", filter, None, [key])
    }

    /// Every spelling of an artist's name.
    pub fn artist_names(&self, key: &str) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT n.name FROM artist_names n JOIN artists a ON a.id = n.artist_id
             WHERE a.key = ? ORDER BY n.name COLLATE NOCASE, n.name",
        )?;
        Ok(statement.query_map([key], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// Other artists whose name contains the text or, without a text, looks like this artist's.
    pub fn artist_matches(&self, key: &str, text: &str, count: usize) -> Result<Vec<Group>> {
        let artists = self.groups(GroupBy::Artist)?;
        let Some(own) = artists.iter().find(|a| a.key == key).map(|a| artists::plain(&a.name)) else {
            return Ok(Vec::new());
        };
        let text = text.trim();
        let wanted = artists::plain(text);
        let mut found: Vec<_> = artists
            .into_iter()
            .filter(|a| a.key != key)
            .filter_map(|a| {
                let name = artists::plain(&a.name);
                let rank = if text.is_empty() {
                    // A letter in four may differ.
                    Some(artists::distance(&own, &name)).filter(|d| d * 4 <= own.chars().count())
                } else {
                    // Names that start with it come first.
                    name.find(&wanted).map(|at| at.min(1))
                };
                rank.map(|rank| (rank, a))
            })
            .collect();
        found.sort_by_key(|(rank, a)| (*rank, std::cmp::Reverse(a.track_count)));
        Ok(found.into_iter().take(count).map(|(_, a)| a).collect())
    }

    /// Makes one artist of two. The other's name stays.
    pub fn merge_artist(&mut self, key: &str, into: &str) -> Result<()> {
        let names = self.artist_names(key)?;
        let find = "SELECT name FROM artists WHERE key = ?";
        let target: Option<String> = self.conn.query_row(find, [into], |r| r.get(0)).optional()?;
        let target = target.ok_or(Error::NotFound("artist"))?;
        let tx = self.conn.transaction()?;
        for name in names.iter().filter(|n| **n != target) {
            tx.execute("INSERT OR REPLACE INTO artist_rules (name, artist) VALUES (?, ?)", [name, &target])?;
        }
        tx.commit()?;
        self.update_artists()
    }

    /// Makes a spelling an artist of its own.
    pub fn separate_artist(&mut self, name: &str) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO artist_rules (name, artist) VALUES (?1, ?1)", [name])?;
        self.update_artists()
    }

    pub fn artist_rules(&self) -> Result<Vec<ArtistRule>> {
        let mut statement =
            self.conn.prepare_cached("SELECT name, artist FROM artist_rules ORDER BY name COLLATE NOCASE")?;
        let rows = statement.query_map([], |r| Ok(ArtistRule { name: r.get(0)?, artist: r.get(1)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn remove_artist_rule(&mut self, name: &str) -> Result<()> {
        self.conn.execute("DELETE FROM artist_rules WHERE name = ?", [name])?;
        self.update_artists()
    }

    /// Makes the artists anew from the tracks, the preferences and the rules, if any of them changed.
    pub fn update_artists(&mut self) -> Result<()> {
        let on = |key| Ok::<_, Error>(self.preference(key)?.as_deref() != Some("no"));
        let (split, merge) = (on(SPLIT_ARTISTS)?, on(MERGE_ARTISTS)?);
        let rules: Vec<_> = self.artist_rules()?.into_iter().map(|r| (r.name, r.artist)).collect();

        // Equal credits and albums are kept once.
        let mut credits: Interned<String> = Interned::default();
        let mut albums: Interned<(String, String)> = Interned::default();
        let mut tracks: Vec<(i64, Option<usize>, usize, usize)> = Vec::new();
        {
            let mut statement = self.conn.prepare_cached(
                "SELECT id, album, artist, album_artist, artist_list, album_artist_list FROM tracks ORDER BY id",
            )?;
            let mut rows = statement.query([])?;
            while let Some(r) = rows.next()? {
                let (album, artist, album_artist): (String, String, String) =
                    (r.get(1)?, r.get(2)?, r.get(3)?);
                let (list, album_list): (String, String) = (r.get(4)?, r.get(5)?);
                let album = (!album.is_empty()).then(|| albums.add((album, album_artist.clone())));
                let credit = |text, list: String| if split && !list.is_empty() { list } else { text };
                let own = credits.add(credit(artist, list));
                tracks.push((r.get(0)?, album, own, credits.add(credit(album_artist, album_list))));
            }
        }
        let mut state = DefaultHasher::new();
        (split, merge, &rules, &credits.values, &albums.values, &tracks).hash(&mut state);
        let state = format!("{}-{}", artists::RULES, state.finish());
        if self.preference(ARTISTS_STATE)?.as_deref() == Some(&state) {
            return Ok(());
        }

        // The names in each credit.
        let mut uses = vec![0u32; credits.values.len()];
        tracks.iter().for_each(|&(_, _, own, album)| [own, album].iter().for_each(|&c| uses[c] += 1));
        let names: Vec<Vec<String>> = if split {
            let splitter = Splitter::new(credits.values.iter().map(String::as_str).zip(uses.iter().copied()));
            credits.values.iter().map(|c| splitter.split(c)).collect()
        } else {
            credits.values.iter().map(|c| Vec::from_iter((!c.is_empty()).then(|| c.clone()))).collect()
        };

        // The artists in each credit, and how often each has which name.
        let rules: HashMap<String, String> = rules.into_iter().collect();
        let resolver = Names::new(merge, &rules, names.iter().flatten().map(String::as_str));
        let mut keys: Interned<String> = Interned::default();
        let mut spellings: Vec<HashMap<&str, u32>> = Vec::new();
        let mut credited: Vec<Vec<usize>> = Vec::with_capacity(names.len());
        for (names, uses) in names.iter().zip(&uses) {
            let artists = names.iter().map(|name| {
                let artist = keys.add(resolver.key(name));
                spellings.resize_with(keys.values.len(), HashMap::new);
                *spellings[artist].entry(name).or_default() += uses;
                artist
            });
            credited.push(artists.collect());
        }
        // Whatever the user merged something into gives its name.
        let chosen: HashSet<&str> = rules.values().map(String::as_str).collect();

        let mut stats: Vec<Stats> = keys.values.iter().map(|_| Stats::default()).collect();
        let tx = self.conn.transaction()?;
        tx.execute_batch("DELETE FROM track_artists; DELETE FROM artist_names; DELETE FROM artists;")?;
        {
            let mut link = tx.prepare_cached(
                "INSERT OR IGNORE INTO track_artists (artist_id, track_id, credited) VALUES (?, ?, ?)",
            )?;
            for &(track, album, own, by_album) in &tracks {
                for (credit, is_own) in [(own, true), (by_album, false)] {
                    for (place, &artist) in credited[credit].iter().enumerate() {
                        let place = if is_own { place as i64 + 1 } else { 0 };
                        if link.execute(params![artist as i64, track, place])? == 0 {
                            continue;
                        }
                        let stats = &mut stats[artist];
                        stats.albums.extend(album);
                        stats.tracks += u32::from(is_own);
                        // A track of their own has the better picture.
                        if stats.sample.is_none_or(|(_, sample_is_own)| is_own && !sample_is_own) {
                            stats.sample = Some((track, is_own));
                        }
                    }
                }
            }
            let mut add = tx.prepare_cached("INSERT INTO artists VALUES (?, ?, ?, ?, ?, ?)")?;
            let mut add_name = tx.prepare_cached("INSERT INTO artist_names VALUES (?, ?)")?;
            for (id, ((key, names), stats)) in keys.values.iter().zip(&spellings).zip(&stats).enumerate() {
                let (Some((name, _)), Some((sample, _))) = (
                    names
                        .iter()
                        .max_by_key(|&(name, uses)| (chosen.contains(name), uses, std::cmp::Reverse(name))),
                    stats.sample,
                ) else {
                    continue;
                };
                add.execute(params![id as i64, key, name, stats.tracks, stats.albums.len() as i64, sample])?;
                for name in names.keys() {
                    add_name.execute(params![id as i64, name])?;
                }
            }
        }
        tx.execute("INSERT OR REPLACE INTO preferences (key, value) VALUES (?, ?)", [ARTISTS_STATE, &state])?;
        tx.commit()?;
        Ok(())
    }

    // Playlists and stations

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, coalesce(own_name, name),
                 (SELECT count(*) FROM playlist_tracks WHERE playlist_id = playlists.id),
                 picture
             FROM playlists WHERE NOT hidden ORDER BY id",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(Playlist { id: r.get(0)?, name: r.get(1)?, track_count: r.get(2)?, picture: r.get(3)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The source of a playlist that isn't Kokum's own, and its id there.
    pub fn remote_playlist(&self, id: i64) -> Result<Option<(i64, String)>> {
        let sql = "SELECT source_id, remote_id FROM playlists WHERE id = ? AND source_id IS NOT NULL";
        let mut statement = self.conn.prepare_cached(sql)?;
        Ok(statement.query_row([id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    /// After its server did the same.
    pub fn playlist_renamed(&self, id: i64, name: &str) -> Result<()> {
        self.conn
            .execute("UPDATE playlists SET name = ?2, own_name = NULL WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    /// After its server did the same.
    pub fn playlist_deleted(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM playlists WHERE id = ?", [id])?;
        Ok(())
    }

    /// Only here: a server isn't told. With the server's own name, it follows the server again.
    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE playlists SET name = iif(source_id IS NULL, ?2, name),
                 own_name = iif(source_id IS NULL, NULL, nullif(?2, name)) WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    /// Deletes a playlist made in Kokum. A server's is only hidden, and stays so when it is synced.
    pub fn remove_playlist(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE playlists SET hidden = 1 WHERE id = ? AND source_id IS NOT NULL", [id])?;
        self.conn.execute("DELETE FROM playlists WHERE id = ? AND source_id IS NULL", [id])?;
        Ok(())
    }

    /// How many playlists of servers are hidden.
    pub fn hidden_playlists(&self) -> Result<u32> {
        Ok(self.conn.query_row("SELECT count(*) FROM playlists WHERE hidden", [], |r| r.get(0))?)
    }

    pub fn show_hidden_playlists(&self) -> Result<()> {
        self.conn.execute("UPDATE playlists SET hidden = 0 WHERE hidden", [])?;
        Ok(())
    }

    // Pictures: artwork that the user chose

    pub fn picture(&self, id: &str) -> Result<Option<Vec<u8>>> {
        let mut statement = self.conn.prepare_cached("SELECT data FROM pictures WHERE id = ?")?;
        Ok(statement.query_row([id], |r| r.get(0)).optional()?)
    }

    /// Without a picture it has its own artwork again.
    pub fn set_playlist_picture(&mut self, id: i64, picture: Option<&[u8]>) -> Result<()> {
        self.set_picture("playlists", id, picture)
    }

    pub fn set_station_picture(&mut self, id: i64, picture: Option<&[u8]>) -> Result<()> {
        self.set_picture("stations", id, picture)
    }

    /// Triggers delete the old picture. `table` is a name from this file, never user input.
    fn set_picture(&mut self, table: &str, id: i64, picture: Option<&[u8]>) -> Result<()> {
        let tx = self.conn.transaction()?;
        let new = match picture {
            Some(data) => {
                tx.execute("INSERT INTO pictures (data) VALUES (?)", [data])?;
                Some(tx.last_insert_rowid())
            }
            None => None,
        };
        if tx.execute(&format!("UPDATE {table} SET picture = ? WHERE id = ?"), params![new, id])? == 0 {
            // Removed meanwhile; this also takes the picture back.
            return Err(Error::NotFound(if table == "stations" { "station" } else { "playlist" }));
        }
        tx.commit()?;
        Ok(())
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
            .prepare_cached("SELECT id, name, url, picture FROM stations ORDER BY name COLLATE NOCASE, id")?;
        let rows = statement.query_map([], |r| {
            Ok(Station { id: r.get(0)?, name: r.get(1)?, url: r.get(2)?, picture: r.get(3)? })
        })?;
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

    pub fn edit_station(&self, id: i64, name: &str, url: &str) -> Result<()> {
        let sql = "UPDATE OR IGNORE stations SET name = ?2, url = ?3 WHERE id = ?1";
        if self.conn.execute(sql, params![id, name, url])? == 0 {
            return Err(Error::Settings("Another station has this address".into()));
        }
        Ok(())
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

/// Numbers equal values once.
struct Interned<T> {
    values: Vec<T>,
    places: HashMap<T, usize>,
}

impl<T> Default for Interned<T> {
    fn default() -> Self {
        Self { values: Vec::new(), places: HashMap::new() }
    }
}

impl<T: Clone + Eq + Hash> Interned<T> {
    fn add(&mut self, value: T) -> usize {
        if let Some(&place) = self.places.get(&value) {
            return place;
        }
        self.values.push(value.clone());
        self.places.insert(value, self.values.len() - 1);
        self.values.len() - 1
    }
}

/// What the list of artists shows about one.
#[derive(Default)]
struct Stats {
    tracks: u32,
    albums: HashSet<usize>,
    /// A track, and whether it credits the artist itself.
    sample: Option<(i64, bool)>,
}

fn artist_list(artists: &[String]) -> String {
    let clean = artists.iter().map(|a| a.split_whitespace().collect::<Vec<_>>().join(" "));
    clean.filter(|a| !a.is_empty()).collect::<Vec<_>>().join(&artists::LISTED.to_string())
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
        artists: r
            .get::<_, Option<String>>(12)?
            .map(|names| names.split(artists::LISTED).map(Into::into).collect())
            .unwrap_or_default(),
    })
}
