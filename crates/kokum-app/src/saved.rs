//! What Kokum goes on with after a restart: the queue, and the place in it.

use kokum_player::Snapshot;
use serde::{Deserialize, Serialize};

use crate::autoplay;

/// Kept apart from [`Place`], because it can be long and changes less often.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Queue {
    /// The tracks' ids; those of radio stations are negative.
    pub tracks: Vec<i64>,
    /// The order they play in, if they are shuffled.
    pub order: Vec<usize>,
    pub shuffle: bool,
    pub autoplay: autoplay::Saved,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    /// In the order they play in.
    pub position: usize,
    pub ms: u64,
}

impl Queue {
    pub fn new(snapshot: &Snapshot, autoplay: autoplay::Saved) -> Self {
        let plain = snapshot.order.iter().copied().eq(0..snapshot.order.len());
        Self {
            tracks: snapshot.tracks.clone(),
            order: if plain { Vec::new() } else { snapshot.order.clone() },
            shuffle: snapshot.shuffle,
            autoplay,
        }
    }

    pub fn snapshot(&self, place: Place) -> Snapshot {
        let plain = || (0..self.tracks.len()).collect();
        Snapshot {
            tracks: self.tracks.clone(),
            order: if self.order.is_empty() { plain() } else { self.order.clone() },
            position: place.position,
            shuffle: self.shuffle,
        }
    }
}

impl Place {
    pub fn text(self) -> String {
        format!("{} {}", self.position, self.ms)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (position, ms) = text.split_once(' ')?;
        Some(Self { position: position.parse().ok()?, ms: ms.parse().ok()? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_comes_back_as_it_was() {
        let place = Place { position: 1, ms: 61_500 };
        assert_eq!(Place::parse(&place.text()), Some(place));
        for bad in ["", "1", "a 2", "1 -2"] {
            assert_eq!(Place::parse(bad), None, "{bad}");
        }
        for (order, shuffle) in [(vec![0, 1, 2], false), (vec![2, 0, 1], true)] {
            let snapshot = Snapshot { tracks: vec![5, -1, 5], order, position: 1, shuffle };
            let text = serde_json::to_string(&Queue::new(&snapshot, Default::default())).unwrap();
            let queue: Queue = serde_json::from_str(&text).unwrap();
            assert_eq!(queue.snapshot(place), snapshot);
        }
        // From another version of Kokum.
        assert_eq!(serde_json::from_str::<Queue>(r#"{"tracks":[1],"new":2}"#).unwrap().tracks, [1]);
    }
}
