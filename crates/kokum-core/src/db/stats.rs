//! Counts what was heard in a period.

use std::collections::HashMap;

use rusqlite::{Row, params};

use super::Db;
use crate::stats::{Month, Period, Span, Stats, Top};
use crate::{Group, LibraryTrack, Result};

impl Db {
    /// What was heard in a period; without one, this month. The lists have up to `most` rows.
    pub fn stats(&self, period: Option<Period>, now: i64, most: u32) -> Result<Stats> {
        let (this_month, _) = self.day(now)?;
        let period = period.unwrap_or(Period::Month(this_month));
        let first: Option<i64> = self.conn.query_row("SELECT min(played_at) FROM plays", [], |r| r.get(0))?;
        let since = first.map(|at| self.day(at)).transpose()?;

        let limits = self.unix_limits(period)?;
        let gone = self.collect_heard(limits)?;
        let (plays, heard_ms, tracks): (u32, i64, u32) = self.conn.query_row(
            "SELECT ifnull(sum(h.plays), 0), ifnull(sum(h.plays * t.duration_ms), 0), count(*)
             FROM temp.heard h JOIN tracks t ON t.id = h.track",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let artists = self.conn.query_row(
            "SELECT count(DISTINCT c.artist_id) FROM temp.heard h
             JOIN track_artists c ON c.track_id = h.track AND c.credited",
            [],
            |r| r.get(0),
        )?;
        let spans = since.map(|(first, _)| period.spans(first, this_month)).unwrap_or_default();
        Ok(Stats {
            period,
            now: this_month,
            since,
            plays: plays + gone,
            gone,
            heard_ms: heard_ms as u64,
            tracks,
            artists,
            chart: self.chart(spans, limits)?,
            top_artists: self.top_artists(most)?,
            top_albums: self.top_albums(most)?,
            top_tracks: self.top_tracks(most)?,
            top_genres: self.top_genres(most)?,
        })
    }

    /// The day of a time, where this computer is.
    fn day(&self, at: i64) -> Result<(Month, u32)> {
        let part = |r: &Row, i| r.get::<_, i64>(i);
        Ok(self.conn.query_row(
            "SELECT CAST(strftime('%Y', d) AS INTEGER), CAST(strftime('%m', d) AS INTEGER),
                    CAST(strftime('%d', d) AS INTEGER)
             FROM (SELECT datetime(?, 'unixepoch', 'localtime') AS d)",
            [at],
            |r| {
                let month = Month { year: part(r, 0)? as i32, month: part(r, 1)? as u32 };
                Ok((month, part(r, 2)? as u32))
            },
        )?)
    }

    /// From when until when, in Unix seconds.
    fn unix_limits(&self, period: Period) -> Result<Option<(i64, i64)>> {
        let Some((first, end)) = period.limits() else { return Ok(None) };
        let sql = "SELECT unixepoch(?, 'utc'), unixepoch(?, 'utc')";
        Ok(Some(self.conn.query_row(sql, [first, end], |r| Ok((r.get(0)?, r.get(1)?)))?))
    }

    /// Puts how often each track was heard into a table for the other queries. Returns how many plays are
    /// of tracks that the library doesn't have.
    fn collect_heard(&self, limits: Option<(i64, i64)>) -> Result<u32> {
        self.conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS heard (track INTEGER PRIMARY KEY, plays INTEGER NOT NULL);
             DELETE FROM temp.heard;",
        )?;
        let (from, until) = limits.unwrap_or((i64::MIN, i64::MAX));
        if limits.is_none() {
            // They also have the plays that the servers knew before.
            self.conn.execute(
                "INSERT INTO temp.heard SELECT id, play_count FROM tracks WHERE play_count > 0",
                [],
            )?;
        } else {
            self.conn.execute(
                "INSERT INTO temp.heard SELECT t.id, count(*) FROM plays p
                 JOIN tracks t ON t.source_id = p.source_id AND t.remote_id = p.remote_id
                 WHERE p.played_at >= ? AND p.played_at < ? GROUP BY t.id",
                [from, until],
            )?;
        }
        Ok(self.conn.query_row(
            "SELECT count(*) FROM plays p WHERE p.played_at >= ? AND p.played_at < ? AND NOT EXISTS
             (SELECT 1 FROM tracks t WHERE t.source_id = p.source_id AND t.remote_id = p.remote_id)",
            [from, until],
            |r| r.get(0),
        )?)
    }

    fn chart(&self, spans: Vec<Span>, limits: Option<(i64, i64)>) -> Result<Vec<(Span, u32)>> {
        let Some(format) = spans.first().map(|s| s.format()) else { return Ok(Vec::new()) };
        let (from, until) = limits.unwrap_or((i64::MIN, i64::MAX));
        let mut statement = self.conn.prepare_cached(
            "SELECT strftime(?, played_at, 'unixepoch', 'localtime') AS span, count(*) FROM plays
             WHERE played_at >= ? AND played_at < ? GROUP BY span",
        )?;
        let rows = statement.query_map(params![format, from, until], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let plays: HashMap<String, u32> = rows.collect::<Result<_, _>>()?;
        let count = |span: Span| (span, plays.get(&span.to_string()).copied().unwrap_or(0));
        Ok(spans.into_iter().map(count).collect())
    }

    /// Each of a track's artists gets the play.
    fn top_artists(&self, most: u32) -> Result<Top<Group>> {
        let top = self.top(
            "a.key, ''",
            "JOIN track_artists c ON c.track_id = h.track AND c.credited JOIN artists a ON a.id = c.artist_id",
            "GROUP BY a.id",
            most,
        )?;
        let keys: Vec<_> = top.iter().map(|((key, _), _)| key).collect();
        let keys = serde_json::to_string(&keys)?;
        let groups = self.artists("WHERE a.key IN (SELECT value FROM json_each(?1))", [keys])?;
        Ok(in_order(top, groups, |g| (g.key.clone(), String::new())))
    }

    fn top_albums(&self, most: u32) -> Result<Top<Group>> {
        let by = "WHERE t.album <> '' GROUP BY t.album, t.album_artist";
        let top = self.top("t.album, t.album_artist", "", by, most)?;
        let names: Vec<_> = top.iter().map(|(album, _)| album).collect();
        let filter = "AND (t.album, t.album_artist) IN (SELECT value ->> 0, value ->> 1 FROM json_each(?1))";
        let names = serde_json::to_string(&names)?;
        let groups = self.list_groups("t.album", "t.album_artist", filter, None, [names])?;
        Ok(in_order(top, groups, |g| (g.name.clone(), g.artist.clone())))
    }

    fn top_genres(&self, most: u32) -> Result<Top<Group>> {
        let top = self.top("t.genre, ''", "", "WHERE t.genre <> '' GROUP BY t.genre", most)?;
        let names: Vec<_> = top.iter().map(|((name, _), _)| name).collect();
        let filter = "AND t.genre IN (SELECT value FROM json_each(?1))";
        let groups = self.list_groups("t.genre", "''", filter, None, [serde_json::to_string(&names)?])?;
        Ok(in_order(top, groups, |g| (g.name.clone(), String::new())))
    }

    fn top_tracks(&self, most: u32) -> Result<Top<LibraryTrack>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT h.track, h.plays FROM temp.heard h JOIN tracks t ON t.id = h.track
             ORDER BY h.plays DESC, t.played_at DESC, t.id LIMIT ?",
        )?;
        let rows = statement.query_map([most], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let top: Vec<(i64, u32)> = rows.collect::<Result<_, _>>()?;
        let ids: Vec<_> = top.iter().map(|(id, _)| *id).collect();
        let tracks = self.tracks_in_order(&ids)?;
        Ok(tracks.into_iter().zip(top.into_iter().map(|(_, plays)| plays)).collect())
    }

    /// What was heard most, by a pair of texts. Of equals, what was heard longer comes first. All but
    /// `most` is SQL from this file.
    fn top(&self, name: &str, join: &str, group: &str, most: u32) -> Result<Top<(String, String)>> {
        let sql = format!(
            "SELECT {name}, sum(h.plays) AS plays FROM temp.heard h JOIN tracks t ON t.id = h.track {join} {group}
             ORDER BY plays DESC, sum(h.plays * t.duration_ms) DESC, 1, 2 LIMIT ?"
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let rows = statement.query_map([most], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// The groups in the order of `top`, with its plays.
fn in_order(
    top: Top<(String, String)>,
    groups: Vec<Group>,
    name: impl Fn(&Group) -> (String, String),
) -> Top<Group> {
    let mut groups: HashMap<_, _> = groups.into_iter().map(|g| (name(&g), g)).collect();
    top.into_iter().filter_map(|(name, plays)| Some((groups.remove(&name)?, plays))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Track;
    use crate::provider::{ScanItem, Settings};

    /// Tracks with their artists, album, genre and seconds. "gone" isn't there at the end.
    fn library() -> Db {
        let mut db = Db::in_memory().unwrap();
        let source = db.add_source("folder", "Music", &Settings::new()).unwrap();
        let tracks = [
            ("duet", vec!["Ann", "Bob"], "Low", "Pop", 100),
            ("solo", vec!["Ann"], "Low", "Pop", 200),
            ("rock", vec!["Cat"], "High", "Rock", 300),
            ("plain", vec![], "", "", 50),
            ("gone", vec!["Dan"], "Old", "Folk", 100),
        ];
        let mut items: Vec<_> = tracks
            .into_iter()
            .map(|(title, artists, album, genre, seconds)| {
                ScanItem::Track(Box::new(Track {
                    remote_id: title.into(),
                    title: title.into(),
                    artist: artists.join(", "),
                    artists: artists.into_iter().map(Into::into).collect(),
                    album: album.into(),
                    album_artist: if album.is_empty() { "" } else { "Various" }.into(),
                    genre: genre.into(),
                    duration_ms: seconds * 1000,
                    ..Track::default()
                }))
            })
            .collect();
        let scan = db.begin_scan(source).unwrap();
        db.store(source, scan, &items).unwrap();
        for (title, day, times) in [
            ("duet", "2026-12-31 23:59:59", 1),
            ("duet", "2027-01-01 00:00:00", 2),
            ("rock", "2027-01-31 12:00:00", 1),
            ("gone", "2027-01-31 12:00:00", 3),
            ("solo", "2027-02-01 00:00:00", 4),
            ("plain", "2028-05-01 00:00:00", 1),
        ] {
            let sql = "SELECT id, unixepoch(?, 'utc') FROM tracks WHERE title = ?";
            let (id, at) = db.conn.query_row(sql, [day, title], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            for _ in 0..times {
                db.record_play(id, at).unwrap();
            }
        }
        items.pop();
        let scan = db.begin_scan(source).unwrap();
        db.store(source, scan, &items).unwrap();
        db.remove_unseen(source, scan).unwrap();
        db.update_artists().unwrap();
        db
    }

    fn stats(db: &Db, period: Option<Period>) -> Stats {
        let sql = "SELECT unixepoch('2028-05-02 12:00:00', 'utc')";
        db.stats(period, db.conn.query_row(sql, [], |r| r.get(0)).unwrap(), 10).unwrap()
    }

    fn names(top: &Top<Group>) -> Vec<(&str, u32)> {
        top.iter().map(|(g, plays)| (g.name.as_str(), *plays)).collect()
    }

    fn heard(stats: &Stats) -> Vec<(String, u32)> {
        stats.chart.iter().filter(|(_, n)| *n > 0).map(|(span, n)| (span.to_string(), *n)).collect()
    }

    const JANUARY: Month = Month { year: 2027, month: 1 };

    #[test]
    fn a_month_begins_and_ends_at_midnight_here() {
        let stats = stats(&library(), Some(Period::Month(JANUARY)));
        assert_eq!((stats.plays, stats.gone, stats.tracks, stats.artists), (6, 3, 2, 3));
        assert_eq!(stats.heard_ms, 500_000);
        assert_eq!(heard(&stats), [("2027-01-01".into(), 2), ("2027-01-31".into(), 4)]);
        assert_eq!(stats.since, Some((JANUARY.moved(-1), 31)));
    }

    #[test]
    fn a_duet_counts_for_both() {
        let stats = stats(&library(), Some(Period::Month(JANUARY)));
        assert_eq!(names(&stats.top_artists), [("Ann", 2), ("Bob", 2), ("Cat", 1)]);
        // What the album is by isn't who was heard.
        assert_eq!(names(&stats.top_albums), [("Low", 2), ("High", 1)]);
        assert_eq!(stats.top_albums[0].0.artist, "Various");
        assert_eq!(names(&stats.top_genres), [("Pop", 2), ("Rock", 1)]);
        let tracks: Vec<_> = stats.top_tracks.iter().map(|(t, n)| (t.title.as_str(), *n)).collect();
        assert_eq!(tracks, [("duet", 2), ("rock", 1)]);
    }

    #[test]
    fn a_year_has_twelve_bars() {
        let stats = stats(&library(), Some(Period::Year(2027)));
        assert_eq!((stats.plays, stats.chart.len()), (10, 12));
        assert_eq!(heard(&stats), [("2027-01".into(), 6), ("2027-02".into(), 4)]);
        assert_eq!(names(&stats.top_artists)[0], ("Ann", 6));
    }

    #[test]
    fn always_counts_what_the_servers_knew_before() {
        let db = library();
        db.conn.execute("UPDATE tracks SET play_count = 50 WHERE title = 'rock'", []).unwrap();
        let stats = stats(&db, Some(Period::Always));
        assert_eq!((stats.plays, stats.gone), (3 + 4 + 50 + 1 + 3, 3));
        assert_eq!(names(&stats.top_artists)[0], ("Cat", 50));
        // Nobody knows when that was.
        assert_eq!(stats.chart.len(), 18);
        assert_eq!(stats.chart.iter().map(|(_, n)| n).sum::<u32>(), 12);
    }

    #[test]
    fn without_a_period_it_is_this_month_and_lists_are_short() {
        let db = library();
        let now = stats(&db, None);
        assert_eq!(now.period, Period::Month(Month { year: 2028, month: 5 }));
        // It has no artist, album or genre.
        assert_eq!((now.plays, now.artists, now.top_albums.len(), now.top_genres.len()), (1, 0, 0, 0));
        assert_eq!(db.stats(Some(Period::Always), 0, 1).unwrap().top_artists.len(), 1);
    }

    #[test]
    fn nothing_was_heard_yet() {
        let stats = stats(&Db::in_memory().unwrap(), Some(Period::Always));
        assert_eq!((stats.plays, stats.heard_ms, stats.since, stats.chart.len()), (0, 0, None, 0));
    }
}
