//! When each track was played. The tracks themselves only keep how often, and the last time.

use rusqlite::OptionalExtension;

use super::Db;
use crate::Result;

/// One in the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Play {
    pub id: i64,
    pub remote_id: String,
    /// In Unix seconds.
    pub at: i64,
}

impl Db {
    /// Adds a play to the track's count and to the history. Returns its id there, or `None` for what
    /// isn't in the library, such as a radio station.
    pub fn record_play(&mut self, track: i64, now: i64) -> Result<Option<i64>> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE tracks SET play_count = play_count + 1, played_at = ? WHERE id = ?",
            [now, track],
        )?;
        let play = tx
            .query_row(
                "INSERT INTO plays (source_id, remote_id, played_at)
                 SELECT source_id, remote_id, ? FROM tracks WHERE id = ? RETURNING id",
                [now, track],
                |r| r.get(0),
            )
            .optional()?;
        tx.commit()?;
        Ok(play)
    }

    /// The oldest play after this one that the source's server hasn't heard of.
    pub fn missed_play(&self, source: i64, after: i64) -> Result<Option<Play>> {
        let play = self.conn.query_row(
            "SELECT id, remote_id, played_at FROM plays
             WHERE source_id = ? AND id > ? AND reported = 0 ORDER BY id LIMIT 1",
            [source, after],
            |r| Ok(Play { id: r.get(0)?, remote_id: r.get(1)?, at: r.get(2)? }),
        );
        Ok(play.optional()?)
    }

    /// There is nothing left to tell the server about this play.
    pub fn play_reported(&self, play: i64) -> Result<()> {
        self.conn.execute("UPDATE plays SET reported = 1 WHERE id = ?", [play])?;
        Ok(())
    }

    /// How many plays the history has.
    pub fn history_len(&self) -> Result<u32> {
        Ok(self.conn.query_row("SELECT count(*) FROM plays", [], |r| r.get(0))?)
    }

    /// Forgets when tracks were played. Their counts and last times stay.
    pub fn delete_history(&self) -> Result<()> {
        self.conn.execute("DELETE FROM plays", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ScanItem, Settings};
    use crate::{Track, TrackQuery};

    /// A source with these tracks, by their ids there.
    fn source(db: &mut Db, tracks: &[&str]) -> i64 {
        let id = db.add_source("folder", "Music", &Settings::new()).unwrap();
        scan(db, id, tracks);
        id
    }

    fn scan(db: &mut Db, source: i64, tracks: &[&str]) {
        let scan = db.begin_scan(source).unwrap();
        let item = |id: &&str| Track { remote_id: (*id).into(), title: (*id).into(), ..Track::default() };
        let items: Vec<_> = tracks.iter().map(|t| ScanItem::Track(Box::new(item(t)))).collect();
        db.store(source, scan, &items).unwrap();
        db.remove_unseen(source, scan).unwrap();
    }

    fn track(db: &Db, title: &str) -> (i64, u32) {
        let tracks = db.tracks(&TrackQuery::All, None).unwrap();
        let track = tracks.into_iter().find(|t| t.title == title).unwrap();
        (track.id, track.play_count)
    }

    /// The track, the time and whether the server knows.
    fn plays(db: &Db) -> Vec<(String, i64, bool)> {
        let mut plays =
            db.conn.prepare("SELECT remote_id, played_at, reported FROM plays ORDER BY id").unwrap();
        let rows = plays.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn a_play_is_counted_and_remembered() {
        let mut db = Db::in_memory().unwrap();
        source(&mut db, &["one", "two"]);
        let (one, two) = (track(&db, "one").0, track(&db, "two").0);
        let first = db.record_play(one, 100).unwrap().unwrap();
        db.record_play(two, 200).unwrap();
        db.record_play(one, 300).unwrap();
        db.play_reported(first).unwrap();
        let expected = [("one".into(), 100, true), ("two".into(), 200, false), ("one".into(), 300, false)];
        assert_eq!(plays(&db), expected);
        assert_eq!((track(&db, "one").1, db.history_len().unwrap()), (2, 3));
    }

    #[test]
    fn missed_plays_come_oldest_first_and_by_source() {
        let mut db = Db::in_memory().unwrap();
        let (first, second) = (source(&mut db, &["one", "two"]), source(&mut db, &["three"]));
        let [a, b, c, d] = ["one", "three", "two", "one"].map(|title| {
            let id = track(&db, title).0;
            db.record_play(id, 100).unwrap().unwrap()
        });
        db.play_reported(a).unwrap();
        let missed = |source, after| db.missed_play(source, after).unwrap().map(|p| p.id);
        assert_eq!([missed(first, 0), missed(first, c), missed(first, d)], [Some(c), Some(d), None]);
        assert_eq!([missed(second, 0), missed(second, b)], [Some(b), None]);
    }

    #[test]
    fn a_play_that_cant_be_remembered_isnt_counted() {
        let mut db = Db::in_memory().unwrap();
        source(&mut db, &["one"]);
        let one = track(&db, "one").0;
        db.conn.execute_batch("DROP TABLE plays").unwrap();
        assert!(db.record_play(one, 100).is_err());
        assert_eq!(track(&db, "one").1, 0);
    }

    #[test]
    fn radio_and_unknown_tracks_arent_remembered() {
        let mut db = Db::in_memory().unwrap();
        let station = db.add_station("Coast FM", "https://coast.example/live").unwrap();
        // Stations play as tracks with negative ids.
        assert_eq!(db.record_play(-station, 100).unwrap(), None);
        assert_eq!(db.record_play(77, 100).unwrap(), None);
        assert_eq!(db.history_len().unwrap(), 0);
    }

    #[test]
    fn the_history_outlives_a_track_but_not_its_source() {
        let mut db = Db::in_memory().unwrap();
        let gone = source(&mut db, &["one"]);
        source(&mut db, &["two"]);
        for title in ["one", "two"] {
            let id = track(&db, title).0;
            db.record_play(id, 100).unwrap();
        }
        scan(&mut db, gone, &[]);
        assert_eq!(db.history_len().unwrap(), 2);
        db.remove_source(gone).unwrap();
        assert_eq!(plays(&db), [("two".into(), 100, false)]);
    }

    #[test]
    fn deleting_the_history_keeps_the_counts() {
        let mut db = Db::in_memory().unwrap();
        source(&mut db, &["one"]);
        let one = track(&db, "one").0;
        let deleted = db.record_play(one, 100).unwrap().unwrap();
        db.delete_history().unwrap();
        assert_eq!((track(&db, "one").1, db.history_len().unwrap()), (1, 0));
        assert_eq!(db.tracks(&TrackQuery::RecentlyPlayed, None).unwrap().len(), 1);
        // The server's answer about the deleted play is late.
        db.record_play(one, 200).unwrap();
        db.play_reported(deleted).unwrap();
        assert_eq!(plays(&db), [("one".into(), 200, false)]);
    }
}
