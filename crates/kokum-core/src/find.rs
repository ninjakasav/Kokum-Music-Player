//! Finding things by what was typed, and which of them fit best.

use crate::artists::plain;
use crate::smart::SmartPlaylist;
use crate::{Group, LibraryTrack, Playlist, Station};

/// How well a name fits, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// It starts with what was typed.
    Start,
    /// One of its words does, or each typed word starts one.
    Word,
    Within,
    /// Not the name, but something that belongs to it, such as a track's artist.
    Elsewhere,
}

/// Compares names with what was typed, or the whole of it written differently: "ajay atul" finds
/// "Ajay-Atul". Words may be cut short.
pub struct Finder {
    whole: String,
    words: Vec<String>,
}

impl Finder {
    pub fn new(typed: &str) -> Self {
        Self { whole: plain(typed), words: words(typed) }
    }

    pub fn finds(&self, text: &str) -> bool {
        self.fit(text).is_some()
    }

    pub fn fit(&self, text: &str) -> Option<Fit> {
        let name = plain(text);
        if name.starts_with(&self.whole) {
            return Some(Fit::Start);
        }
        let within = name.contains(&self.whole);
        // A single word that isn't in the name starts none of its words.
        if !within && self.words.len() < 2 {
            return None;
        }
        let own = words(text);
        let from_word = || (1..own.len()).any(|i| own[i..].concat().starts_with(&self.whole));
        let each = || self.words.iter().all(|typed| own.iter().any(|word| word.starts_with(typed)));
        if !self.words.is_empty() && (from_word() || each()) {
            Some(Fit::Word)
        } else {
            within.then_some(Fit::Within)
        }
    }
}

fn words(text: &str) -> Vec<String> {
    let split = text.split(|c: char| c.is_whitespace() || "-/,;•&()[]".contains(c));
    split.filter(|w| !w.is_empty()).map(plain).collect()
}

/// Things of one kind that were found; never none.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    Artists(Vec<Group>),
    Albums(Vec<Group>),
    /// With the tracks whose covers make up the artwork.
    Playlists(Vec<(Playlist, Vec<LibraryTrack>)>),
    Smart(Vec<SmartPlaylist>),
    Stations(Vec<Station>),
    Tracks(Vec<LibraryTrack>),
}

impl Found {
    #[expect(clippy::len_without_is_empty, reason = "there is always one")]
    pub fn len(&self) -> usize {
        match self {
            Found::Artists(found) | Found::Albums(found) => found.len(),
            Found::Playlists(found) => found.len(),
            Found::Smart(found) => found.len(),
            Found::Stations(found) => found.len(),
            Found::Tracks(found) => found.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_words_find_names() {
        for (typed, text) in [
            ("ajay atul", "Ajay-Atul"),
            ("ar rah", "A. R. Rahman"),
            ("rahman a.r.", "A.R. Rahman"),
            ("", "X"),
        ] {
            assert!(Finder::new(typed).finds(text), "{typed} / {text}");
        }
        for (typed, text) in [("a r rahman", "Habib ur Rahman"), ("nigam x", "Sonu Nigam"), ("?", "X")] {
            assert!(!Finder::new(typed).finds(text), "{typed} / {text}");
        }
    }

    #[test]
    fn the_start_fits_best() {
        for (typed, text, fit) in [
            ("night", "Nightcall", Fit::Start),
            ("NIGHT c", "Night-Call", Fit::Start),
            ("beyonce", "Beyoncé", Fit::Start),
            ("night", "Last Night", Fit::Word),
            ("last night", "The Last Night", Fit::Word),
            ("call night", "Night Call", Fit::Word),
            ("night", "Midnight", Fit::Within),
            // Without the space it is in "midnightcity".
            ("night city", "Midnight City", Fit::Within),
        ] {
            assert_eq!(Finder::new(typed).fit(text), Some(fit), "{typed} / {text}");
        }
        assert!(Fit::Start < Fit::Word && Fit::Word < Fit::Within && Fit::Within < Fit::Elsewhere);
    }
}
