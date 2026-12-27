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

/// Whether tracks that were there before are in another order now. What was only added or removed
/// doesn't count.
fn reordered(base: &[String], now: &[String]) -> bool {
    let (b, n) = (Counts::of(base), Counts::of(now));
    let common = |list: &[String]| {
        let mut seen = Counts::default();
        let kept = list.iter().filter(|id| seen.add(id) <= b.get(id).min(n.get(id)));
        kept.cloned().collect::<Vec<_>>()
    };
    common(base) != common(now)
}

/// Takes over what changed on both sides since `base`. When both did, the server's order counts and
/// tracks added here come last, unless only the order here is a new one.
pub fn merge(base: &[String], local: &[String], remote: &[String]) -> Vec<String> {
    if local == base {
        return remote.to_vec();
    }
    if remote == base {
        return local.to_vec();
    }
    let (b, l, r) = (Counts::of(base), Counts::of(local), Counts::of(remote));
    let sorted_here = reordered(base, local);
    let target = |id: &str| match l.get(id).cmp(&b.get(id)) {
        // Added on both sides, it is still one addition.
        Ordering::Greater => l.get(id).max(r.get(id)),
        Ordering::Less => l.get(id).min(r.get(id)),
        // The server gets a new order by adding tracks again and then removing the old ones. Had that
        // been interrupted, it has them twice.
        Ordering::Equal if sorted_here && b.get(id) > 0 => r.get(id).min(b.get(id)),
        Ordering::Equal => r.get(id),
    };
    let mut merged: Vec<&String> = Vec::new();
    let mut used = Counts::default();
    let (first, second) =
        if sorted_here && !reordered(base, remote) { (local, remote) } else { (remote, local) };
    for id in first.iter().chain(second) {
        if used.get(id) < target(id) {
            used.add(id);
            merged.push(id);
        }
    }
    merged.into_iter().cloned().collect()
}

/// Moves the track in row `from` to row `to`. `rows` are the places of the entries that are shown: the
/// library may miss some tracks for a while, and those stay where they are.
pub fn move_entry(entries: &mut Vec<Entry>, rows: &[usize], from: usize, to: usize) -> bool {
    let (Some(&old), Some(&new)) = (rows.get(from), rows.get(to)) else { return false };
    let entry = entries.remove(old);
    // Taking it out has moved up what comes after it, so this is behind that row when it goes down,
    // and before it when it goes up.
    entries.insert(new, entry);
    true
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
    fn a_new_order_survives_the_servers_changes() {
        // Sorted here, while the server added, removed, or did both.
        assert_eq!(merged("abc", "cab", "abcd"), "cabd");
        assert_eq!(merged("abc", "cab", "dabc"), "cabd");
        assert_eq!(merged("abc", "cab", "ac"), "ca");
        assert_eq!(merged("abcd", "dcxba", "abdy"), "dxbay");
        // Sorted on both sides, the server's order counts.
        assert_eq!(merged("abc", "cab", "bac"), "bac");
        // Sorted only there.
        assert_eq!(merged("abc", "abcx", "cba"), "cbax");
        // Repeated tracks.
        assert_eq!(merged("aba", "aab", "abac"), "aabc");
    }

    #[test]
    fn an_interrupted_change_on_the_server_leaves_no_copies() {
        // From "abc" to "cab": it has added a and b, but not removed the old ones.
        assert_eq!(merged("abc", "cab", "abcab"), "cab");
        assert_eq!(merged("abc", "cab", "abca"), "cab");
        // A track that is really new there may be in it twice.
        assert_eq!(merged("abc", "cab", "abcdd"), "cabdd");
    }

    #[test]
    fn rows_move_and_hidden_tracks_stay() {
        // Capitals are missing in the library, and aren't shown.
        let moved = |text: &str, from, to| {
            let mut entries: Vec<Entry> = text.chars().map(|c| (1, c.to_string())).collect();
            let shown = text.chars().enumerate().filter(|(_, c)| c.is_lowercase());
            let rows: Vec<_> = shown.map(|(i, _)| i).collect();
            let done = move_entry(&mut entries, &rows, from, to);
            done.then(|| entries.into_iter().map(|e| e.1).collect::<String>())
        };
        assert_eq!(moved("abcd", 0, 3).unwrap(), "bcda");
        assert_eq!(moved("abcd", 3, 0).unwrap(), "dabc");
        assert_eq!(moved("abcd", 1, 2).unwrap(), "acbd");
        assert_eq!(moved("abcd", 2, 2).unwrap(), "abcd");
        // A track that is there twice moves by its row, not by its name.
        assert_eq!(moved("aba", 2, 1).unwrap(), "aab");
        assert_eq!(moved("aXbYc", 0, 1).unwrap(), "XbaYc");
        assert_eq!(moved("aXbYc", 2, 0).unwrap(), "caXbY");
        assert_eq!(moved("abc", 3, 0), None);
        assert_eq!(moved("abc", 0, 3), None);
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
