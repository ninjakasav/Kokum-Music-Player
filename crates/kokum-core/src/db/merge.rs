//! Brings two versions of a playlist together.

use std::cmp::Ordering;
use std::collections::HashMap;

/// A track of a master playlist: its source and its id there.
pub type Entry = (i64, String);

/// Counts equal ids: a playlist may hold a track several times.
#[derive(Default)]
struct Counts<'a>(HashMap<&'a str, usize>);

impl<'a> Counts<'a> {
    fn of(ids: impl IntoIterator<Item = &'a String>) -> Self {
        let mut counts = Self::default();
        for id in ids {
            counts.add(id);
        }
        counts
    }

    /// Returns the new count.
    fn add(&mut self, id: &'a str) -> usize {
        let count = self.0.entry(id).or_default();
        *count += 1;
        *count
    }

    fn get(&self, id: &str) -> usize {
        self.0.get(id).copied().unwrap_or(0)
    }
}

/// Takes over what changed on both sides since `base`. When both did, the server's order counts and
/// tracks added here come last.
pub fn merge(base: &[String], local: &[String], remote: &[String]) -> Vec<String> {
    if local == base {
        return remote.to_vec();
    }
    if remote == base {
        return local.to_vec();
    }
    let (b, l, r) = (Counts::of(base), Counts::of(local), Counts::of(remote));
    let target = |id: &str| match l.get(id).cmp(&b.get(id)) {
        // Added on both sides, it is still one addition.
        Ordering::Greater => l.get(id).max(r.get(id)),
        Ordering::Less => l.get(id).min(r.get(id)),
        Ordering::Equal => r.get(id),
    };
    let mut merged: Vec<&String> = Vec::new();
    let mut used = Counts::default();
    for id in remote.iter().chain(local) {
        if used.get(id) < target(id) {
            used.add(id);
            merged.push(id);
        }
    }
    merged.into_iter().cloned().collect()
}

/// Makes `wanted` the source's tracks. Those of other sources stay where they are, and so do the
/// source's places; new tracks follow the one they come after, or go to the end.
pub fn interleave(master: &[Entry], source: i64, wanted: &[String]) -> Vec<Entry> {
    let had = Counts::of(master.iter().filter(|e| e.0 == source).map(|e| &e.1));
    let wants = Counts::of(wanted);
    // Tracks that are there already, each with the new ones that come after it.
    let mut kept: Vec<(&String, Vec<&String>)> = Vec::new();
    let mut leading = Vec::new();
    let mut seen = Counts::default();
    for id in wanted {
        if seen.add(id) <= had.get(id) {
            kept.push((id, Vec::new()));
        } else {
            kept.last_mut().map_or(&mut leading, |(_, new)| new).push(id);
        }
    }
    let trailing = std::mem::take(kept.last_mut().map_or(&mut leading, |(_, new)| new));
    let entry = |id: &String| (source, id.clone());
    let mut out: Vec<Entry> = Vec::with_capacity(master.len() + wanted.len());
    let (mut seen, mut kept) = (Counts::default(), kept.into_iter());
    for old in master {
        if old.0 != source {
            out.push(old.clone());
        } else if seen.add(&old.1) <= wants.get(&old.1)
            && let Some((id, new)) = kept.next()
        {
            out.extend(leading.drain(..).map(entry));
            out.push(entry(id));
            out.extend(new.into_iter().map(entry));
        }
    }
    out.extend(trailing.into_iter().map(entry));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(text: &str) -> Vec<String> {
        text.chars().map(String::from).collect()
    }

    fn merged(base: &str, local: &str, remote: &str) -> String {
        merge(&ids(base), &ids(local), &ids(remote)).concat()
    }

    #[test]
    fn both_sides_keep_their_changes() {
        // Only one side changed, its order included.
        assert_eq!(merged("abc", "abc", "cb"), "cb");
        assert_eq!(merged("abc", "cba", "abc"), "cba");
        // Both added, removed, and moved.
        assert_eq!(merged("abc", "abcx", "abcy"), "abcyx");
        assert_eq!(merged("abc", "bc", "ab"), "b");
        assert_eq!(merged("abc", "acx", "cba"), "cax");
        // The same change on both sides is one change.
        assert_eq!(merged("ab", "abx", "abxy"), "abxy");
        assert_eq!(merged("ab", "a", "ac"), "ac");
        // Repeated tracks.
        assert_eq!(merged("aab", "ab", "aabc"), "abc");
        assert_eq!(merged("ab", "aba", "abc"), "abca");
        assert_eq!(merged("", "ab", "bc"), "bca");
    }

    #[test]
    fn other_sources_keep_their_places() {
        // Digits are another source's tracks.
        let placed = |master: &str, wanted: &str| {
            let source = |c: char| if c.is_ascii_digit() { 2 } else { 1 };
            let master: Vec<_> = master.chars().map(|c| (source(c), c.to_string())).collect();
            let out = interleave(&master, 1, &ids(wanted));
            out.into_iter().map(|e| e.1).collect::<String>()
        };
        assert_eq!(placed("a1b2c", "abc"), "a1b2c");
        assert_eq!(placed("a1b2c", "ac"), "a12c");
        assert_eq!(placed("a1b2c", "cba"), "c1b2a");
        assert_eq!(placed("a1b2", "abx"), "a1b2x");
        assert_eq!(placed("a1b2", "axb"), "ax1b2");
        assert_eq!(placed("1a2", "xa"), "1xa2");
        assert_eq!(placed("12", "ab"), "12ab");
        assert_eq!(placed("a1b", ""), "1");
        assert_eq!(placed("a1a", "aaa"), "a1aa");
    }
}
