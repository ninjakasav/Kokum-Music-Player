//! What the user corrected about the times of lyrics.

use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::Db;
use crate::Result;
use crate::lyrics::{Offset, Span};

impl Db {
    /// How many milliseconds later than written a track's lyrics begin; earlier if it is negative. Lyrics
    /// with other times than the offset was made for are new ones, so it is forgotten.
    pub fn lyrics_offset(&self, track: i64, span: Span) -> Result<i64> {
        let mut query = self.conn.prepare_cached(
            "SELECT o.ms, o.first_ms, o.last_ms
             FROM lyrics_offsets o JOIN tracks t USING (source_id, remote_id) WHERE t.id = ?",
        )?;
        let saved = query.query_row([track], |r| {
            let (first, last): (Option<i64>, Option<i64>) = (r.get(1)?, r.get(2)?);
            let made_for =
                first.zip(last).map(|(first, last)| Span { first: first as u64, last: last as u64 });
            Ok((r.get(0)?, made_for))
        });
        match saved.optional()? {
            None => Ok(0),
            Some((ms, Some(made_for))) if made_for == span => Ok(ms),
            Some((_, Some(_))) => {
                log::info!("the lyrics of track {track} have changed, so their offset is reset");
                self.set_lyrics_offset(track, 0, span)?;
                Ok(0)
            }
            // From before the times were kept.
            Some((ms, None)) => {
                self.set_lyrics_offset(track, ms, span)?;
                Ok(ms)
            }
        }
    }

    pub fn set_lyrics_offset(&self, track: i64, ms: i64, span: Span) -> Result<()> {
        if ms == 0 {
            self.conn.execute(
                "DELETE FROM lyrics_offsets
                 WHERE (source_id, remote_id) = (SELECT source_id, remote_id FROM tracks WHERE id = ?)",
                [track],
            )?;
        } else {
            self.conn.execute(
                "INSERT OR REPLACE INTO lyrics_offsets (source_id, remote_id, ms, first_ms, last_ms)
                 SELECT source_id, remote_id, ?, ?, ? FROM tracks WHERE id = ?",
                params![ms, span.first as i64, span.last as i64, track],
            )?;
        }
        Ok(())
    }

    /// Of the tracks that are in the library now.
    pub fn lyrics_offsets(&self) -> Result<Vec<Offset>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT o.ms AS offset_ms, o.first_ms, o.last_ms, t.*, s.name AS source, s.kind,
                    s.settings ->> 'path' AS folder
             FROM lyrics_offsets o JOIN tracks t USING (source_id, remote_id)
                 JOIN sources s ON s.id = t.source_id
             ORDER BY s.id, t.album_artist, t.album, t.disc_no, t.track_no, t.title",
        )?;
        let offsets = statement.query_map([], |r| {
            let id: String = r.get("remote_id")?;
            let folder: Option<String> = r.get("folder")?;
            Ok(Offset {
                offset_ms: r.get("offset_ms")?,
                first_line_ms: r.get("first_ms")?,
                last_line_ms: r.get("last_ms")?,
                source: r.get("source")?,
                source_kind: r.get("kind")?,
                path: folder.map(|folder| Path::new(&folder).join(&id)),
                id,
                title: r.get("title")?,
                artist: r.get("artist")?,
                album: r.get("album")?,
                album_artist: r.get("album_artist")?,
                disc: r.get("disc_no")?,
                track: r.get("track_no")?,
                year: r.get("year")?,
                duration_ms: r.get("duration_ms")?,
            })
        })?;
        Ok(offsets.collect::<rusqlite::Result<_>>()?)
    }
}
