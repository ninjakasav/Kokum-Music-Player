use kokum_core::LibraryTrack;
use rand::seq::SliceRandom;

use crate::Snapshot;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// The tracks, and the order they play in.
#[derive(Default)]
pub struct Queue {
    tracks: Vec<LibraryTrack>,
    /// Indices into `tracks`.
    order: Vec<usize>,
    /// Index into `order`.
    position: usize,
    shuffle: bool,
    pub repeat: Repeat,
}

impl Queue {
    /// No tracks, but the same modes.
    pub fn emptied(other: &Self) -> Self {
        Self { shuffle: other.shuffle, repeat: other.repeat, ..Self::default() }
    }

    pub fn set(&mut self, tracks: Vec<LibraryTrack>, index: usize) {
        self.order = (0..tracks.len()).collect();
        self.position = index.min(tracks.len().saturating_sub(1));
        self.tracks = tracks;
        if self.shuffle {
            self.set_shuffle(true);
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            tracks: self.tracks.iter().map(|t| t.id).collect(),
            order: self.order.clone(),
            position: self.position,
            shuffle: self.shuffle,
        }
    }

    /// Returns whether the current track is still the same one.
    pub fn restore(&mut self, snapshot: Snapshot, tracks: Vec<Option<LibraryTrack>>) -> bool {
        self.shuffle = snapshot.shuffle;
        let gone: Vec<_> = tracks.iter().map(Option::is_none).collect();
        self.tracks = tracks.into_iter().map(Option::unwrap_or_default).collect();
        let mut places = snapshot.order.clone();
        places.sort_unstable();
        let valid = places.into_iter().eq(0..self.tracks.len());
        self.order = if valid { snapshot.order } else { (0..self.tracks.len()).collect() };
        self.position = snapshot.position.min(self.tracks.len().saturating_sub(1));
        let current_gone = self.remove(&gone);
        if self.position >= self.len() {
            self.position = 0;
        }
        valid && !current_gone
    }

    /// Puts tracks after the current one, or at the end.
    pub fn add(&mut self, tracks: Vec<LibraryTrack>, next: bool) {
        let count = tracks.len();
        let current = self.order.get(self.position).copied();
        let (index, position) = match current {
            Some(current) if next => (current + 1, self.position + 1),
            _ => (self.tracks.len(), self.order.len()),
        };
        for i in self.order.iter_mut().filter(|i| **i >= index) {
            *i += count;
        }
        self.order.splice(position..position, index..index + count);
        self.tracks.splice(index..index, tracks);
    }

    /// The track that plays last.
    pub fn last(&self) -> Option<&LibraryTrack> {
        self.at(self.order.len().checked_sub(1)?)
    }

    /// Takes out a source's tracks; see [`remove`](Self::remove).
    pub fn remove_source(&mut self, source_id: i64) -> bool {
        let gone: Vec<_> = self.tracks.iter().map(|t| t.source_id == source_id).collect();
        self.remove(&gone)
    }

    /// Takes these tracks out of what is still to come.
    pub fn remove_upcoming(&mut self, ids: &[i64]) {
        let mut gone = vec![false; self.tracks.len()];
        for &i in self.order.iter().skip(self.position + 1) {
            gone[i] = ids.contains(&self.tracks[i].id);
        }
        self.remove(&gone);
    }

    /// Moves the track that comes `from` places after the current one, if it is still this one. The
    /// current track stays the current one.
    pub fn move_upcoming(&mut self, id: i64, from: usize, to: usize) -> bool {
        let (old, new) = (self.position + from, self.position + to);
        if from == 0 || to == 0 || new >= self.len() || self.at(old).is_none_or(|t| t.id != id) {
            return false;
        }
        if self.shuffle {
            let index = self.order.remove(old);
            self.order.insert(new, index);
        } else {
            // The order is that of the tracks, and has to stay so when shuffling begins and ends.
            let track = self.tracks.remove(old);
            self.tracks.insert(new, track);
        }
        true
    }

    /// Returns whether the current track was one of them; the position is then that of the track
    /// that came after it.
    fn remove(&mut self, gone: &[bool]) -> bool {
        let gone = |i: usize| gone[i];
        let current_gone = self.order.get(self.position).is_some_and(|&i| gone(i));
        let before = self.order.iter().take(self.position).filter(|&&i| gone(i)).count();
        // Where each kept track ends up.
        let mut kept = 0;
        let moved: Vec<_> = (0..self.tracks.len())
            .map(|i| {
                let place = (!gone(i)).then_some(kept);
                kept += usize::from(place.is_some());
                place
            })
            .collect();
        self.order = self.order.iter().filter_map(|&i| moved[i]).collect();
        let mut places = 0..;
        self.tracks.retain(|_| places.next().is_some_and(|i| !gone(i)));
        self.position -= before;
        current_gone
    }

    /// Keeps the current track; shuffling puts it first.
    pub fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
        let Some(&current) = self.order.get(self.position) else { return };
        self.order = (0..self.tracks.len()).collect();
        if on {
            self.order.swap(0, current);
            self.order[1..].shuffle(&mut rand::rng());
            self.position = 0;
        } else {
            self.position = current;
        }
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn current(&self) -> Option<&LibraryTrack> {
        self.at(self.position)
    }

    pub fn at(&self, position: usize) -> Option<&LibraryTrack> {
        self.order.get(position).map(|&i| &self.tracks[i])
    }

    pub fn move_to(&mut self, position: usize) {
        self.position = position;
    }

    pub fn position(&self) -> usize {
        self.position
    }

    /// Where playback goes when the track ends by itself.
    pub fn after_end(&self) -> Option<usize> {
        if self.repeat == Repeat::One { Some(self.position) } else { self.following() }
    }

    /// Where "next" goes; repeating one track doesn't hold it back.
    pub fn following(&self) -> Option<usize> {
        match self.position + 1 {
            next if next < self.order.len() => Some(next),
            _ if self.repeat != Repeat::Off && !self.order.is_empty() => Some(0),
            _ => None,
        }
    }

    pub fn preceding(&self) -> usize {
        match self.position.checked_sub(1) {
            Some(previous) => previous,
            None if self.repeat == Repeat::All => self.order.len().saturating_sub(1),
            None => 0,
        }
    }

    pub fn upcoming(&self, limit: usize) -> Vec<LibraryTrack> {
        self.order.iter().skip(self.position).take(limit).map(|&i| self.tracks[i].clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: i64) -> LibraryTrack {
        LibraryTrack { id, ..LibraryTrack::default() }
    }

    fn order(queue: &Queue) -> Vec<i64> {
        (0..queue.len()).map(|p| queue.at(p).unwrap().id).collect()
    }

    #[test]
    fn tracks_are_added_next_or_last() {
        let mut queue = Queue::default();
        queue.add(vec![track(1)], true);
        assert_eq!((order(&queue), queue.current().unwrap().id), (vec![1], 1));
        queue.set((1..=4).map(track).collect(), 1);
        queue.add(vec![track(8)], true);
        queue.add(vec![track(9)], false);
        assert_eq!(order(&queue), [1, 2, 8, 3, 4, 9]);
        assert_eq!(queue.current().unwrap().id, 2);

        // Shuffled, they still come next and last, and keep their places without shuffling.
        queue.set_shuffle(true);
        queue.move_to(3);
        let current = queue.current().unwrap().id;
        queue.add(vec![track(10)], true);
        queue.add(vec![track(11)], false);
        let shuffled = order(&queue);
        assert_eq!((shuffled[3], shuffled[4], shuffled[7]), (current, 10, 11));
        let mut all = shuffled.clone();
        all.sort_unstable();
        assert_eq!(all, [1, 2, 3, 4, 8, 9, 10, 11]);
        queue.set_shuffle(false);
        let plain = order(&queue);
        assert_eq!(plain[queue.position()..][..2], [current, 10]);
        assert_eq!(plain.last(), Some(&11));
    }

    #[test]
    fn upcoming_tracks_move() {
        let mut queue = Queue::default();
        queue.set((1..=5).map(track).collect(), 1);
        assert!(queue.move_upcoming(5, 3, 1));
        assert_eq!((order(&queue), queue.current().unwrap().id), (vec![1, 2, 5, 3, 4], 2));
        assert!(queue.move_upcoming(5, 1, 2));
        // The current track, a place that doesn't exist, and a track that is elsewhere by now.
        for (id, from, to) in [(2, 0, 1), (3, 1, 0), (3, 1, 4), (9, 1, 2), (1, 9, 1)] {
            assert!(!queue.move_upcoming(id, from, to));
        }
        assert_eq!(order(&queue), [1, 2, 3, 5, 4]);

        // Shuffled, only this order changes; without, the other one is back.
        queue.set_shuffle(true);
        let mut shuffled = order(&queue);
        assert!(queue.move_upcoming(shuffled[4], 4, 1));
        let last = shuffled.remove(4);
        shuffled.insert(1, last);
        assert_eq!((order(&queue), queue.current().unwrap().id), (shuffled, 2));
        queue.set_shuffle(false);
        assert_eq!((order(&queue), queue.current().unwrap().id), (vec![1, 2, 3, 5, 4], 2));
    }

    #[test]
    fn a_snapshot_brings_the_queue_back() {
        let mut queue = Queue::default();
        queue.set((1..=5).map(track).collect(), 2);
        queue.set_shuffle(true);
        queue.move_to(2);
        let snapshot = queue.snapshot();
        let (before, current) = (order(&queue), queue.current().unwrap().id);
        let find = |gone: i64| (1..=5).map(|id| (id != gone).then(|| track(id))).collect::<Vec<_>>();

        let mut again = Queue::default();
        assert!(again.restore(snapshot.clone(), find(0)));
        assert_eq!((order(&again), again.snapshot()), (before.clone(), snapshot.clone()));
        // Another track is gone, then the current one.
        assert!(again.restore(snapshot.clone(), find(before[0])));
        assert_eq!((order(&again), again.current().unwrap().id), (before[1..].to_vec(), current));
        assert!(!again.restore(snapshot.clone(), find(current)));
        assert_eq!(again.current().unwrap().id, before[3]);
        // All of them, or nonsense.
        assert!(!again.restore(snapshot.clone(), vec![None; 5]));
        assert!(again.current().is_none());
        let broken = Snapshot { order: vec![0, 0, 9], position: 70, ..snapshot };
        assert!(!again.restore(broken, find(0)));
        assert_eq!(order(&again), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn only_upcoming_tracks_are_removed() {
        let mut queue = Queue::default();
        queue.set([5, 1, 2, 5, 3, 6].map(track).into(), 2);
        queue.remove_upcoming(&[5, 6, 2]);
        assert_eq!(order(&queue), [5, 1, 2, 3]);
        assert_eq!((queue.current().unwrap().id, queue.last().unwrap().id), (2, 3));
        queue.set_shuffle(true);
        queue.remove_upcoming(&[5, 1, 2, 3]);
        assert_eq!(order(&queue), [2]);
    }
}
