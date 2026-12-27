//! What can be told about a song from its tags and those around it. A song without a language gets that of
//! its album or its artists, and one on a compilation the year in which it first came out.

use std::collections::HashMap;

use crate::Traits;
use crate::artists::plain;

/// What the index knows about a track.
#[derive(Debug, Clone, Default)]
pub struct Song {
    pub id: i64,
    pub source_id: i64,
    pub title: String,
    /// The credit as the source writes it.
    pub credit: String,
    /// The credited ones.
    pub artists: Vec<i64>,
    /// Equal for the tracks of one album; empty without one.
    pub album: String,
    pub year: Option<i32>,
    pub duration_ms: u64,
    pub favorite: bool,
    pub play_count: u32,
    pub played_at: Option<i64>,
    pub added_at: i64,
    pub traits: Traits,
}

/// What its tags don't say outright.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    /// The song without its version, to be compared.
    pub name: String,
    /// In small letters, each once.
    pub genres: Vec<String>,
    /// A code such as "hi".
    pub language: Option<&'static str>,
    pub region: Option<&'static str>,
    /// When the song came out, which compilations don't tell.
    pub year: Option<i32>,
}

/// In the order of the songs, which are a whole library: they tell about each other.
pub fn facts(songs: &[Song]) -> Vec<Facts> {
    let genres: Vec<_> = songs.iter().map(|s| genres(&s.traits)).collect();
    let tongues = tongues(songs, &genres);
    let names: Vec<_> = songs.iter().map(|s| song_name(&s.title)).collect();
    let years = years(songs, &names);
    let all = names.into_iter().zip(genres).zip(tongues).zip(years);
    all.map(|(((name, genres), (language, region)), year)| Facts { name, genres, language, region, year })
        .collect()
}

fn years(songs: &[Song], names: &[String]) -> Vec<Option<i32>> {
    let own_year = |s: &Song| {
        let known = |y: &i32| (1900..2200).contains(y);
        s.year.filter(known).into_iter().chain(s.traits.released.filter(known)).min()
    };
    let mut first: HashMap<(i64, &str), i32> = HashMap::new();
    for (song, name) in songs.iter().zip(names) {
        if let Some(year) = own_year(song) {
            for artist in &song.artists {
                first.entry((*artist, name)).and_modify(|y| *y = year.min(*y)).or_insert(year);
            }
        }
    }
    let year = |(song, name): (&Song, &String)| {
        let elsewhere = song.artists.iter().filter_map(|a| first.get(&(*a, name.as_str())).copied());
        own_year(song).into_iter().chain(elsewhere).min()
    };
    songs.iter().zip(names).map(year).collect()
}

/// The English name of a language, such as "Hindi".
pub fn language_name(code: &str) -> String {
    let names = LANGUAGES.iter().find(|(c, ..)| *c == code).map(|(_, names, _)| *names).unwrap_or_default();
    // The others are codes, too.
    let name = names.iter().find(|n| n.len() > 3).copied().unwrap_or(code);
    let mut letters = name.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// Languages by the names that tags and genres have for them, and the region that speaks them.
const LANGUAGES: &[(&str, &[&str], &str)] = &[
    ("ar", &["ara", "arabic"], "arabia"),
    ("as", &["asm", "assamese"], "india"),
    ("bho", &["bhojpuri"], "india"),
    ("bn", &["ben", "bengali", "bangla"], "india"),
    ("cs", &["ces", "cze", "czech"], "europe"),
    ("da", &["dan", "danish"], "europe"),
    ("de", &["deu", "ger", "german", "deutsch"], "europe"),
    ("el", &["ell", "gre", "greek"], "europe"),
    ("en", &["eng", "english"], "english"),
    ("es", &["spa", "spanish", "español"], "latin"),
    ("fa", &["fas", "per", "persian", "farsi"], "arabia"),
    ("fi", &["fin", "finnish"], "europe"),
    ("fr", &["fra", "fre", "french", "français"], "europe"),
    ("gu", &["guj", "gujarati"], "india"),
    ("he", &["heb", "hebrew"], "israel"),
    ("hi", &["hin", "hindi", "bollywood"], "india"),
    ("hu", &["hun", "hungarian"], "europe"),
    ("id", &["ind", "indonesian"], "indonesia"),
    ("it", &["ita", "italian"], "europe"),
    ("ja", &["jpn", "japanese", "j-pop", "jpop", "j-rock", "anime"], "japan"),
    ("kn", &["kan", "kannada"], "india"),
    ("ko", &["kor", "korean", "k-pop", "kpop"], "korea"),
    ("ml", &["mal", "malayalam"], "india"),
    ("mr", &["mar", "marathi"], "india"),
    ("ne", &["nep", "nepali"], "india"),
    ("nl", &["nld", "dut", "dutch"], "europe"),
    ("no", &["nor", "nob", "norwegian"], "europe"),
    ("or", &["ori", "odia", "oriya"], "india"),
    ("pa", &["pan", "punjabi", "bhangra"], "india"),
    ("pl", &["pol", "polish"], "europe"),
    ("pt", &["por", "portuguese", "mpb", "sertanejo"], "latin"),
    ("ro", &["ron", "rum", "romanian"], "europe"),
    ("ru", &["rus", "russian"], "russia"),
    ("sa", &["san", "sanskrit"], "india"),
    ("sv", &["swe", "swedish"], "europe"),
    ("ta", &["tam", "tamil", "kollywood"], "india"),
    ("te", &["tel", "telugu", "tollywood"], "india"),
    ("th", &["tha", "thai"], "thailand"),
    ("tr", &["tur", "turkish"], "turkey"),
    ("uk", &["ukr", "ukrainian"], "russia"),
    ("ur", &["urd", "urdu"], "india"),
    ("vi", &["vie", "vietnamese"], "vietnam"),
    ("zh", &["zho", "chi", "chinese", "mandarin", "cantonese", "c-pop", "mandopop", "cantopop"], "china"),
];

/// The first two letters of an ISRC: where a recording was registered.
const COUNTRIES: &[(&str, &[&str])] = &[
    ("english", &["US", "QM", "QZ", "QT", "GB", "GX", "UK", "CA", "CB", "AU", "IE", "NZ", "JM"]),
    ("india", &["IN", "PK", "BD", "LK", "NP"]),
    ("japan", &["JP"]),
    ("korea", &["KR", "KS"]),
    ("china", &["CN", "TW", "HK"]),
    ("latin", &["ES", "MX", "BR", "BX", "AR", "CO", "CL", "PE", "VE", "CU", "PR", "PT", "DO"]),
    (
        "europe",
        &[
            "DE", "FR", "FX", "IT", "NL", "SE", "NO", "DK", "FI", "BE", "AT", "CH", "PL", "CZ", "HU", "GR",
            "RO", "IS",
        ],
    ),
    ("russia", &["RU", "UA", "BY"]),
    ("turkey", &["TR"]),
    ("israel", &["IL"]),
    ("arabia", &["AE", "EG", "LB", "SA", "MA", "DZ", "TN", "IR"]),
    ("indonesia", &["ID", "MY"]),
    ("thailand", &["TH"]),
    ("vietnam", &["VN"]),
];

/// Genres that name a region but no language.
const REGIONAL: &[(&str, &str)] =
    &[("indian", "india"), ("desi", "india"), ("latin", "latin"), ("reggaeton", "latin")];

fn language(name: &str) -> Option<&'static str> {
    // "en-US", "eng/hin" and "English; Hindi": the first one.
    let word = name.split([';', ',', '/', '\\', '|', '\0']).next()?.trim().to_lowercase();
    let find = |word: &str| LANGUAGES.iter().find(|(code, names, _)| *code == word || names.contains(&word));
    find(&word).or_else(|| find(word.split(['-', '_', ' ']).next()?)).map(|(code, ..)| *code)
}

fn home(language: &str) -> Option<&'static str> {
    LANGUAGES.iter().find(|(code, ..)| *code == language).map(|(.., region)| *region)
}

fn country(isrc: &str) -> Option<&'static str> {
    let code: String = isrc.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
    if code.len() != 12 {
        return None;
    }
    COUNTRIES.iter().find(|(_, codes)| codes.contains(&&code[..2])).map(|(region, _)| *region)
}

/// "Rap/Hip Hop" is "rap" and "hip hop"; "Indian Music" is "indian".
fn genres(traits: &Traits) -> Vec<String> {
    let mut found: Vec<String> = traits
        .genres
        .iter()
        .flat_map(|g| g.split(['/', ';', ',', '|', '\0']))
        .map(|g| g.trim().to_lowercase())
        .map(|g| g.strip_suffix(" music").map(Into::into).unwrap_or(g))
        .filter(|g| !g.is_empty() && !["other", "unknown", "misc", "music"].contains(&g.as_str()))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// What the letters of a title tell: a language, or only a region.
fn script(title: &str) -> (Option<&'static str>, Option<&'static str>) {
    let of = |c: char| {
        Some(match c as u32 {
            0x0400..=0x052f => (None, "russia"),
            0x0590..=0x05ff => (Some("he"), "israel"),
            0x0600..=0x06ff => (None, "arabia"),
            0x0900..=0x097f => (None, "india"),
            0x0980..=0x09ff => (Some("bn"), "india"),
            0x0a00..=0x0a7f => (Some("pa"), "india"),
            0x0a80..=0x0aff => (Some("gu"), "india"),
            0x0b80..=0x0bff => (Some("ta"), "india"),
            0x0c00..=0x0c7f => (Some("te"), "india"),
            0x0c80..=0x0cff => (Some("kn"), "india"),
            0x0d00..=0x0d7f => (Some("ml"), "india"),
            0x0e00..=0x0e7f => (Some("th"), "thailand"),
            0x3040..=0x30ff => (Some("ja"), "japan"),
            0xac00..=0xd7af => (Some("ko"), "korea"),
            _ => return None,
        })
    };
    title.chars().find_map(of).map_or((None, None), |(language, region)| (language, Some(region)))
}

/// The song without its version: "Mera Dil (From "Film")" and "Mera Dil - Remastered 2006" are one.
fn song_name(title: &str) -> String {
    let short = title.split(['(', '[']).next().unwrap_or(title);
    let short = short.split(" - ").next().unwrap_or(short);
    let name = plain(short);
    if name.is_empty() { plain(title) } else { name }
}

/// Counts names, and gives the one that most have.
#[derive(Default, Clone)]
struct Votes(HashMap<&'static str, f32>);

impl Votes {
    fn add(&mut self, name: &'static str, weight: f32) {
        *self.0.entry(name).or_default() += weight;
    }

    /// The name with at least `share` of `all`.
    fn winner(&self, all: f32, share: f32) -> Option<&'static str> {
        let best = self.0.iter().max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))?;
        (*best.1 >= share * all && *best.1 > 0.0).then_some(best.0)
    }

    fn total(&self) -> f32 {
        self.0.values().sum()
    }
}

/// Each track's language and region: its own, or else that of its album and its artists.
fn tongues(songs: &[Song], genres: &[Vec<String>]) -> Vec<(Option<&'static str>, Option<&'static str>)> {
    let mut languages = Vec::with_capacity(songs.len());
    let mut regions = Vec::with_capacity(songs.len());
    for (song, genres) in songs.iter().zip(genres) {
        let words = || genres.iter().flat_map(|g| g.split(' '));
        let by_genre = words().find_map(|w| language(w).filter(|_| w.len() > 3));
        let by_word = words().find_map(|w| REGIONAL.iter().find(|(name, _)| *name == w)).map(|(_, r)| *r);
        let (letters, letters_region) = script(&song.title);
        let region = letters_region.or(by_genre.and_then(home)).or(by_word).or(country(&song.traits.isrc));
        // Programs write "eng" into files when nobody chose a language.
        let tagged = language(&song.traits.language)
            .filter(|l| *l != "en" || matches!(region, None | Some("english" | "europe")));
        let own = letters.or(by_genre).or(tagged);
        languages.push(own);
        regions.push(region.or(own.and_then(home)));
    }

    let mut albums: HashMap<&str, (f32, Votes)> = HashMap::new();
    let mut artists: HashMap<i64, (f32, Votes, Votes)> = HashMap::new();
    for (i, song) in songs.iter().enumerate() {
        if !song.album.is_empty() {
            let (tracks, votes) = albums.entry(&song.album).or_default();
            *tracks += 1.0;
            languages[i].iter().for_each(|l| votes.add(l, 1.0));
        }
        for artist in &song.artists {
            let (tracks, language, region) = artists.entry(*artist).or_default();
            *tracks += 1.0;
            languages[i].iter().for_each(|l| language.add(l, 1.0));
            regions[i].iter().for_each(|r| region.add(r, 1.0));
        }
    }
    let found = songs.iter().enumerate().map(|(i, song)| {
        let by_album = || {
            let (tracks, votes) = albums.get(song.album.as_str())?;
            votes.winner(*tracks, 0.5)
        };
        // Most singers of one language have a few songs in another, so this takes many tracks.
        let by_artists = || {
            let mut sum = Votes::default();
            for artist in &song.artists {
                let (tracks, votes, _) = &artists[artist];
                if votes.total() >= 3.0 && votes.total() >= 0.3 * tracks {
                    votes.winner(votes.total(), 0.75).into_iter().for_each(|l| sum.add(l, 1.0));
                }
            }
            sum.winner(sum.total(), 0.6)
        };
        let language = languages[i].or_else(by_album).or_else(by_artists);
        // An old recording may have been registered again elsewhere, so the artists count more.
        let mut region = Votes::default();
        regions[i].iter().for_each(|r| region.add(r, 1.0));
        for artist in &song.artists {
            let (_, _, votes) = &artists[artist];
            for (name, count) in &votes.0 {
                region.add(name, 1.5 * count / votes.total() / song.artists.len() as f32);
            }
        }
        (language, language.and_then(home).or(region.winner(region.total(), 0.0)))
    });
    found.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_read_from_many_tags() {
        assert_eq!(language("eng"), Some("en"));
        assert_eq!(language("en-US"), Some("en"));
        assert_eq!(language("Hindi; English"), Some("hi"));
        assert_eq!(language("und"), None);
        assert_eq!(language(""), None);
        assert_eq!(country("IN-H10-12-34567"), Some("india"));
        assert_eq!(country("QZ1234567890"), Some("english"));
        assert_eq!(country("IN"), None);
        assert_eq!(country("ÄÖ1234567890"), None);
        assert_eq!(script("मेरा").1, Some("india"));
    }

    #[test]
    fn languages_have_names() {
        assert_eq!(
            ["hi", "es", "ta", "th", "xx"].map(language_name),
            ["Hindi", "Spanish", "Tamil", "Thai", "Xx"]
        );
        assert!(LANGUAGES.iter().all(|(code, ..)| language_name(code).len() > 3));
    }
}
