//! Finds tracks that go on where a queue ends.
//!
//! Tags differ from library to library, so none of them is needed and none is trusted alone. What
//! an artist's tracks have in common, and whom they work with, says more about a track than its own
//! genre: "Pop" is sung in every language. Whatever isn't known about a track counts neither for nor
//! much against it.

use std::collections::{HashMap, HashSet};

use rand::Rng;

use crate::Traits;
use crate::facts::{Facts, Song, facts};

/// How much each quality counts.
const SCENE: f32 = 3.0;
const TEMPO: f32 = 2.0;
const MOOD: f32 = 2.0;
const ERA: f32 = 2.0;
const LOUDNESS: f32 = 0.7;
/// The mark for a quality that the queue has but the candidate's tags don't tell.
const UNKNOWN: f32 = 0.4;
/// The best tracks, of which some may be too much like the last ones.
const CLOSE: usize = 2000;
/// Tracks to choose from.
const POOL: usize = 40;

/// Regions that share much of their music.
fn scene(region: &'static str) -> &'static str {
    if region == "europe" { "english" } else { region }
}

/// Weights by feature.
type Sparse = HashMap<u32, f32>;

fn unit(mut vector: Sparse) -> Sparse {
    let length = vector.values().map(|v| v * v).sum::<f32>().sqrt();
    if length > 0.0 {
        vector.values_mut().for_each(|v| *v /= length);
    }
    vector
}

fn dot(a: &Sparse, b: &Sparse) -> f32 {
    let (small, large) = if a.len() < b.len() { (a, b) } else { (b, a) };
    small.iter().filter_map(|(k, v)| large.get(k).map(|w| v * w)).sum()
}

fn mean(vectors: impl Iterator<Item = impl std::ops::Deref<Target = Sparse>>) -> Sparse {
    let mut sum = Sparse::new();
    for vector in vectors {
        vector.iter().for_each(|(k, v)| *sum.entry(*k).or_default() += v);
    }
    unit(sum)
}

/// A library, ready to be compared.
pub struct Catalog<'a> {
    songs: &'a [Song],
    places: HashMap<i64, usize>,
    facts: Vec<Facts>,
    /// Genres, region and language.
    own: Vec<Sparse>,
    /// The same of all tracks by an artist, and the artists they work with.
    artists: HashMap<i64, Sparse>,
}

impl<'a> Catalog<'a> {
    pub fn new(songs: &'a [Song]) -> Self {
        let facts = facts(songs);

        // Rare features tell more than common ones.
        let mut numbers: HashMap<String, u32> = HashMap::new();
        let mut uses: Vec<f32> = Vec::new();
        let features: Vec<Vec<u32>> = facts
            .iter()
            .map(|facts| {
                let places = [
                    facts.region.map(|r| format!("region:{}", scene(r))),
                    facts.language.map(|l| format!("lang:{l}")),
                ];
                let named =
                    facts.genres.iter().map(|g| format!("genre:{g}")).chain(places.into_iter().flatten());
                named
                    .map(|name| {
                        let next = numbers.len() as u32;
                        let number = *numbers.entry(name).or_insert(next);
                        uses.resize(numbers.len(), 0.0);
                        uses[number as usize] += 1.0;
                        number
                    })
                    .collect()
            })
            .collect();
        let rarity = |uses: f32| (1.0 + songs.len() as f32 / uses).ln();
        let own: Vec<Sparse> = features
            .iter()
            .map(|f| unit(f.iter().map(|&n| (n, rarity(uses[n as usize]))).collect()))
            .collect();

        let mut works: HashMap<i64, Vec<usize>> = HashMap::new();
        for (i, song) in songs.iter().enumerate() {
            song.artists.iter().for_each(|a| works.entry(*a).or_default().push(i));
        }
        // Artists are features, too, numbered after the others.
        let number: HashMap<i64, u32> = works.keys().copied().zip(numbers.len() as u32..).collect();
        let artists = works
            .iter()
            .map(|(artist, works)| {
                let sound = mean(works.iter().map(|&i| &own[i]));
                let mut company = Sparse::from([(number[artist], 1.0)]);
                for other in works.iter().flat_map(|&i| &songs[i].artists).filter(|a| *a != artist) {
                    *company.entry(number[other]).or_default() += 2.0 / works.len() as f32;
                }
                let mut both = sound;
                both.extend(unit(company).into_iter().map(|(k, v)| (k, v * 0.6)));
                (*artist, unit(both))
            })
            .collect();
        let places = songs.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
        Self { songs, places, facts, own, artists }
    }

    /// Tracks to follow the `seeds`, which are the latest of a queue, newest first. None of `heard`
    /// is among them, nor another version of it.
    pub fn follow(
        &self,
        seeds: &[i64],
        heard: &[i64],
        count: usize,
        now: i64,
        rng: &mut impl Rng,
    ) -> Vec<i64> {
        let place = |id: &i64| self.places.get(id).copied();
        let seeds: Vec<usize> = seeds.iter().filter_map(place).collect();
        if seeds.is_empty() {
            return Vec::new();
        }
        let same_song =
            |i: usize| self.songs[i].artists.iter().map(move |a| (*a, self.facts[i].name.as_str()));
        let mut used: HashSet<usize> = heard.iter().filter_map(place).chain(seeds.iter().copied()).collect();
        let mut used_names: HashSet<(i64, &str)> = used.iter().flat_map(|&i| same_song(i)).collect();

        let mut marks = vec![0.0; self.songs.len()];
        let mut weight = 1.0;
        for &seed in &seeds {
            self.mark(seed, weight, &mut marks);
            weight *= 0.75;
        }
        for (mark, song) in marks.iter_mut().zip(self.songs) {
            *mark *= taste(song, now);
        }
        let mut pool: Vec<usize> = (0..marks.len()).filter(|i| !used.contains(i)).collect();
        pool.sort_by(|a, b| marks[*b].total_cmp(&marks[*a]).then(a.cmp(b)));

        // Not the same artist or album all the time.
        let mut lately: Vec<usize> = seeds.iter().copied().take(3).collect();
        let mut chosen = Vec::with_capacity(count);
        while chosen.len() < count {
            let open = pool
                .iter()
                .copied()
                .filter(|&i| !used.contains(&i) && !same_song(i).any(|s| used_names.contains(&s)))
                .take(CLOSE);
            let mut best = f32::MIN_POSITIVE;
            let mut chances: Vec<(usize, f32)> = open
                .map(|i| {
                    let song = &self.songs[i];
                    // They are sorted, so this is the first one's.
                    best = marks[i].max(best);
                    let familiar = lately.iter().rev().take(6).map(|&l| &self.songs[l]).map(|l| {
                        let artist = l.artists.iter().any(|a| song.artists.contains(a));
                        let album = !song.album.is_empty() && song.album == l.album;
                        (if artist { 0.3 } else { 1.0 }) * (if album { 0.4 } else { 1.0 })
                    });
                    let familiar: f32 = familiar.product();
                    (i, ((marks[i] / best).powi(6) * familiar).max(f32::MIN_POSITIVE))
                })
                .collect();
            // Many tracks that fit a little must not outweigh the few that fit well.
            chances.sort_by(|a, b| b.1.total_cmp(&a.1));
            chances.truncate(POOL);
            let mut at = rng.random::<f32>() * chances.iter().map(|(_, c)| c).sum::<f32>();
            let picked = chances.iter().find(|(_, c)| {
                at -= c;
                at < 0.0
            });
            let Some(&(picked, _)) = picked.or(chances.first()) else { break };
            used.insert(picked);
            used_names.extend(same_song(picked));
            lately.push(picked);
            chosen.push(self.songs[picked].id);
        }
        chosen
    }

    /// Adds how well each track goes with this one, from 0 to 1.
    fn mark(&self, seed: usize, weight: f32, marks: &mut [f32]) {
        let song = &self.songs[seed];
        let around = mean(song.artists.iter().filter_map(|a| self.artists.get(a)));
        let near: HashMap<i64, f32> = self.artists.iter().map(|(a, v)| (*a, dot(&around, v))).collect();
        let scenes: Vec<f32> = (0..marks.len())
            .map(|i| {
                let own = dot(&self.own[seed], &self.own[i]);
                let artists = &self.songs[i].artists;
                if artists.is_empty() || around.is_empty() {
                    return own;
                }
                let by_artists = artists.iter().map(|a| near[a]).sum::<f32>() / artists.len() as f32;
                0.35 * own + 0.65 * by_artists
            })
            .collect();
        let best = (0..marks.len()).filter(|&i| i != seed).map(|i| scenes[i]).fold(0.0, f32::max).max(0.01);

        for (i, mark) in marks.iter_mut().enumerate() {
            let other = &self.songs[i];
            let (mut sum, mut all) = (SCENE * (scenes[i] / best).min(1.0), SCENE);
            let mut quality = |weight: f32, known: bool, fit: Option<f32>| {
                if known {
                    sum += weight * fit.unwrap_or(UNKNOWN);
                    all += weight;
                }
            };
            let (a, b) = (&song.traits, &other.traits);
            let tempos = |t: &Traits| t.tempo.filter(|t| (30.0..300.0).contains(t));
            quality(TEMPO, tempos(a).is_some(), tempos(a).zip(tempos(b)).map(|(a, b)| tempo_fit(a, b)));
            let years = self.facts[seed].year.zip(self.facts[i].year);
            let era = years.map(|(a, b)| (-((a - b) as f32 / 9.0).powi(2) / 2.0).exp());
            quality(ERA, self.facts[seed].year.is_some(), era);
            let moods = (!b.moods.is_empty()).then(|| {
                let has = |m: &&String| b.moods.iter().any(|n| n.eq_ignore_ascii_case(m));
                a.moods.iter().filter(has).count() as f32 / a.moods.len().min(b.moods.len()).max(1) as f32
            });
            quality(MOOD, !a.moods.is_empty(), moods);
            // Loud recordings are mostly energetic ones, at least within an era.
            let gains = |t: &Traits| t.gain.filter(|g| *g != 0.0);
            let loudness = gains(a).zip(gains(b)).map(|(a, b)| (-(a - b).abs() / 5.0).exp());
            quality(LOUDNESS, gains(a).is_some(), loudness);
            *mark += weight * sum / all * self.tongue_fit(seed, i);
        }
    }

    /// The language decides more than anything else, as far as it is known.
    fn tongue_fit(&self, a: usize, b: usize) -> f32 {
        if let (Some(a), Some(b)) = (self.facts[a].language, self.facts[b].language) {
            return if a == b { 1.0 } else { 0.05 };
        }
        let foreign = |i: usize| self.facts[i].language.is_some_and(|l| l != "en");
        match (self.facts[a].region, self.facts[b].region) {
            (Some(a), Some(b)) if a == b => 1.0,
            // Much of Europe's music is in English, unless something says otherwise.
            (Some(x), Some(y)) if scene(x) == scene(y) && !foreign(a) && !foreign(b) => 0.9,
            (Some(_), Some(_)) => 0.15,
            _ => 0.6,
        }
    }
}

/// Half and double the tempo feel much the same, and are often mistaken for it.
fn tempo_fit(a: f32, b: f32) -> f32 {
    let apart = (a / b).log2().abs();
    let near = |d: f32| (-(d / 0.13).powi(2) / 2.0).exp();
    near(apart).max(0.8 * near((apart - 1.0).abs()))
}

fn taste(song: &Song, now: i64) -> f32 {
    // Skits, silence and whole recordings of concerts.
    if song.duration_ms > 0 && !(60_000..1_200_000).contains(&song.duration_ms) {
        return 0.01;
    }
    let liked = if song.favorite { 1.12 } else { 1.0 } + 0.02 * (song.play_count.min(20) as f32).ln_1p();
    let hours = song.played_at.map_or(i64::MAX, |at| (now - at).max(0) / 3600);
    let rested = match hours {
        ..3 => 0.1,
        3..24 => 0.5,
        24..168 => 0.85,
        _ => 1.0,
    };
    liked * rested
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    use super::*;

    fn song(id: i64, artist: i64, genre: &str, year: i32) -> Song {
        Song {
            id,
            title: format!("Song {id}"),
            artists: vec![artist],
            year: Some(year),
            duration_ms: 200_000,
            traits: Traits { genres: vec![genre.into()], ..Traits::default() },
            ..Song::default()
        }
    }

    fn follow(songs: &[Song], seed: i64, count: usize) -> Vec<i64> {
        Catalog::new(songs).follow(&[seed], &[], count, 0, &mut StdRng::seed_from_u64(7))
    }

    #[test]
    fn a_shared_genre_does_not_mix_languages() {
        // All is "Pop". Only some tracks say where they are from, and one says it wrongly.
        let mut songs: Vec<_> = (0..40).map(|i| song(i, i % 8, "Pop", 2005)).collect();
        for s in &mut songs {
            let indian = s.artists[0] < 4;
            if s.id % 3 == 0 {
                s.traits.isrc = if indian { "INH101234567" } else { "USRC17607839" }.into();
            }
        }
        songs[0].traits.language = "eng".into();
        for seed in [0, 1, 6, 7] {
            let indian = seed % 8 < 4;
            let next = follow(&songs, seed, 8);
            assert_eq!(next.len(), 8);
            assert!(next.iter().all(|id| (id % 8 < 4) == indian), "{seed}: {next:?}");
        }
    }

    #[test]
    fn europe_sings_in_english_unless_the_tags_say_otherwise() {
        let mut songs: Vec<_> = (0..90).map(|i| song(i, i, "Pop", 1980)).collect();
        for s in &mut songs {
            s.traits.isrc = if s.id < 30 { "USRC17607839" } else { "SEAYD7601020" }.into();
            if s.id >= 60 {
                s.traits.language = "swe".into();
            }
        }
        let next = follow(&songs, 40, 20);
        assert!(next.iter().any(|id| *id < 30), "{next:?}");
        assert!(follow(&songs, 5, 20).iter().all(|id| *id < 60));
        assert!(follow(&songs, 70, 20).iter().all(|id| *id >= 30));
    }

    #[test]
    fn tempo_and_era_matter_when_they_are_known() {
        let mut songs: Vec<_> =
            (0..60).map(|i| song(i, i, "Rock", if i < 30 { 1975 } else { 2015 })).collect();
        for s in &mut songs {
            s.traits.tempo = Some(if s.id % 2 == 0 { 80.0 } else { 128.0 });
        }
        let next = follow(&songs, 0, 6);
        assert!(next.iter().all(|id| *id < 30 && id % 2 == 0), "{next:?}");
        assert!(tempo_fit(70.0, 140.0) > 0.7 && tempo_fit(100.0, 140.0) < 0.1);
    }

    #[test]
    fn one_artist_does_not_take_over() {
        let songs: Vec<_> = (0..200).map(|i| song(i, if i < 100 { 0 } else { i % 5 }, "Pop", 1990)).collect();
        let next = follow(&songs, 0, 10);
        assert!(next.iter().filter(|id| **id < 100).count() <= 6, "{next:?}");
    }

    #[test]
    fn heard_songs_and_their_other_versions_stay_away() {
        let mut songs: Vec<_> = (0..5).map(|i| song(i, 1, "Rock", 1990)).collect();
        songs[1].title = "Song 0 (Live)".into();
        songs[2].title = "Song 3 - Remastered 2006".into();
        let catalog = Catalog::new(&songs);
        let mut next = catalog.follow(&[0], &[3], 9, 0, &mut StdRng::seed_from_u64(1));
        next.sort_unstable();
        assert_eq!(next, [4]);
        assert!(catalog.follow(&[99], &[], 3, 0, &mut StdRng::seed_from_u64(1)).is_empty());
    }

    #[test]
    fn a_compilation_does_not_make_a_song_newer() {
        let mut songs = vec![song(0, 1, "Pop", 1976), song(1, 1, "Pop", 2012)];
        songs[1].title = "Song 0 (Remastered)".into();
        assert!(facts(&songs).iter().all(|f| f.year == Some(1976)));
    }
}
