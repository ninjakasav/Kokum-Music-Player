//! The artists, which are made from the tracks.

use rusqlite::{OptionalExtension, Params, params};

use super::Db;
use super::credits::{Artist, Choices, Credits, Link};
use super::tracks::{COLUMNS, track};
use crate::{ArtistRule, Error, Group, GroupBy, Result, artists};

/// The preferences for artists' names, which are on unless they say "no".
pub const SPLIT_ARTISTS: &str = "split-artists";
pub const MERGE_ARTISTS: &str = "merge-artists";
/// What the artists were made from.
pub(super) const ARTISTS_STATE: &str = "artists-state";

impl Db {
    /// `filter` is SQL from this file, never user input.
    pub(super) fn artists(&self, filter: &str, params: impl Params) -> Result<Vec<Group>> {
        let sql = format!(
            "SELECT {COLUMNS}, a.name AS artist_name, a.track_count, a.album_count, a.key
             FROM artists a JOIN tracks t ON t.id = a.sample {filter} ORDER BY a.name COLLATE NOCASE, a.key"
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let rows = statement.query_map(params, |r| {
            Ok(Group {
                sample: track(r)?,
                name: r.get("artist_name")?,
                artist: String::new(),
                track_count: r.get("track_count")?,
                album_count: r.get("album_count")?,
                key: r.get("key")?,
                kept: None,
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
        let rules = self.artist_rules()?.into_iter().map(|r| (r.name, r.artist)).collect();
        let choices = Choices { split: on(SPLIT_ARTISTS)?, merge: on(MERGE_ARTISTS)?, rules };
        let credits = self.credits(choices.split)?;
        let state = credits.state(&choices);
        if self.preference(ARTISTS_STATE)?.as_deref() == Some(&state) {
            return Ok(());
        }
        let (artists, links) = credits.artists(&choices);
        self.store_artists(&artists, &links, &state)
    }

    /// With `split`, the lists that a source gives count more than the text.
    fn credits(&self, split: bool) -> Result<Credits> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, album, artist, album_artist, artist_list, album_artist_list FROM tracks ORDER BY id",
        )?;
        let mut rows = statement.query([])?;
        let mut credits = Credits::default();
        while let Some(r) = rows.next()? {
            let (album, artist, album_artist): (_, String, String) = (r.get(1)?, r.get(2)?, r.get(3)?);
            let (list, album_list): (String, String) = (r.get(4)?, r.get(5)?);
            let credit = |text, list: String| if split && !list.is_empty() { list } else { text };
            let by_album = credit(album_artist.clone(), album_list);
            credits.add(r.get(0)?, (album, album_artist), credit(artist, list), by_album);
        }
        Ok(credits)
    }

    fn store_artists(&mut self, artists: &[Artist], links: &[Link], state: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute_batch("DELETE FROM track_artists; DELETE FROM artist_names; DELETE FROM artists;")?;
        {
            let mut link = tx.prepare_cached(
                "INSERT INTO track_artists (artist_id, track_id, credited) VALUES (?, ?, ?)",
            )?;
            for l in links {
                link.execute([l.artist, l.track, l.place])?;
            }
            let mut add = tx.prepare_cached(
                "INSERT INTO artists (id, key, name, track_count, album_count, sample)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )?;
            let mut add_name =
                tx.prepare_cached("INSERT INTO artist_names (artist_id, name) VALUES (?, ?)")?;
            for a in artists {
                add.execute(params![a.id, a.key, a.name, a.tracks, a.albums as i64, a.sample])?;
                for name in &a.names {
                    add_name.execute(params![a.id, name])?;
                }
            }
        }
        tx.execute("INSERT OR REPLACE INTO preferences (key, value) VALUES (?, ?)", [ARTISTS_STATE, state])?;
        tx.commit()?;
        Ok(())
    }
}
