use kokum_core::LibraryTrack;
use rand::seq::SliceRandom;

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

    /// Takes out a source's tracks. Returns whether the current track was one of them; the position
    /// is then that of the track that came after it.
    pub fn remove_source(&mut self, source_id: i64) -> bool {
        let gone = |i: usize| self.tracks[i].source_id == source_id;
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
        self.tracks.retain(|t| t.source_id != source_id);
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
