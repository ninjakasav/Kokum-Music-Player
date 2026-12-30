//! The steps that make the tables, one for each version of the library. A step that was published never
//! changes; `tests/data` has a library to try them on.

/// The version of a library is the number of steps it has taken.
pub(super) const STEPS: &[&str] = &[
    SCHEMA,
    PREFERENCES,
    STATIONS,
    ARTISTS,
    PICTURES,
    MASTERS,
    TRAITS,
    PLAYS,
    SMART,
    OFFLINE,
    OFFSETS,
    SPANS,
];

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

/// Added in version 6. A playlist belongs to Kokum and may have tracks of every source. A source's
/// version holds what its server had when they last met.
const MASTERS: &str = "
CREATE TABLE masters (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    picture INTEGER
);
INSERT INTO masters SELECT id, coalesce(own_name, name), picture FROM playlists WHERE NOT hidden;
-- By the source's own ids, so that a track the library misses for a while keeps its place.
CREATE TABLE playlist_entries (
    playlist_id INTEGER NOT NULL REFERENCES masters(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    remote_id TEXT NOT NULL,
    PRIMARY KEY (playlist_id, position)
) WITHOUT ROWID;
INSERT INTO playlist_entries SELECT p.playlist_id, p.position, t.source_id, t.remote_id
    FROM playlist_tracks p JOIN tracks t ON t.id = p.track_id WHERE p.playlist_id IN (SELECT id FROM masters);
CREATE INDEX playlist_entries_source ON playlist_entries (source_id);
CREATE TABLE playlist_versions (
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    remote_id TEXT NOT NULL,
    -- NULL once the playlist was removed in Kokum.
    playlist_id INTEGER REFERENCES masters(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    -- A JSON list of the source's ids.
    tracks TEXT NOT NULL,
    read_only INTEGER NOT NULL DEFAULT 0,
    -- 1: only in Kokum. 2: also on the server, as soon as it can be told.
    removed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (source_id, remote_id)
) WITHOUT ROWID;
CREATE UNIQUE INDEX playlist_versions_playlist ON playlist_versions (playlist_id, source_id);
INSERT INTO playlist_versions (source_id, remote_id, playlist_id, name, tracks, removed)
    SELECT source_id, remote_id, iif(hidden, NULL, id), name,
        (SELECT json_group_array(t.remote_id ORDER BY p.position) FROM playlist_tracks p
         JOIN tracks t ON t.id = p.track_id WHERE p.playlist_id = playlists.id), hidden
    FROM playlists WHERE source_id IS NOT NULL;
DELETE FROM pictures WHERE id IN (SELECT picture FROM playlists WHERE hidden);
DROP TABLE playlist_tracks;
DROP TABLE playlists;
ALTER TABLE masters RENAME TO playlists;
CREATE TRIGGER playlists_picture AFTER UPDATE OF picture ON playlists WHEN old.picture IS NOT new.picture
BEGIN DELETE FROM pictures WHERE id = old.picture; END;
CREATE TRIGGER playlists_delete AFTER DELETE ON playlists
BEGIN DELETE FROM pictures WHERE id = old.picture; END;
ALTER TABLE sources ADD COLUMN playlist_sync TEXT NOT NULL DEFAULT 'both';
ALTER TABLE sources ADD COLUMN playlists_synced_at INTEGER;
ALTER TABLE sources ADD COLUMN playlists_error TEXT;
PRAGMA user_version = 6;
";

/// Added in version 7. Texts are kept as the source gives them; lists have one entry per line.
const TRAITS: &str = "
ALTER TABLE tracks ADD COLUMN genres TEXT NOT NULL DEFAULT '';
ALTER TABLE tracks ADD COLUMN moods TEXT NOT NULL DEFAULT '';
ALTER TABLE tracks ADD COLUMN language TEXT NOT NULL DEFAULT '';
ALTER TABLE tracks ADD COLUMN isrc TEXT NOT NULL DEFAULT '';
ALTER TABLE tracks ADD COLUMN tempo REAL;
ALTER TABLE tracks ADD COLUMN gain REAL;
ALTER TABLE tracks ADD COLUMN released INTEGER;
-- Reads files again, which may have these tags.
UPDATE tracks SET version = NULL;
PRAGMA user_version = 7;
";

/// Added in version 8: the history, which begins empty. Earlier plays are only in the tracks' counts.
const PLAYS: &str = "
CREATE TABLE plays (
    -- Never used again, so that a late answer about a deleted play isn't taken for a new one.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- By the source's own ids, so that a track the library misses for a while keeps its history.
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    remote_id TEXT NOT NULL,
    -- When it counted as played, in Unix seconds.
    played_at INTEGER NOT NULL,
    -- 1 once the source's server knows of it, or no longer has the track. Not every source has one.
    reported INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX plays_track ON plays (source_id, remote_id);
CREATE INDEX plays_played ON plays (played_at);
PRAGMA user_version = 8;
";

/// Added in version 9: playlists that are made of rules, which are JSON.
const SMART: &str = "
CREATE TABLE smart_playlists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    rules TEXT NOT NULL,
    picture INTEGER
);
CREATE TRIGGER smart_playlists_picture AFTER UPDATE OF picture ON smart_playlists
WHEN old.picture IS NOT new.picture BEGIN DELETE FROM pictures WHERE id = old.picture; END;
CREATE TRIGGER smart_playlists_delete AFTER DELETE ON smart_playlists
BEGIN DELETE FROM pictures WHERE id = old.picture; END;
PRAGMA user_version = 9;
";

/// Added in version 10: what the user keeps offline, and the copies of it.
const OFFLINE: &str = "
-- Each row is a track, an album or a playlist. The first ones are copied first.
CREATE TABLE offline_wants (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- By the source's own id, so that a track the library misses for a while stays marked.
    source_id INTEGER REFERENCES sources(id) ON DELETE CASCADE,
    remote_id TEXT,
    album TEXT,
    album_artist TEXT,
    playlist_id INTEGER UNIQUE REFERENCES playlists(id) ON DELETE CASCADE,
    UNIQUE (source_id, remote_id),
    UNIQUE (album, album_artist)
);
-- Only complete ones. Their files are named after the source and its id for the track.
CREATE TABLE offline_files (
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    remote_id TEXT NOT NULL,
    size INTEGER NOT NULL,
    -- That of the track when it was copied, if its source has versions.
    version TEXT,
    PRIMARY KEY (source_id, remote_id)
) WITHOUT ROWID;
PRAGMA user_version = 10;
";

/// Added in version 11: how much later the lyrics of a track begin than they say.
const OFFSETS: &str = "
CREATE TABLE lyrics_offsets (
    -- By the source's own id, like what is kept offline.
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    remote_id TEXT NOT NULL,
    ms INTEGER NOT NULL,
    PRIMARY KEY (source_id, remote_id)
) WITHOUT ROWID;
PRAGMA user_version = 11;
";

/// Added in version 12: when the first and the last line of the lyrics began that an offset is for.
const SPANS: &str = "
ALTER TABLE lyrics_offsets ADD COLUMN first_ms INTEGER;
ALTER TABLE lyrics_offsets ADD COLUMN last_ms INTEGER;
PRAGMA user_version = 12;
";
