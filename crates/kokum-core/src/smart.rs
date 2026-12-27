//! Smart playlists: rules that say which tracks belong to them. They stay in Kokum, because servers can't
//! hold such rules.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::artists::plain;
use crate::facts::{Facts, Song};
use crate::{LibraryTrack, TrackSort};

/// Of the format in which rules are saved.
const VERSION: u32 = 1;
const DAY: i64 = 24 * 60 * 60;

/// Saved with the library, as are all types in here: their names never change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// Of the format; only rules of this one are read.
    pub version: u32,
    /// Every condition must be met, or only one of them. Without any, every track belongs to it.
    pub all: bool,
    pub conditions: Vec<Condition>,
    pub sort: SmartSort,
    pub descending: bool,
    /// The most tracks, the first ones in this order.
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Condition {
    Text {
        field: TextField,
        test: TextTest,
        text: String,
    },
    /// A code such as "hi". Tracks whose language isn't known are never of it.
    Language {
        code: String,
        is: bool,
    },
    /// Both ends belong to it. A track without the number is outside.
    Number {
        field: NumberField,
        from: Option<i64>,
        to: Option<i64>,
    },
    /// In the last days, or not.
    Time {
        field: TimeField,
        days: u32,
        within: bool,
    },
    NeverPlayed,
    Favorite(bool),
    Source {
        id: i64,
        is: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextField {
    Title,
    Artist,
    Album,
    Genre,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextTest {
    Contains,
    Is,
    IsNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NumberField {
    /// When the song came out, which compilations don't tell.
    Year,
    /// In seconds.
    Length,
    Plays,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TimeField {
    Added,
    Played,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SmartSort {
    Title,
    Artist,
    Album,
    Year,
    Plays,
    Added,
    Played,
    /// Another order every day.
    Random,
}

impl SmartSort {
    pub(crate) fn of_tracks(self) -> Option<TrackSort> {
        Some(match self {
            Self::Title => TrackSort::Title,
            Self::Artist => TrackSort::Artist,
            Self::Album => TrackSort::Album,
            Self::Year => TrackSort::Year,
            Self::Plays => TrackSort::Plays,
            Self::Added => TrackSort::Added,
            Self::Played => TrackSort::Played,
            Self::Random => return None,
        })
    }
}

/// `rules` is `None` if a newer version of Kokum made them. They are kept as they are.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartPlaylist {
    pub id: i64,
    pub name: String,
    pub rules: Option<Rules>,
    /// The artwork that the user chose.
    pub picture: Option<i64>,
}

/// A smart playlist and what is in it now.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartEntry {
    pub playlist: SmartPlaylist,
    pub track_count: usize,
    /// The tracks that its artwork is made from.
    pub covers: Vec<LibraryTrack>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            version: VERSION,
            all: true,
            conditions: Vec::new(),
            sort: SmartSort::Title,
            descending: false,
            limit: None,
        }
    }
}

impl Rules {
    /// Nothing if there is anything in it that this version doesn't know.
    pub fn read(json: &str) -> Option<Self> {
        serde_json::from_str(json).ok().filter(|rules: &Self| rules.version == VERSION)
    }

    /// `artists` has their names.
    pub fn matches(&self, song: &Song, facts: &Facts, artists: &HashMap<i64, String>, now: i64) -> bool {
        let mut results = self.conditions.iter().map(|c| c.is_met(song, facts, artists, now));
        if self.all { results.all(|met| met) } else { self.conditions.is_empty() || results.any(|met| met) }
    }
}

impl Condition {
    fn is_met(&self, song: &Song, facts: &Facts, artists: &HashMap<i64, String>, now: i64) -> bool {
        match self {
            Self::Text { field, test, text } => {
                let wanted = plain(text);
                let is = |name: &str| match test {
                    TextTest::Contains => plain(name).contains(&wanted),
                    TextTest::Is | TextTest::IsNot => plain(name) == wanted,
                };
                let found = match field {
                    TextField::Title => is(&song.title),
                    // The album's artist follows in the next line.
                    TextField::Album => is(song.album.lines().next().unwrap_or_default()),
                    TextField::Artist => {
                        is(&song.credit) || song.artists.iter().filter_map(|a| artists.get(a)).any(|a| is(a))
                    }
                    TextField::Genre => facts.genres.iter().chain(&song.traits.genres).any(|g| is(g)),
                };
                found != (*test == TextTest::IsNot)
            }
            Self::Language { code, is } => (facts.language == Some(code.as_str())) == *is,
            Self::Number { field, from, to } => {
                let number = match field {
                    NumberField::Year => facts.year.map(i64::from),
                    NumberField::Length => Some((song.duration_ms / 1000) as i64),
                    NumberField::Plays => Some(song.play_count.into()),
                };
                number.is_some_and(|n| from.is_none_or(|from| n >= from) && to.is_none_or(|to| n <= to))
            }
            Self::Time { field, days, within } => {
                let at = match field {
                    TimeField::Added => Some(song.added_at),
                    TimeField::Played => song.played_at,
                };
                at.is_some_and(|at| at >= now - i64::from(*days) * DAY) == *within
            }
            Self::NeverPlayed => song.play_count == 0 && song.played_at.is_none(),
            Self::Favorite(favorite) => song.favorite == *favorite,
            Self::Source { id, is } => (song.source_id == *id) == *is,
        }
    }
}

/// Mixes the ids up, in the same way all day long.
pub(crate) fn shuffle(ids: &mut [i64], now: i64) {
    let place = |id: i64| {
        let mut x = (id as u64) ^ ((now / DAY) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    };
    ids.sort_by_key(|id| (place(*id), *id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Traits;
    use crate::facts::facts;

    const NOW: i64 = 1000 * DAY;

    fn song() -> Song {
        Song {
            id: 1,
            source_id: 4,
            title: "Dil Se (Remix)".into(),
            credit: "A.R. Rahman feat. Someone".into(),
            artists: vec![7],
            album: "Dil Se\nA. R. Rahman".into(),
            year: Some(1998),
            duration_ms: 300_999,
            play_count: 3,
            played_at: Some(NOW - 30 * DAY),
            added_at: NOW - 31 * DAY,
            traits: Traits { genres: vec!["Bollywood/Pop".into()], ..Traits::default() },
            ..Song::default()
        }
    }

    #[expect(clippy::needless_pass_by_value, reason = "shorter to call")]
    fn met(condition: Condition, song: &Song) -> bool {
        let facts = &facts(std::slice::from_ref(song))[0];
        let artists = HashMap::from([(7, "A. R. Rahman".to_owned())]);
        condition.is_met(song, facts, &artists, NOW)
    }

    #[test]
    fn texts() {
        let song = song();
        let text = |field, test, text: &str| met(Condition::Text { field, test, text: text.into() }, &song);
        use TextField::{Album, Artist, Genre, Title};
        use TextTest::{Contains, Is, IsNot};
        assert!(text(Title, Contains, "REMIX") && !text(Title, Is, "dil se") && text(Title, IsNot, "dil se"));
        assert!(
            text(Album, Is, "Dil-Se") && !text(Album, IsNot, "dil se") && !text(Album, Contains, "rahman")
        );
        // One of the artists, however the name is written.
        assert!(text(Artist, Is, "AR Rahman") && text(Artist, Contains, "someone"));
        assert!(!text(Artist, Is, "Someone Else") && !text(Artist, IsNot, "A R Rahman"));
        assert!(
            text(Genre, Is, "pop") && text(Genre, Is, "Bollywood/Pop") && !text(Genre, IsNot, "bollywood")
        );
        // Without any genre it isn't of this one.
        let bare = Song::default();
        let genre = |test| Condition::Text { field: Genre, test, text: "Pop".into() };
        assert!(met(genre(IsNot), &bare) && !met(genre(Is), &bare) && !met(genre(Contains), &bare));
    }

    #[test]
    fn numbers_include_both_ends() {
        let song = song();
        let number = |field, from, to| met(Condition::Number { field, from, to }, &song);
        assert!(number(NumberField::Year, Some(1998), Some(1998)) && number(NumberField::Year, None, None));
        assert!(!number(NumberField::Year, Some(1999), None) && !number(NumberField::Year, None, Some(1997)));
        // What is shown as 5:00 is five minutes long.
        assert!(
            number(NumberField::Length, Some(300), Some(300))
                && !number(NumberField::Length, Some(301), None)
        );
        assert!(number(NumberField::Plays, Some(3), None) && !number(NumberField::Plays, None, Some(2)));
        let unknown = Song::default();
        let any_year = Condition::Number { field: NumberField::Year, from: None, to: Some(2000) };
        assert!(!met(any_year, &unknown));
    }

    #[test]
    fn times_and_the_rest() {
        let song = song();
        let time = |field, days, within, song: &Song| met(Condition::Time { field, days, within }, song);
        use TimeField::{Added, Played};
        assert!(time(Played, 30, true, &song) && !time(Played, 29, true, &song));
        assert!(!time(Played, 30, false, &song) && time(Played, 29, false, &song));
        assert!(time(Added, 31, true, &song) && time(Added, 30, false, &song));
        // Never played is not played lately, either.
        let new = Song::default();
        assert!(!time(Played, 9999, true, &new) && time(Played, 1, false, &new));
        assert!(met(Condition::NeverPlayed, &new) && !met(Condition::NeverPlayed, &song));
        let language = |code: &str, is| Condition::Language { code: code.into(), is };
        assert!(met(language("hi", true), &song) && !met(language("hi", false), &song));
        assert!(met(language("en", false), &song) && met(language("en", false), &new));
        assert!(met(Condition::Favorite(false), &song) && !met(Condition::Favorite(true), &song));
        assert!(met(Condition::Source { id: 4, is: true }, &song));
        assert!(met(Condition::Source { id: 5, is: false }, &song));
    }

    #[test]
    fn all_or_any() {
        let song = song();
        let facts = &facts(std::slice::from_ref(&song))[0];
        let check = |all, conditions: &[bool]| {
            let conditions = conditions.iter().map(|met| Condition::Favorite(!met)).collect();
            Rules { all, conditions, ..Rules::default() }.matches(&song, facts, &HashMap::new(), NOW)
        };
        assert!(check(true, &[true, true]) && !check(true, &[true, false]) && check(true, &[]));
        assert!(check(false, &[false, true]) && !check(false, &[false, false]) && check(false, &[]));
    }

    #[test]
    fn rules_are_kept_and_unknown_ones_noticed() {
        let rules = Rules {
            all: false,
            conditions: vec![
                Condition::Text { field: TextField::Genre, test: TextTest::IsNot, text: "Pop \"x\"".into() },
                Condition::Language { code: "hi".into(), is: true },
                Condition::Number { field: NumberField::Year, from: Some(1990), to: None },
                Condition::Time { field: TimeField::Played, days: 30, within: false },
                Condition::NeverPlayed,
                Condition::Favorite(true),
                Condition::Source { id: 2, is: false },
            ],
            sort: SmartSort::Random,
            descending: true,
            limit: Some(50),
            ..Rules::default()
        };
        let json = serde_json::to_string(&rules).unwrap();
        assert_eq!(Rules::read(&json), Some(rules));
        // As version 0.5.0 writes them.
        let old = r#"{"version":1,"all":true,"conditions":[{"number":{"field":"length","from":60,"to":null}},
            "never-played",{"favorite":true}],"sort":"added","descending":true,"limit":null}"#;
        assert_eq!(Rules::read(old).unwrap().conditions.len(), 3);
        for newer in [
            old.replace("never-played", "never-sung"),
            old.replace("\"to\":null", "\"to\":null,\"step\":2"),
            old.replace("\"limit\":null", "\"limit\":null,\"folder\":1"),
            old.replace("\"version\":1", "\"version\":2"),
            old.replace("added", "tempo"),
        ] {
            assert_eq!(Rules::read(&newer), None, "{newer}");
        }
    }

    #[test]
    fn a_random_order_lasts_for_a_day() {
        let order = |now| {
            let mut ids: Vec<i64> = (0..50).collect();
            shuffle(&mut ids, now);
            ids
        };
        assert_eq!(order(NOW), order(NOW + DAY - 1));
        assert_ne!(order(NOW), order(NOW + DAY));
        assert!(!order(NOW).is_sorted());
    }
}
