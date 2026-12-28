//! Lists of tracks, albums and genres, and what the user did with tracks.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Params, Row, params};

use super::Db;
use crate::{Error, Group, GroupBy, LibraryTrack, Result, Station, TrackQuery, TrackSort, artists};

/// What `track` reads, in its order. Columns after these are read by name.
pub(super) const COLUMNS: &str = "t.id, t.source_id, t.remote_id, t.title, t.artist, t.album, t.genre, t.year, \
                       t.duration_ms, t.artwork_id, t.favorite, t.play_count, \
                       (SELECT group_concat(a.name, char(10) ORDER BY c.credited) FROM track_artists c \
                        JOIN artists a ON a.id = c.artist_id WHERE c.track_id = t.id AND c.credited), \
                       EXISTS (SELECT 1 FROM offline_files f \
                        WHERE f.source_id = t.source_id AND f.remote_id = t.remote_id), \
                       EXISTS (SELECT 1 FROM offline_wants w \
                        WHERE w.source_id = t.source_id AND w.remote_id = t.remote_id)";

impl Db {
    pub fn track(&self, id: i64) -> Result<LibraryTrack> {
        self.conn
            .query_row(&format!("SELECT {COLUMNS} FROM tracks t WHERE id = ?"), [id], track)
            .optional()?
            .ok_or(Error::NotFound("track"))
    }

    /// The tracks and radio stations with these ids; `None` for those that are gone.
    pub fn tracks_by_id(&self, ids: &[i64]) -> Result<Vec<Option<LibraryTrack>>> {
        let stations: Vec<_> = if ids.iter().any(|id| *id < 0) {
            self.stations()?.iter().map(Station::track).collect()
        } else {
            Vec::new()
        };
        let mut statement = self.conn.prepare(&format!("SELECT {COLUMNS} FROM tracks t WHERE id = ?"))?;
        let find = |id: &i64| match id {
            ..0 => Ok(stations.iter().find(|s| s.id == *id).cloned()),
            _ => Ok(statement.query_row([id], track).optional()?),
        };
        ids.iter().map(find).collect()
    }

    /// A track's ReplayGain in dB, if its source knows it.
    pub(crate) fn gain(&self, id: i64) -> Result<Option<f32>> {
        let mut statement = self.conn.prepare_cached("SELECT gain FROM tracks WHERE id = ?")?;
        Ok(statement.query_row([id], |r| r.get(0)).optional()?.flatten())
    }

    /// How many tracks have a ReplayGain.
    pub fn tracks_with_gain(&self) -> Result<u32> {
        Ok(self.conn.query_row("SELECT count(gain) FROM tracks", [], |r| r.get(0))?)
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
            TrackQuery::Offline => self.select(
                "JOIN offline_files o ON o.source_id = t.source_id AND o.remote_id = t.remote_id",
                BY_ALBUM,
                limit,
                [],
            ),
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
            TrackQuery::Search(text) => self.search_tracks(text, limit),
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
            TrackQuery::Smart(id) => {
                let mut tracks = self.tracks_of_smart(*id)?;
                tracks.truncate(limit.map_or(usize::MAX, |limit| limit as usize));
                Ok(tracks)
            }
            TrackQuery::Playlist(id) => self.select(
                "JOIN playlist_entries p USING (source_id, remote_id) WHERE p.playlist_id = ?1",
                "p.position",
                limit,
                [id],
            ),
        }
    }

    fn search_tracks(&self, text: &str, limit: Option<u32>) -> Result<Vec<LibraryTrack>> {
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

    /// Tracks that the library no longer has come last.
    pub fn sort_tracks(&self, tracks: &mut [LibraryTrack], by: TrackSort, descending: bool) -> Result<()> {
        let places = self.places(by, descending)?;
        tracks.sort_by_key(|t| places.get(&t.id).copied().unwrap_or(usize::MAX));
        Ok(())
    }

    /// The place of every track in this order. Only what they are sorted by is turned around: albums stay
    /// in their own order. Tracks without it come last in both directions.
    pub(super) fn places(&self, by: TrackSort, descending: bool) -> Result<HashMap<i64, usize>> {
        const ON_ALBUM: &str = "album COLLATE NOCASE, album_artist COLLATE NOCASE, disc_no, track_no";
        let way = if descending { "DESC" } else { "ASC" };
        let order = match by {
            TrackSort::Title => format!("title COLLATE NOCASE {way}"),
            TrackSort::Artist => format!("artist = '', artist COLLATE NOCASE {way}, year, {ON_ALBUM}"),
            TrackSort::Album => format!(
                "album = '', album COLLATE NOCASE {way}, album_artist COLLATE NOCASE, disc_no, track_no"
            ),
            TrackSort::Year => format!("ifnull(year, 0) = 0, year {way}, {ON_ALBUM}"),
            TrackSort::Plays => format!("play_count {way}"),
            TrackSort::Added => format!("added_at {way}, {ON_ALBUM}"),
            TrackSort::Played => format!("played_at IS NULL, played_at {way}"),
        };
        let sql = format!("SELECT id FROM tracks ORDER BY {order}, title COLLATE NOCASE, id");
        let mut statement = self.conn.prepare_cached(&sql)?;
        let ids = statement.query_map([], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?;
        Ok(ids.into_iter().zip(0usize..).collect())
    }

    /// The tracks with these ids, in their order; without those that are gone.
    pub(super) fn tracks_in_order(&self, ids: &[i64]) -> Result<Vec<LibraryTrack>> {
        let ids = serde_json::to_string(ids)?;
        self.select("JOIN json_each(?1) wanted ON t.id = wanted.value", "wanted.key", None, [ids])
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
    pub(super) fn list_groups(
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
        // Only albums can be kept as a whole.
        let kept = if name == "t.album" {
            "EXISTS (SELECT 1 FROM offline_wants w WHERE w.album = t.album AND w.album_artist = t.album_artist)"
        } else {
            "NULL"
        };
        // SQLite takes the bare columns from the row that holds the one minimum or maximum.
        let sql = format!(
            "SELECT {COLUMNS}, {name} AS group_name, {artist} AS group_artist, count(*) AS track_count,
                    {picked} AS picked, {kept} AS kept FROM tracks t
             WHERE {name} <> '' {filter} GROUP BY {name}, {artist} ORDER BY {order} LIMIT {limit}"
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let rows = statement.query_map(params, |r| {
            Ok(Group {
                sample: track(r)?,
                name: r.get("group_name")?,
                artist: r.get("group_artist")?,
                track_count: r.get("track_count")?,
                album_count: 0,
                key: String::new(),
                kept: r.get("kept")?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_favorites(&self, ids: &[i64], favorite: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET favorite = ? WHERE id IN (SELECT value FROM json_each(?))",
            params![favorite, serde_json::to_string(ids)?],
        )?;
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
}

pub(super) fn track(r: &Row) -> rusqlite::Result<LibraryTrack> {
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
        copied: r.get(13)?,
        kept: r.get(14)?,
    })
}
