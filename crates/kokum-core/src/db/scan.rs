//! Takes over what a scan of a source finds.

use rusqlite::{OptionalExtension, params};

use super::Db;
use crate::provider::{KnownTracks, ScanItem};
use crate::{Error, Result, artists};

/// Adds a track, or updates what the source says about it.
const STORE: &str =
    "INSERT INTO tracks (source_id, remote_id, title, artist, album, album_artist, genre, year,
     track_no, disc_no, duration_ms, added_at, artwork_id, favorite, version, scan,
     play_count, played_at, artist_list, album_artist_list,
     genres, moods, language, isrc, tempo, gain, released)
 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, coalesce(?14, 0), ?15, ?16,
     coalesce(?17, 0), ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27)
 ON CONFLICT (source_id, remote_id) DO UPDATE SET
     title = ?3, artist = ?4, album = ?5, album_artist = ?6, genre = ?7, year = ?8,
     track_no = ?9, disc_no = ?10, duration_ms = ?11, artwork_id = ?13,
     artist_list = ?19, album_artist_list = ?20,
     genres = ?21, moods = ?22, language = ?23, isrc = ?24, tempo = ?25, gain = ?26,
     released = ?27,
     favorite = coalesce(?14, favorite), version = ?15, scan = ?16,
     -- The higher count: a play the server hasn't heard of isn't forgotten.
     play_count = max(play_count, coalesce(?17, 0)),
     played_at = coalesce(max(played_at, ?18), played_at, ?18)";

impl Db {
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
            let mut upsert = tx.prepare_cached(STORE)?;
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
                            artist_list(album_artists),
                            lines(&t.traits.genres),
                            lines(&t.traits.moods),
                            t.traits.language.trim(),
                            t.traits.isrc.trim(),
                            t.traits.tempo.filter(|t| *t > 0.0),
                            t.traits.gain,
                            t.traits.released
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

    pub fn finish_sync(&self, source_id: i64, now: i64, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE sources SET error = ?2, synced_at = iif(?2 IS NULL, ?3, synced_at) WHERE id = ?1",
            params![source_id, error, now],
        )?;
        Ok(())
    }
}

fn artist_list(artists: &[String]) -> String {
    let clean = artists.iter().map(|a| a.split_whitespace().collect::<Vec<_>>().join(" "));
    clean.filter(|a| !a.is_empty()).collect::<Vec<_>>().join(&artists::LISTED.to_string())
}

fn lines(texts: &[String]) -> String {
    texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
}
