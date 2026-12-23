//! Turns credits such as "A. R. Rahman • Sonu Nigam & Shaan" into single artists, and finds the
//! names that are the same artist written differently.
//!
//! Commas, slashes and ampersands also occur in names ("Earth, Wind & Fire", "AC/DC"), so those
//! only separate artists when the rest of the library supports it.

use std::collections::{HashMap, HashSet};

use icu_normalizer::DecomposingNormalizerBorrowed;

/// Rises when the rules change, so that libraries are brought up to date.
pub const RULES: u32 = 2;

/// Separates the artists that a server or a file lists one by one.
pub const LISTED: char = '\n';

/// What stays of a name when case, accents, spaces, dots and hyphens don't matter, nor whether it
/// has "&" or "and".
pub fn plain(name: &str) -> String {
    let name = DecomposingNormalizerBorrowed::new_nfkd().normalize(name).to_lowercase();
    let words = name.split_whitespace().filter(|w| !is_and(w));
    let kept = |c: &char| {
        let accent = ('\u{300}'..='\u{36f}').contains(c);
        let punctuation = ('\u{2000}'..='\u{206f}').contains(c);
        c.is_alphanumeric() || (*c >= '\u{900}' && !accent && !punctuation)
    };
    let key: String = words.flat_map(str::chars).filter(kept).collect();
    // Names such as "!!!" have nothing else.
    if key.is_empty() { name } else { key }
}

fn is_and(word: &str) -> bool {
    word == "&" || word == "+" || word.eq_ignore_ascii_case("and")
}

fn is_featuring(word: &str) -> bool {
    let word = word.trim_start_matches(['(', '[']).trim_end_matches('.');
    ["feat", "ft", "featuring"].iter().any(|w| word.eq_ignore_ascii_case(w))
}

/// "K. K.", but not "KK".
fn is_initials(name: &str) -> bool {
    let mut parts = name.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).peekable();
    let first = parts.next();
    first.is_some()
        && parts.peek().is_some()
        && first.into_iter().chain(parts).all(|p| p.chars().count() == 1)
}

fn words(name: &str) -> usize {
    name.split_whitespace().count()
}

/// Splits at the words that `separates` picks, except at either end.
fn split_words(text: &str, separates: impl Fn(&str) -> bool) -> Vec<String> {
    let mut parts = vec![Vec::new()];
    let all: Vec<_> = text.split_whitespace().collect();
    for (i, word) in all.iter().enumerate() {
        if separates(word) && i + 1 < all.len() && parts.last().is_some_and(|p| !p.is_empty()) {
            parts.push(Vec::new());
        } else if let Some(part) = parts.last_mut() {
            part.push(*word);
        }
    }
    parts.into_iter().map(|p| p.join(" ")).filter(|p| !p.is_empty()).collect()
}

/// Splits where there can be no doubt. Navidrome puts " • " between artists.
fn clear_parts(credit: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for part in credit.split([LISTED, '\0', ';']).flat_map(|p| p.split(" • ")) {
        let mut split = split_words(part, is_featuring);
        if split.len() > 1 {
            // "A (feat. B)"
            for (open, close) in [('(', ')'), ('[', ']')] {
                if part.contains(open) {
                    split.iter_mut().filter(|p| !p.contains(open)).for_each(|p| {
                        *p = p.trim_end_matches(close).to_owned();
                    });
                }
            }
        }
        parts.append(&mut split);
    }
    parts
}

/// Splits at commas or slashes, but not before "Jr.".
fn pieces(part: &str, separator: char) -> Vec<String> {
    let mut pieces: Vec<String> = Vec::new();
    for piece in part.split(separator).map(str::trim).filter(|p| !p.is_empty()) {
        let suffix = ["jr", "sr", "ii", "iii"].contains(&piece.trim_end_matches('.').to_lowercase().as_str());
        match pieces.last_mut() {
            Some(last) if suffix => *last = format!("{last}{separator} {piece}"),
            _ => pieces.push(piece.to_owned()),
        }
    }
    pieces
}

/// Splits credits by what it knows about the names in them.
pub struct Splitter {
    /// How many tracks name exactly this, by its plain name, and in how many spellings.
    known: HashMap<String, (u32, HashSet<String>)>,
    /// Those of them that are certainly one artist.
    single: HashSet<String>,
}

impl Splitter {
    /// `credits` are all of the library's, with their numbers of tracks.
    pub fn new<'a>(credits: impl IntoIterator<Item = (&'a str, u32)>) -> Self {
        let mut known: HashMap<String, (u32, HashSet<String>)> = HashMap::new();
        let mut single = HashSet::new();
        for (credit, tracks) in credits {
            for part in clear_parts(credit) {
                let key = plain(&part);
                if !part.contains(['/', ',']) && !part.split_whitespace().any(is_and) {
                    single.insert(key.clone());
                }
                let (count, spellings) = known.entry(key).or_default();
                *count += tracks;
                spellings.insert(part);
            }
        }
        Self { known, single }
    }

    /// The single artists of a credit, each once.
    pub fn split(&self, credit: &str) -> Vec<String> {
        let mut artists: Vec<String> = Vec::new();
        for artist in clear_parts(credit).iter().flat_map(|p| self.split_list(p)) {
            if !artists.contains(&artist) {
                artists.push(artist);
            }
        }
        artists
    }

    fn is_artist(&self, name: &str) -> bool {
        self.single.contains(&plain(name))
    }

    fn tracks(&self, name: &str) -> u32 {
        self.known.get(&plain(name)).map_or(0, |k| k.0)
    }

    fn split_list(&self, part: &str) -> Vec<String> {
        for separator in ['/', ','] {
            let mut pieces = pieces(part, separator);
            if pieces.len() < 2 {
                continue;
            }
            // "A, B & C"
            if separator == ','
                && let Some(last) = pieces.pop()
            {
                if self.known.contains_key(&plain(&last)) {
                    pieces.push(last);
                } else {
                    pieces.append(&mut split_words(&last, is_and));
                }
            }
            let artists: Vec<_> = pieces.iter().filter(|p| self.tracks(p) > 0).collect();
            if artists.len() > 1
                || artists.iter().any(|a| words(a) > 1)
                || pieces.iter().all(|p| words(p) > 1)
            {
                return pieces.iter().flat_map(|p| self.split_list(p)).collect();
            }
        }
        self.split_pair(part)
    }

    /// Duos and bands ("Simon & Garfunkel") stay whole.
    fn split_pair(&self, part: &str) -> Vec<String> {
        let pieces = split_words(part, is_and);
        let together = self.known.get(&plain(part));
        let separate = pieces.len() > 1
            && pieces.iter().all(|p| self.is_artist(p))
            && pieces.iter().any(|p| words(p) > 1)
            && !pieces.iter().skip(1).any(|p| p.to_lowercase().starts_with("the "))
            // "Vishal & Shekhar" is also written "Vishal-Shekhar".
            && together.is_none_or(|(_, spellings)| spellings.len() == 1)
            && together.is_none_or(|(tracks, _)| pieces.iter().any(|p| self.tracks(p) >= *tracks));
        if separate { pieces } else { vec![part.to_owned()] }
    }
}

/// Decides which names are the same artist.
pub struct Names<'a> {
    merge: bool,
    /// The user's own decisions: the artist a name belongs to, or the name itself to keep it apart.
    rules: &'a HashMap<String, String>,
    /// Plain names that occur as initials.
    initials: HashSet<String>,
}

impl<'a> Names<'a> {
    pub fn new<'n>(
        merge: bool,
        rules: &'a HashMap<String, String>,
        names: impl IntoIterator<Item = &'n str>,
    ) -> Self {
        let initials = names.into_iter().filter(|n| is_initials(n)).map(plain).collect();
        Self { merge, rules, initials }
    }

    /// What all names of one artist have in common.
    pub fn key(&self, name: &str) -> String {
        let mut name = name;
        // The limit is for rules that lead in a circle.
        for _ in 0..10 {
            match self.rules.get(name) {
                Some(to) if to == name => return format!("={name}"),
                Some(to) => name = to,
                None => break,
            }
        }
        if !self.merge {
            return name.to_owned();
        }
        let key = plain(name);
        // "K.K." is "KK", but "B.o.B" isn't "Bob".
        let capitals = !name.chars().any(char::is_lowercase);
        if self.initials.contains(&key) && (capitals || is_initials(name)) { format!("{key}.") } else { key }
    }
}

/// Tells whether a text has every word that was typed, or the whole of it written differently:
/// "ajay atul" finds "Ajay-Atul". Words may be cut short.
pub fn finder(typed: &str) -> impl Fn(&str) -> bool {
    let parts = |text: &str| -> Vec<String> {
        let split = text.split(|c: char| c.is_whitespace() || "-/,;•&()[]".contains(c));
        split.filter(|w| !w.is_empty()).map(plain).collect()
    };
    let (whole, words) = (plain(typed), parts(typed));
    move |text| {
        plain(text).contains(&whole) || {
            let own = parts(text);
            words.iter().all(|typed| own.iter().any(|word| word.starts_with(typed)))
        }
    }
}

/// The number of letters to change to get from one to the other.
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = i;
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let change = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = change.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARY: &[(&str, u32)] = &[
        ("A.R. Rahman • Sonu Nigam", 9),
        ("Sonu Nigam", 30),
        ("Shaan", 9),
        ("Sonu Nigam & Shaan", 3),
        ("Vishal", 1),
        ("Shekhar Ravjiani", 1),
        ("Vishal & Shekhar Ravjiani", 1),
        ("Vishal-Shekhar Ravjiani", 5),
        ("Daryl Hall", 1),
        ("John Oates", 1),
        ("Daryl Hall & John Oates", 37),
        ("Bob Marley", 3),
        ("The Wailers", 3),
        ("Zeb & Haniya", 4),
        ("Fire", 2),
        ("DC", 1),
    ];

    fn split(credit: &str) -> Vec<String> {
        Splitter::new(LIBRARY.iter().copied().chain([(credit, 1)])).split(credit)
    }

    #[test]
    fn credits_become_single_artists() {
        for (credit, artists) in [
            ("A.R. Rahman • Sonu Nigam", &["A.R. Rahman", "Sonu Nigam"][..]),
            ("Sonu Nigam & Shaan", &["Sonu Nigam", "Shaan"]),
            ("Sonu Nigam/Someone", &["Sonu Nigam", "Someone"]),
            ("New One, Someone, Sonu Nigam & Other", &["New One", "Someone", "Sonu Nigam", "Other"]),
            ("Hindol Pendse/Pushkar Mahabal", &["Hindol Pendse", "Pushkar Mahabal"]),
            ("Sonu Nigam, Zeb & Haniya", &["Sonu Nigam", "Zeb & Haniya"]),
            ("Noori, Zeb & Haniya", &["Noori", "Zeb & Haniya"]),
            ("One (feat. Two) • Three ft. Four", &["One", "Two", "Three", "Four"]),
            ("One; Two;One", &["One", "Two"]),
            ("Tyler, The Creator\nOne", &["Tyler, The Creator", "One"]),
        ] {
            assert_eq!(split(credit), artists, "{credit}");
        }
    }

    #[test]
    fn names_with_separators_stay_whole() {
        for name in [
            "AC/DC",
            "Earth, Wind & Fire",
            "Tyler, The Creator",
            "Simon & Garfunkel",
            "Daryl Hall & John Oates",
            "Bob Marley & The Wailers",
            "Vishal & Shekhar Ravjiani",
            "Harry Connick, Jr.",
            "Blood, Sweat & Tears",
            "Ft. Worth",
            "And",
        ] {
            assert_eq!(split(name), [name]);
        }
        assert!(split(" • ").is_empty());
    }

    #[test]
    fn spellings_of_one_name() {
        let rules = HashMap::new();
        let same = |a: &str, b: &str| {
            let names = Names::new(true, &rules, [a, b]);
            names.key(a) == names.key(b)
        };
        for (a, b) in [
            ("Ajay-Atul", "Ajay - Atul"),
            ("A.R. Rahman", "A. R. Rahman"),
            ("Vishal-Shekhar", "Vishal and Shekhar"),
            ("K.K.", "KK"),
            ("Motilāl", "Motilal"),
            ("Beyoncé", "BEYONCE"),
        ] {
            assert!(same(a, b), "{a} / {b}");
        }
        for (a, b) in
            [("B.o.B", "Bob"), ("!!!", "???"), ("Hariharan", "Haricharan"), ("कि", "की"), ("The Who", "Who")]
        {
            assert!(!same(a, b), "{a} / {b}");
        }
    }

    #[test]
    fn typed_words_find_names() {
        for (typed, text) in [
            ("ajay atul", "Ajay-Atul"),
            ("ar rah", "A. R. Rahman"),
            ("rahman a.r.", "A.R. Rahman"),
            ("", "X"),
        ] {
            assert!(finder(typed)(text), "{typed} / {text}");
        }
        for (typed, text) in [("a r rahman", "Habib ur Rahman"), ("nigam x", "Sonu Nigam"), ("?", "X")] {
            assert!(!finder(typed)(text), "{typed} / {text}");
        }
    }

    #[test]
    fn own_rules_come_first() {
        let rules = [("Rehman", "A.R. Rahman"), ("A. R. Rahman", "A. R. Rahman"), ("X", "Y"), ("Y", "X")]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
            .into();
        for merge in [true, false] {
            let names = Names::new(merge, &rules, []);
            assert_eq!(names.key("Rehman"), names.key("A.R. Rahman"));
            assert_ne!(names.key("A. R. Rahman"), names.key("A.R. Rahman"));
            names.key("X");
        }
        assert_eq!((distance("ghosal", "ghoshal"), distance("", "ab"), distance("ab", "ba")), (1, 2, 2));
    }
}
