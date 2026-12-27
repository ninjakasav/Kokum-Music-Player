//! What the index knows about every song, for Autoplay and smart playlists.

use std::collections::HashMap;

use super::Db;
use crate::facts::Song;
use crate::{Result, Traits};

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
                    tempo, gain, released, source_id, added_at, artist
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
                source_id: r.get(15)?,
                added_at: r.get(16)?,
                credit: r.get(17)?,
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
