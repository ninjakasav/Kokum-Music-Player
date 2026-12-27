//! Works out the artists from what the tracks say, without the database.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::artists::{self, Names, Splitter};

/// What the user chose.
#[derive(Hash)]
pub struct Choices {
    /// Whether "A, B" are two artists.
    pub split: bool,
    /// Whether spellings that look alike are one artist.
    pub merge: bool,
    /// Which name belongs to which artist, whatever else is true.
    pub rules: Vec<(String, String)>,
}

/// Who all tracks are by. Equal texts and albums are kept once, and tracks have their numbers.
#[derive(Default)]
pub struct Credits {
    texts: Interned<String>,
    albums: Interned<(String, String)>,
    tracks: Vec<Credited>,
}

#[derive(Hash)]
struct Credited {
    id: i64,
    album: Option<usize>,
    own: usize,
    by_album: usize,
}

#[derive(Debug, PartialEq)]
pub struct Artist {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub tracks: u32,
    pub albums: usize,
    /// The track that gives the picture.
    pub sample: i64,
    /// Every spelling.
    pub names: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Link {
    pub artist: i64,
    pub track: i64,
    /// The place in the track's credit, from 1; 0 when only the album names the artist.
    pub place: i64,
}

impl Credits {
    /// `album` is its name and artist; without a name the track is on none.
    pub fn add(&mut self, id: i64, album: (String, String), own: String, by_album: String) {
        let album = (!album.0.is_empty()).then(|| self.albums.add(album));
        let (own, by_album) = (self.texts.add(own), self.texts.add(by_album));
        self.tracks.push(Credited { id, album, own, by_album });
    }

    /// Differs when the artists may differ.
    pub fn state(&self, choices: &Choices) -> String {
        let mut state = DefaultHasher::new();
        (choices, &self.texts.values, &self.albums.values, &self.tracks).hash(&mut state);
        format!("{}-{}", artists::RULES, state.finish())
    }

    pub fn artists(&self, choices: &Choices) -> (Vec<Artist>, Vec<Link>) {
        let mut uses = vec![0u32; self.texts.values.len()];
        self.tracks.iter().flat_map(|t| [t.own, t.by_album]).for_each(|credit| uses[credit] += 1);
        let names = self.names(choices.split, &uses);

        // The artists in each credit, and how often each has which name.
        let rules: HashMap<String, String> = choices.rules.iter().cloned().collect();
        let resolver = Names::new(choices.merge, &rules, names.iter().flatten().map(String::as_str));
        let mut keys: Interned<String> = Interned::default();
        let mut spellings: Vec<HashMap<&str, u32>> = Vec::new();
        let mut credited: Vec<Vec<usize>> = Vec::with_capacity(names.len());
        for (names, uses) in names.iter().zip(&uses) {
            let artists = names.iter().map(|name| {
                let artist = keys.add(resolver.key(name));
                spellings.resize_with(keys.values.len(), HashMap::new);
                *spellings[artist].entry(name).or_default() += uses;
                artist
            });
            credited.push(artists.collect());
        }

        let (links, stats) = self.links(&credited, keys.values.len());
        // Whatever the user merged something into gives its name.
        let chosen: HashSet<&str> = rules.values().map(String::as_str).collect();
        let artists = keys.values.into_iter().zip(spellings).zip(stats).enumerate();
        let artists = artists.filter_map(|(id, ((key, spellings), stats))| {
            let (name, _) = spellings
                .iter()
                .max_by_key(|&(name, uses)| (chosen.contains(name), uses, std::cmp::Reverse(name)))?;
            Some(Artist {
                id: id as i64,
                key,
                name: (*name).to_owned(),
                tracks: stats.tracks,
                albums: stats.albums.len(),
                sample: stats.sample?.0,
                names: spellings.keys().map(|&name| name.to_owned()).collect(),
            })
        });
        (artists.collect(), links)
    }

    /// The names in each credit.
    fn names(&self, split: bool, uses: &[u32]) -> Vec<Vec<String>> {
        let texts = &self.texts.values;
        if split {
            let splitter = Splitter::new(texts.iter().map(String::as_str).zip(uses.iter().copied()));
            texts.iter().map(|text| splitter.split(text)).collect()
        } else {
            texts.iter().map(|text| Vec::from_iter((!text.is_empty()).then(|| text.clone()))).collect()
        }
    }

    /// Which artist is on which track. `credited` has the artists in each credit.
    fn links(&self, credited: &[Vec<usize>], artists: usize) -> (Vec<Link>, Vec<Stats>) {
        let mut stats: Vec<Stats> = (0..artists).map(|_| Stats::default()).collect();
        let mut links = Vec::new();
        for track in &self.tracks {
            let first = links.len();
            for (credit, is_own) in [(track.own, true), (track.by_album, false)] {
                for (place, &artist) in credited[credit].iter().enumerate() {
                    // The first place counts.
                    if links[first..].iter().any(|l: &Link| l.artist == artist as i64) {
                        continue;
                    }
                    let place = if is_own { place as i64 + 1 } else { 0 };
                    links.push(Link { artist: artist as i64, track: track.id, place });
                    stats[artist].count(track, is_own);
                }
            }
        }
        (links, stats)
    }
}

/// What the list of artists shows about one.
#[derive(Default)]
struct Stats {
    tracks: u32,
    albums: HashSet<usize>,
    /// A track, and whether it credits the artist itself.
    sample: Option<(i64, bool)>,
}

impl Stats {
    fn count(&mut self, track: &Credited, is_own: bool) {
        self.albums.extend(track.album);
        self.tracks += u32::from(is_own);
        // A track of their own has the better picture.
        if self.sample.is_none_or(|(_, sample_is_own)| is_own && !sample_is_own) {
            self.sample = Some((track.id, is_own));
        }
    }
}

/// Numbers equal values once.
struct Interned<T> {
    values: Vec<T>,
    places: HashMap<T, usize>,
}

impl<T> Default for Interned<T> {
    fn default() -> Self {
        Self { values: Vec::new(), places: HashMap::new() }
    }
}

impl<T: Clone + Eq + Hash> Interned<T> {
    fn add(&mut self, value: T) -> usize {
        if let Some(&place) = self.places.get(&value) {
            return place;
        }
        self.values.push(value.clone());
        self.places.insert(value, self.values.len() - 1);
        self.values.len() - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credits(tracks: &[(i64, &str, &str, &str)]) -> Credits {
        let mut credits = Credits::default();
        for &(id, album, own, by_album) in tracks {
            credits.add(id, (album.into(), by_album.into()), own.into(), by_album.into());
        }
        credits
    }

    fn choices(split: bool, merge: bool, rules: &[(&str, &str)]) -> Choices {
        let rules = rules.iter().map(|(name, artist)| (name.to_string(), artist.to_string())).collect();
        Choices { split, merge, rules }
    }

    /// Name, tracks, albums and sample.
    fn shown(artists: &[Artist]) -> Vec<(&str, u32, usize, i64)> {
        artists.iter().map(|a| (a.name.as_str(), a.tracks, a.albums, a.sample)).collect()
    }

    #[test]
    fn counts_tracks_and_albums_and_prefers_an_own_track() {
        // Bob only has the album of the first track, and a track of his own later.
        let credits = credits(&[(1, "X", "Ann", "Bob"), (2, "X", "Ann", "Bob"), (3, "", "Bob", "Bob")]);
        let (artists, links) = credits.artists(&choices(true, true, &[]));
        assert_eq!(shown(&artists), [("Ann", 2, 1, 1), ("Bob", 1, 1, 3)]);
        let links: Vec<_> = links.iter().map(|l| (l.artist, l.track, l.place)).collect();
        assert_eq!(links, [(0, 1, 1), (1, 1, 0), (0, 2, 1), (1, 2, 0), (1, 3, 1)]);
    }

    #[test]
    fn an_artist_is_on_a_track_once() {
        let credits = credits(&[(1, "X", "Ann\nBob\nAnn", "Ann")]);
        let (artists, links) = credits.artists(&choices(true, true, &[]));
        assert_eq!(shown(&artists), [("Ann", 1, 1, 1), ("Bob", 1, 1, 1)]);
        assert_eq!(links.iter().map(|l| l.place).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn choices_decide_what_is_one_artist() {
        let credits = credits(&[
            (1, "", "Ann, Bob", ""),
            (2, "", "Ann", ""),
            (3, "", "Bob", ""),
            (4, "", "Robert", ""),
        ]);
        let count = |choices: &Choices| credits.artists(choices).0.len();
        assert_eq!(count(&choices(true, true, &[])), 3);
        assert_eq!(count(&choices(false, true, &[])), 4);
        let ruled = choices(true, true, &[("Bob", "Robert")]);
        let (artists, _) = credits.artists(&ruled);
        assert_eq!(shown(&artists), [("Ann", 2, 0, 1), ("Robert", 3, 0, 1)]);
        let mut names = artists[1].names.clone();
        names.sort();
        assert_eq!(names, ["Bob", "Robert"]);
    }

    #[test]
    fn the_state_tells_whether_anything_changed() {
        let tracks = [(1, "X", "Ann", "Ann"), (2, "X", "Bob", "Ann")];
        let state = |c: &Choices| credits(&tracks).state(c);
        let before = state(&choices(true, true, &[]));
        assert_eq!(before, state(&choices(true, true, &[])));
        assert_ne!(before, state(&choices(true, false, &[])));
        assert_ne!(before, state(&choices(true, true, &[("Bob", "Ann")])));
        assert_ne!(before, credits(&tracks[..1]).state(&choices(true, true, &[])));
    }
}
