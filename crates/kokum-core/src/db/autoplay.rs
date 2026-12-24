//! What Autoplay needs from the index.

use std::collections::HashMap;

use super::Db;
use crate::autoplay::Song;
use crate::{Result, Traits};

/// Added in version 7. Texts are kept as the source gives them; lists have one entry per line.
pub(super) const TRAITS: &str = "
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

impl Db {
    pub(crate) fn songs(&self) -> Result<Vec<Song>> {
        let mut credits: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut statement = self.conn.prepare_cached(
            "SELECT track_id, artist_id FROM track_artists WHERE credited ORDER BY credited",
        )?;
        let mut rows = statement.query([])?;
        while let Some(r) = rows.next()? {
            credits.entry(r.get(0)?).or_default().push(r.get(1)?);
        }
        let mut statement = self.conn.prepare_cached(
            "SELECT id, title, iif(album = '', '', album || char(10) || album_artist), year, duration_ms,
                    favorite, play_count, played_at, iif(genres = '', genre, genres), moods, language, isrc,
                    tempo, gain, released
             FROM tracks ORDER BY id",
        )?;
        let lines = |text: String| text.lines().map(Into::into).collect();
        let songs = statement.query_map([], |r| {
            let id = r.get(0)?;
            Ok(Song {
                id,
                title: r.get(1)?,
                artists: credits.remove(&id).unwrap_or_default(),
                album: r.get(2)?,
                year: r.get(3)?,
                duration_ms: r.get::<_, i64>(4)? as u64,
                favorite: r.get(5)?,
                play_count: r.get(6)?,
                played_at: r.get(7)?,
                traits: Traits {
                    genres: lines(r.get(8)?),
                    moods: lines(r.get(9)?),
                    language: r.get(10)?,
                    isrc: r.get(11)?,
                    tempo: r.get(12)?,
                    gain: r.get(13)?,
                    released: r.get(14)?,
                },
            })
        })?;
        Ok(songs.collect::<Result<_, _>>()?)
    }
}
