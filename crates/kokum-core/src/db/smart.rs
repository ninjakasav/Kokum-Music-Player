//! Smart playlists, and which tracks are in them now.

use std::collections::HashMap;

use rusqlite::params;

use super::Db;
use super::playlists::covers;
use crate::facts::{Facts, Song, facts, language_name};
use crate::smart::{Rules, SmartEntry, SmartPlaylist, shuffle};
use crate::{Error, LibraryTrack, Result};

/// Tracks among which there are covers of different albums.
const FOR_COVERS: usize = 100;

/// All that rules ask for.
struct Known {
    songs: Vec<Song>,
    facts: Vec<Facts>,
    artists: HashMap<i64, String>,
}

impl Db {
    pub fn smart_playlists(&self) -> Result<Vec<SmartPlaylist>> {
        let sql = "SELECT id, name, rules, picture FROM smart_playlists ORDER BY id";
        let mut statement = self.conn.prepare_cached(sql)?;
        let rows = statement.query_map([], |r| {
            let rules: String = r.get(2)?;
            Ok(SmartPlaylist {
                id: r.get(0)?,
                name: r.get(1)?,
                rules: Rules::read(&rules),
                picture: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A new one without an `id`.
    pub fn save_smart_playlist(&self, id: Option<i64>, name: &str, rules: &Rules) -> Result<i64> {
        let rules = serde_json::to_string(rules)?;
        let Some(id) = id else {
            self.conn.execute("INSERT INTO smart_playlists (name, rules) VALUES (?, ?)", [name, &rules])?;
            return Ok(self.conn.last_insert_rowid());
        };
        let sql = "UPDATE smart_playlists SET name = ?2, rules = ?3 WHERE id = ?1";
        match self.conn.execute(sql, params![id, name, rules])? {
            0 => Err(Error::NotFound("smart playlist")),
            _ => Ok(id),
        }
    }

    pub fn remove_smart_playlist(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM smart_playlists WHERE id = ?", [id])?;
        Ok(())
    }

    /// All of them with what is in them.
    pub fn smart_entries(&self, now: i64) -> Result<Vec<SmartEntry>> {
        let playlists = self.smart_playlists()?;
        if playlists.is_empty() {
            return Ok(Vec::new());
        }
        let known = self.known()?;
        let entry = |playlist: SmartPlaylist| {
            let rules = playlist.rules.as_ref();
            let ids = rules.map_or(Ok(Vec::new()), |rules| self.belonging(&known, rules, now))?;
            let covers = match playlist.picture {
                Some(picture) => vec![crate::radio::picture(picture)],
                None => covers(self.tracks_in_order(&ids[..ids.len().min(FOR_COVERS)])?, 3),
            };
            Ok(SmartEntry { playlist, track_count: ids.len(), covers })
        };
        playlists.into_iter().map(entry).collect()
    }

    /// The tracks that these rules ask for, in their order.
    pub fn smart_tracks(&self, rules: &Rules, now: i64) -> Result<Vec<LibraryTrack>> {
        self.tracks_in_order(&self.belonging(&self.known()?, rules, now)?)
    }

    /// How many tracks these rules ask for.
    pub fn count_smart(&self, rules: &Rules, now: i64) -> Result<usize> {
        Ok(self.belonging(&self.known()?, rules, now)?.len())
    }

    /// The codes and names of the languages in the library, by name.
    pub fn languages(&self) -> Result<Vec<(String, String)>> {
        let mut codes: Vec<_> = facts(&self.songs()?).into_iter().filter_map(|f| f.language).collect();
        codes.sort_unstable();
        codes.dedup();
        let mut languages: Vec<_> = codes.into_iter().map(|c| (c.to_owned(), language_name(c))).collect();
        languages.sort_by(|a, b| a.1.cmp(&b.1));
        Ok(languages)
    }

    pub(super) fn tracks_of_smart(&self, id: i64) -> Result<Vec<LibraryTrack>> {
        let playlist = self.smart_playlists()?.into_iter().find(|p| p.id == id);
        let rules = playlist.ok_or(Error::NotFound("smart playlist"))?.rules;
        rules.map_or(Ok(Vec::new()), |rules| self.smart_tracks(&rules, crate::now()))
    }

    fn known(&self) -> Result<Known> {
        let songs = self.songs()?;
        let mut statement = self.conn.prepare_cached("SELECT id, name FROM artists")?;
        let artists = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(Known { facts: facts(&songs), songs, artists: artists.collect::<Result<_, _>>()? })
    }

    fn belonging(&self, known: &Known, rules: &Rules, now: i64) -> Result<Vec<i64>> {
        let songs = known.songs.iter().zip(&known.facts);
        let found = songs.filter(|(song, facts)| rules.matches(song, facts, &known.artists, now));
        let mut ids: Vec<i64> = found.map(|(song, _)| song.id).collect();
        match rules.sort.of_tracks() {
            Some(by) => {
                let places = self.places(by, rules.descending)?;
                ids.sort_by_key(|id| places.get(id).copied().unwrap_or(usize::MAX));
            }
            None => shuffle(&mut ids, now),
        }
        ids.truncate(rules.limit.map_or(usize::MAX, |limit| limit as usize));
        Ok(ids)
    }
}
