-- A library as version 0.1.0 of Kokum made it (user_version 1). Never change this file: such libraries exist.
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
PRAGMA user_version = 1;

INSERT INTO sources (id, kind, name, settings, scan, synced_at) VALUES
    (1, 'local-folder', 'Music', '{"path":"/music"}', 3, 1700000000),
    (2, 'navidrome', 'Server', '{"url":"http://server.test"}', 5, 1700000001);
INSERT INTO tracks (id, source_id, remote_id, title, artist, album, album_artist, genre, year, track_no, disc_no,
                    duration_ms, added_at, artwork_id, favorite, version, scan, play_count, played_at) VALUES
    (1, 1, 'a/one.flac', 'One', 'Ann', 'First', 'Ann', 'Pop', 1999, 1, 1, 61000, 10, 'a/cover.jpg', 1, 'v', 3, 7, 1600000000),
    (2, 1, 'a/two.flac', 'Two', 'Ann, Bob', 'First', 'Ann', 'Pop', 1999, 2, 1, 62000, 11, NULL, 0, 'v', 3, 0, NULL),
    (3, 2, 's1', 'Three', 'Cleo', 'Second', 'Cleo', 'Jazz', NULL, NULL, NULL, 63000, 12, 'al-1', 1, NULL, 5, 2, 1600000001),
    (4, 2, 's2', 'Four', 'Bob', '', 'Bob', '', NULL, NULL, NULL, 64000, 13, NULL, 0, NULL, 5, 0, NULL);
INSERT INTO playlists (id, source_id, remote_id, name) VALUES (1, NULL, NULL, 'Mine'), (2, 2, 'p1', 'From the server');
INSERT INTO playlist_tracks (playlist_id, position, track_id) VALUES (1, 0, 3), (1, 1, 1), (2, 0, 4), (2, 1, 3);
