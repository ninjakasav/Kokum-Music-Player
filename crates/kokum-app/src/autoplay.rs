//! Decides which queues Autoplay makes, when they need more tracks, and what those should go with.

use std::collections::HashSet;

use kokum_core::{LibraryTrack, TrackQuery};
use serde::{Deserialize, Serialize};

/// With fewer tracks to come, more are added.
const AHEAD: usize = 5;
const BATCH: usize = 10;
/// For a queue that has only the track the user picked.
const FIRST_BATCH: usize = 20;
/// The latest tracks of the user's that the music follows.
const SEEDS: usize = 5;
/// Tracks that aren't repeated.
const REMEMBERED: usize = 500;

#[derive(Default)]
pub struct Autoplay {
    /// It makes this queue. Others play in their own order, and end.
    on: bool,
    /// Being looked for.
    pub pending: bool,
    /// What the user chose and heard since they last started something, oldest first. The music
    /// follows only this, or it would drift away with every track.
    chosen: Vec<i64>,
    /// What played since the start of Kokum, oldest first.
    heard: Vec<i64>,
    /// Sent to the player, which refuses them if the queue has changed.
    offered: Vec<i64>,
    /// What Autoplay added since the user last started something.
    added: HashSet<i64>,
}

/// What it needs to go on after a restart of Kokum. Empty for a queue that it doesn't make.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    on: bool,
    chosen: Vec<i64>,
    added: Vec<i64>,
}

#[derive(Debug, PartialEq)]
pub struct Request {
    /// Newest first.
    pub seeds: Vec<i64>,
    pub heard: Vec<i64>,
    /// The end of the queue. Has it changed, the answer is too late.
    pub after: i64,
    pub count: usize,
}

/// Whether a list is meant to be heard as it is, and nothing else after it. In the others, a track is
/// only where the music begins: their order, such as the alphabet, says nothing about what goes together.
pub fn has_an_order(list: &TrackQuery) -> bool {
    match list {
        TrackQuery::Album { .. }
        | TrackQuery::Artist(_)
        | TrackQuery::Genre(_)
        | TrackQuery::Playlist(_)
        | TrackQuery::Smart(_)
        | TrackQuery::Offline
        | TrackQuery::Favorites => true,
        TrackQuery::All
        | TrackQuery::RecentlyPlayed
        | TrackQuery::MostPlayed
        | TrackQuery::RecentlyAdded
        | TrackQuery::Random
        | TrackQuery::Similar(_)
        | TrackQuery::Search(_) => false,
    }
}

impl Autoplay {
    /// The user plays something else. `on`: from a list without an order.
    pub fn restart(&mut self, on: bool) {
        self.on = on;
        self.chosen.clear();
        self.offered.clear();
        self.added.clear();
    }

    pub fn save(&self) -> Saved {
        if !self.on {
            return Saved::default();
        }
        let mut added: Vec<_> = self.added.iter().copied().collect();
        added.sort_unstable();
        // Only the newest of them are ever looked at.
        let old = self.chosen.len().saturating_sub(REMEMBERED);
        Saved { on: true, chosen: self.chosen[old..].to_vec(), added }
    }

    pub fn restore(&mut self, saved: Saved) {
        self.restart(saved.on);
        self.chosen = saved.chosen;
        self.added = saved.added.into_iter().collect();
    }

    /// `skipped` is a track that the user left early.
    pub fn started(&mut self, id: i64, skipped: Option<i64>) {
        if let Some(skipped) = skipped.filter(|s| *s != id) {
            self.chosen.retain(|c| *c != skipped);
        }
        self.heard.retain(|h| *h != id);
        self.heard.push(id);
        if self.heard.len() > REMEMBERED {
            self.heard.remove(0);
        }
        if !self.added.contains(&id) {
            self.chosen.retain(|c| *c != id);
            self.chosen.push(id);
        }
    }

    pub fn offered(&mut self, tracks: &[LibraryTrack]) {
        self.offered = tracks.iter().map(|t| t.id).collect();
    }

    /// The queue has changed, perhaps by what was offered.
    pub fn queue_changed(&mut self, queue: &[LibraryTrack]) {
        let start = queue.len().saturating_sub(self.offered.len());
        if queue[start..].iter().map(|t| t.id).eq(self.offered.iter().copied()) {
            self.added.extend(self.offered.drain(..));
        }
    }

    /// The user wants this one, too.
    pub fn adopt(&mut self, id: i64) {
        self.added.remove(&id);
    }

    /// The tracks to come that nobody chose. `queue` begins with the current one.
    pub fn waiting(&self, queue: &[LibraryTrack]) -> Vec<i64> {
        queue.iter().skip(1).map(|t| t.id).filter(|id| self.added.contains(id)).collect()
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// What to look for now, if anything. A queue that `repeats` doesn't end, but it needs something
    /// to repeat.
    pub fn request(&self, queue: &[LibraryTrack], repeats: bool) -> Option<Request> {
        let last = queue.last()?;
        let first = self.added.is_empty();
        if repeats && !first {
            return None;
        }
        if !self.on || self.pending || queue.len() > AHEAD || queue.iter().any(LibraryTrack::is_radio) {
            return None;
        }
        let to_come = queue.iter().skip(1).rev().map(|t| t.id).filter(|id| !self.added.contains(id));
        let mut seeds: Vec<i64> = to_come.chain(self.chosen.iter().rev().copied()).take(SEEDS).collect();
        if seeds.is_empty() {
            // The user skipped all they chose; better go with what plays than stop.
            seeds.push(last.id);
        }
        let heard = self.heard.iter().copied().chain(queue.iter().map(|t| t.id)).collect();
        Some(Request { seeds, heard, after: last.id, count: if first { FIRST_BATCH } else { BATCH } })
    }
}

#[cfg(test)]
mod tests {
    use kokum_core::Station;

    use super::*;

    fn queue(ids: &[i64]) -> Vec<LibraryTrack> {
        ids.iter().map(|&id| LibraryTrack { id, source_id: 1, ..LibraryTrack::default() }).collect()
    }

    #[test]
    fn follows_only_what_the_user_chose() {
        let mut auto = Autoplay::default();
        auto.restart(true);
        auto.started(1, None);
        assert_eq!(auto.request(&queue(&[1, 2, 3, 4, 5, 6]), false), None);
        let request = auto.request(&queue(&[1, 2, 3]), false).unwrap();
        assert_eq!((request.seeds, request.after), (vec![3, 2, 1], 3));

        auto.offered(&queue(&[7, 8]));
        // The player refused them, and the user added one of them.
        auto.queue_changed(&queue(&[3, 7]));
        assert!(auto.waiting(&queue(&[3, 7])).is_empty());
        auto.offered(&queue(&[7, 8]));
        auto.queue_changed(&queue(&[3, 7, 8]));
        assert_eq!(auto.waiting(&queue(&[3, 7, 8])), [7, 8]);
        auto.started(2, None);
        // Left early, so it isn't what the user wants to hear.
        auto.started(3, Some(2));
        auto.started(7, None);
        let request = auto.request(&queue(&[7, 8]), false).unwrap();
        assert_eq!((request.seeds, request.heard), (vec![3, 1], vec![1, 2, 3, 7, 7, 8]));

        auto.restart(true);
        auto.started(9, None);
        assert_eq!(auto.request(&queue(&[9]), false).unwrap().seeds, [9]);
        auto.pending = true;
        assert_eq!(auto.request(&queue(&[9]), false), None);
    }

    #[test]
    fn it_goes_on_after_a_restart() {
        let mut auto = Autoplay::default();
        auto.restart(true);
        auto.started(1, None);
        auto.offered(&queue(&[2, 3]));
        auto.queue_changed(&queue(&[1, 2, 3]));
        let mut again = Autoplay::default();
        again.restore(auto.save());
        assert_eq!(again.waiting(&queue(&[1, 2, 3])), [2, 3]);
        assert_eq!(again.request(&queue(&[1, 2, 3]), false).unwrap().seeds, [1]);
        auto.restart(false);
        auto.started(1, None);
        assert_eq!(auto.save(), Saved::default());
    }

    #[test]
    fn a_repeating_queue_is_filled_once() {
        let mut auto = Autoplay::default();
        auto.restart(true);
        auto.started(1, None);
        assert_eq!(auto.request(&queue(&[1]), true).unwrap().count, FIRST_BATCH);
        auto.offered(&queue(&[2, 3]));
        auto.queue_changed(&queue(&[1, 2, 3]));
        assert_eq!(auto.request(&queue(&[1, 2, 3]), true), None);
        assert_eq!(auto.request(&queue(&[1, 2, 3]), false).unwrap().count, BATCH);
    }

    #[test]
    fn lists_that_belong_together_have_an_order() {
        let album = TrackQuery::Album { name: "A".into(), artist: "B".into() };
        let (artist, genre) = (TrackQuery::Artist("a".into()), TrackQuery::Genre("G".into()));
        let lists =
            [album, artist, genre, TrackQuery::Playlist(1), TrackQuery::Smart(1), TrackQuery::Favorites];
        assert!(lists.iter().all(has_an_order));
        let others = [
            TrackQuery::All,
            TrackQuery::Random,
            TrackQuery::Similar(1),
            TrackQuery::RecentlyPlayed,
            TrackQuery::MostPlayed,
            TrackQuery::RecentlyAdded,
            TrackQuery::Search("s".into()),
        ];
        assert!(!others.iter().any(has_an_order));
    }

    #[test]
    fn stays_out_of_the_radio() {
        let mut auto = Autoplay::default();
        auto.restart(true);
        assert_eq!(auto.request(&[], false), None);
        let station = Station { id: 1, name: "S".into(), url: "http://s.test/".into(), picture: None };
        assert_eq!(auto.request(&[station.track()], false), None);
        auto.restart(false);
        assert_eq!(auto.request(&queue(&[1]), false), None);
    }
}
