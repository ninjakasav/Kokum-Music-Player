//! One search for artists, albums, playlists, stations and tracks.

use std::cmp::Reverse;
use std::collections::HashMap;

use rusqlite::Row;

use super::Db;
use crate::find::{Finder, Fit, Found};
use crate::{Group, LibraryTrack, Result, TrackQuery};

/// The most of one kind.
const TRACKS: usize = 10;
const OTHERS: usize = 5;

impl Db {
    /// The best of every kind, and the kind with the best one first.
    pub fn find(&self, typed: &str) -> Result<Vec<Found>> {
        if typed.trim().is_empty() {
            return Ok(Vec::new());
        }
        let finder = Finder::new(typed);
        let mut found = Vec::new();
        let mut add = |(fit, kind): (Option<Fit>, Found)| found.extend(fit.map(|fit| (fit, kind)));
        add(self.find_artists(&finder)?);
        add(self.find_albums(&finder)?);
        let (fit, playlists) = best(self.playlists()?, OTHERS, |p| finder.fit(&p.name));
        let playlists = playlists.into_iter().map(|p| self.with_covers(p)).collect::<Result<_>>()?;
        add((fit, Found::Playlists(playlists)));
        let (fit, smart) = best(self.smart_playlists()?, OTHERS, |p| finder.fit(&p.name));
        add((fit, Found::Smart(smart)));
        let (fit, stations) = best(self.stations()?, OTHERS, |s| finder.fit(&s.name));
        add((fit, Found::Stations(stations)));
        add(self.find_tracks(&finder, typed)?);
        found.sort_by_key(|(fit, _)| *fit);
        Ok(found.into_iter().map(|(_, kind)| kind).collect())
    }

    /// By every spelling; of those that fit equally well, the ones with the most tracks.
    fn find_artists(&self, finder: &Finder) -> Result<(Option<Fit>, Found)> {
        let sql =
            "SELECT a.key, a.track_count, n.name FROM artists a JOIN artist_names n ON n.artist_id = a.id
                   UNION SELECT key, track_count, name FROM artists";
        let mut statement = self.conn.prepare_cached(sql)?;
        let mut rows = statement.query([])?;
        let mut artists: HashMap<String, (Fit, Reverse<u32>)> = HashMap::new();
        while let Some(row) = rows.next()? {
            let Some(fit) = finder.fit(&row.get::<_, String>(2)?) else { continue };
            let artist = artists.entry(row.get(0)?).or_insert((fit, Reverse(row.get(1)?)));
            artist.0 = artist.0.min(fit);
        }
        let mut artists: Vec<_> = artists.into_iter().map(|(key, order)| (order, key)).collect();
        artists.sort();
        artists.truncate(OTHERS);
        let fit = artists.first().map(|((fit, _), _)| *fit);
        let groups = artists.iter().map(|(_, key)| self.artists("WHERE a.key = ?1", [key]));
        Ok((fit, Found::Artists(flat(groups)?)))
    }

    fn find_albums(&self, finder: &Finder) -> Result<(Option<Fit>, Found)> {
        let sql = "SELECT DISTINCT album, album_artist FROM tracks WHERE album <> ''
                   ORDER BY album COLLATE NOCASE, album_artist";
        let album = |r: &Row| Ok((r.get(0)?, r.get(1)?));
        let albums: Vec<(String, String)> =
            self.conn.prepare_cached(sql)?.query_map([], album)?.collect::<Result<_, _>>()?;
        let (fit, albums) = best(albums, OTHERS, |(name, _)| finder.fit(name));
        let filter = "AND t.album = ?1 AND t.album_artist = ?2";
        let groups = albums.iter().map(|(name, artist)| {
            self.list_groups("t.album", "t.album_artist", filter, None, [name, artist])
        });
        Ok((fit, Found::Albums(flat(groups)?)))
    }

    /// By title, those that were played most first; then by artist, album and genre.
    fn find_tracks(&self, finder: &Finder, typed: &str) -> Result<(Option<Fit>, Found)> {
        let sql = "SELECT id, title FROM tracks ORDER BY play_count DESC, title COLLATE NOCASE, id";
        let mut statement = self.conn.prepare_cached(sql)?;
        let mut rows = statement.query([])?;
        let mut titles: Vec<(Fit, i64)> = Vec::new();
        while let Some(row) = rows.next()? {
            if let Some(fit) = finder.fit(&row.get::<_, String>(1)?) {
                titles.push((fit, row.get(0)?));
            }
        }
        titles.sort_by_key(|(fit, _)| *fit);
        titles.truncate(TRACKS);
        let ids: Vec<_> = titles.iter().map(|(_, id)| *id).collect();
        let mut tracks: Vec<LibraryTrack> = self.tracks_by_id(&ids)?.into_iter().flatten().collect();
        if tracks.len() < TRACKS {
            // Some of them may be there already.
            let others = self.tracks(&TrackQuery::Search(typed.into()), Some(2 * TRACKS as u32))?;
            tracks.extend(others.into_iter().filter(|t| !ids.contains(&t.id)));
            tracks.truncate(TRACKS);
        }
        let fit = titles.first().map(|(fit, _)| *fit).or((!tracks.is_empty()).then_some(Fit::Elsewhere));
        Ok((fit, Found::Tracks(tracks)))
    }
}

/// Those that fit best, and how well the first one does. Equal ones keep their order.
fn best<T>(all: Vec<T>, most: usize, fit: impl Fn(&T) -> Option<Fit>) -> (Option<Fit>, Vec<T>) {
    let mut found: Vec<_> = all.into_iter().filter_map(|one| Some((fit(&one)?, one))).collect();
    found.sort_by_key(|(fit, _)| *fit);
    found.truncate(most);
    (found.first().map(|(fit, _)| *fit), found.into_iter().map(|(_, one)| one).collect())
}

fn flat(groups: impl Iterator<Item = Result<Vec<Group>>>) -> Result<Vec<Group>> {
    Ok(groups.collect::<Result<Vec<_>>>()?.into_iter().flatten().collect())
}
