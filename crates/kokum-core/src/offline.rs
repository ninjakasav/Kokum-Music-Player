//! Which tracks should have a copy on this computer, and what is to do for that. No files and no network
//! here: `library/offline.rs` does what this decides.

use std::collections::{HashMap, HashSet};

/// A track, by its source and its id there.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub source: i64,
    pub remote_id: String,
}

/// What the user can keep offline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    /// By its id in the library.
    Track(i64),
    /// All of its tracks, also those that are added later.
    Album { name: String, artist: String },
    /// The same, by its id.
    Playlist(i64),
}

/// A track that the user wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub key: Key,
    /// As the source has it now, if it tells versions apart.
    pub version: Option<String>,
}

/// A copy that is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub key: Key,
    pub size: u64,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub delete: Vec<Key>,
    /// In this order. An older copy stays until the new one is there.
    pub fetch: Vec<Key>,
    /// The bytes that are left for new copies; `None` for any number.
    pub room: Option<u64>,
    /// Wanted, but there is no room for them.
    pub left_out: usize,
}

/// What to do so that every wanted track has a copy, as far as `limit` lets it. The first ones come first;
/// one that is wanted twice counts once.
pub fn plan(wanted: &[Wanted], there: &[Kept], limit: Option<u64>) -> Plan {
    let copies: HashMap<&Key, &Kept> = there.iter().map(|k| (&k.key, k)).collect();
    let mut seen = HashSet::new();
    let wanted: Vec<_> = wanted.iter().filter(|w| seen.insert(&w.key)).collect();

    let (mut used, mut full) = (0u64, false);
    let mut staying = HashSet::new();
    for copy in wanted.iter().filter_map(|w| copies.get(&w.key)) {
        // After the first that doesn't fit, smaller ones don't jump the queue.
        full = full || limit.is_some_and(|limit| used + copy.size > limit);
        if !full {
            used += copy.size;
            staying.insert(&copy.key);
        }
    }
    let room = limit.map(|limit| limit - used);
    let mut plan = Plan { room, ..Plan::default() };
    plan.delete = there.iter().filter(|k| !staying.contains(&k.key)).map(|k| k.key.clone()).collect();
    for track in wanted {
        let current = copies.get(&track.key).filter(|_| staying.contains(&track.key));
        if current.is_some_and(|copy| !is_outdated(copy, track)) {
            continue;
        }
        if full || room == Some(0) {
            plan.left_out += usize::from(current.is_none());
        } else {
            plan.fetch.push(track.key.clone());
        }
    }
    plan
}

/// Without a version nobody can tell.
fn is_outdated(copy: &Kept, track: &Wanted) -> bool {
    copy.version.as_ref().zip(track.version.as_ref()).is_some_and(|(old, new)| old != new)
}

/// How good new copies are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Quality {
    /// The file as it is.
    #[default]
    Original,
    /// No more than this many kbit/s; the server makes larger files smaller.
    Limited(u32),
}

impl Quality {
    /// As it is saved. Something unknown is the default.
    pub fn named(name: &str) -> Self {
        name.parse().ok().filter(|kbps| (32..=320).contains(kbps)).map_or(Self::Original, Self::Limited)
    }

    pub fn name(self) -> String {
        match self {
            Self::Original => "original".into(),
            Self::Limited(kbps) => kbps.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: &str) -> Key {
        Key { source: 1, remote_id: id.into() }
    }

    /// Such as "a b:2" for the second version of b.
    fn wanted(tracks: &str) -> Vec<Wanted> {
        let track = |text: &str| {
            let (id, version) = text.split_once(':').map_or((text, None), |(id, v)| (id, Some(v.into())));
            Wanted { key: key(id), version }
        };
        tracks.split_whitespace().map(track).collect()
    }

    /// Each takes 10 bytes.
    fn there(tracks: &str) -> Vec<Kept> {
        wanted(tracks).into_iter().map(|w| Kept { key: w.key, size: 10, version: w.version }).collect()
    }

    /// What is deleted, fetched and left out.
    fn planned(want: &str, have: &str, limit: Option<u64>) -> (String, String, usize) {
        let plan = plan(&wanted(want), &there(have), limit);
        let names = |keys: Vec<Key>| keys.iter().map(|k| k.remote_id.as_str()).collect::<Vec<_>>().join(" ");
        (names(plan.delete), names(plan.fetch), plan.left_out)
    }

    fn todo(delete: &str, fetch: &str, left_out: usize) -> (String, String, usize) {
        (delete.into(), fetch.into(), left_out)
    }

    #[test]
    fn what_is_missing_is_fetched_and_what_nobody_wants_is_deleted() {
        assert_eq!(planned("", "", None), todo("", "", 0));
        assert_eq!(planned("b a", "", None), todo("", "b a", 0));
        assert_eq!(planned("a b", "a b", None), todo("", "", 0));
        assert_eq!(planned("a b c", "x b", None), todo("x", "a c", 0));
        assert_eq!(planned("", "a b", None), todo("a b", "", 0));
        // As a track of its own, and with its album.
        assert_eq!(planned("a b a", "", None), todo("", "a b", 0));
    }

    #[test]
    fn a_new_version_replaces_the_copy() {
        assert_eq!(planned("a:2 b:1", "a:1 b:1", None), todo("", "a", 0));
        // Not every source has versions.
        assert_eq!(planned("a b:1", "a:1 b", None), todo("", "", 0));
        // It isn't left out, because the old one is there.
        assert_eq!(planned("a:2", "a:1", Some(10)), todo("", "", 0));
    }

    #[test]
    fn the_limit_holds_and_the_first_ones_come_first() {
        assert_eq!(planned("a b c", "a", Some(25)), todo("", "b c", 0));
        assert_eq!(planned("a b c", "a b", Some(20)), todo("", "", 1));
        // Lowered.
        assert_eq!(planned("a b c", "c b a", Some(15)), todo("c b", "", 2));
        assert_eq!(planned("a b", "a", Some(0)), todo("a", "", 2));
        assert_eq!(planned("a", "x", Some(10)), todo("x", "a", 0));
        assert_eq!(plan(&wanted("a b"), &there("a"), Some(25)).room, Some(15));
        assert_eq!(plan(&wanted("a b"), &there("a"), None).room, None);
        let large = Kept { size: 30, ..there("a").remove(0) };
        let small = there("b").remove(0);
        let plan = plan(&wanted("a b"), &[large, small], Some(20));
        assert_eq!((plan.delete.len(), plan.left_out), (2, 2));
    }

    #[test]
    fn sources_do_not_mix() {
        let other = Kept { key: Key { source: 2, remote_id: "a".into() }, size: 1, version: None };
        let plan = plan(&wanted("a"), std::slice::from_ref(&other), None);
        assert_eq!((plan.delete, plan.fetch), (vec![other.key], vec![key("a")]));
    }

    #[test]
    fn a_quality_survives_saving_and_reading() {
        for quality in [Quality::Original, Quality::Limited(192)] {
            assert_eq!(Quality::named(&quality.name()), quality);
        }
        assert_eq!(Quality::named("from the future"), Quality::Original);
        assert_eq!(Quality::named("0"), Quality::Original);
    }
}
