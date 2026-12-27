//! Which tracks of a list are selected. By their ids, so that they stay selected when the list is loaded
//! again or sorted.

use std::collections::HashSet;

/// How a click changes the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Adds the track, or takes it out.
    Toggle,
    /// Everything from the last picked track to this one, in place of what was selected or with it.
    Range { add: bool },
}

#[derive(Default)]
pub struct Selection {
    ids: HashSet<i64>,
    /// Where a range begins.
    anchor: Option<i64>,
}

impl Selection {
    pub fn ids(&self) -> &HashSet<i64> {
        &self.ids
    }

    /// `rows` are the tracks of the list, and `row` is the one that was clicked.
    pub fn pick(&mut self, rows: &[i64], row: usize, pick: Pick) {
        let Some(&id) = rows.get(row) else { return };
        match pick {
            Pick::Toggle => {
                if !self.ids.remove(&id) {
                    self.ids.insert(id);
                }
                self.anchor = Some(id);
            }
            Pick::Range { add } => {
                let anchor = self.anchor.and_then(|anchor| rows.iter().position(|&id| id == anchor));
                let anchor = anchor.unwrap_or(row);
                if !add {
                    self.ids.clear();
                }
                self.ids.extend(&rows[anchor.min(row)..=anchor.max(row)]);
                // The next range begins there, too.
                self.anchor = Some(rows[anchor]);
            }
        }
    }

    pub fn all(&mut self, rows: &[i64]) {
        self.ids = rows.iter().copied().collect();
    }

    /// Forgets those that aren't in the list any more.
    pub fn keep(&mut self, rows: &[i64]) {
        let rows: HashSet<_> = rows.iter().copied().collect();
        self.ids.retain(|id| rows.contains(id));
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RANGE: Pick = Pick::Range { add: false };

    fn ids(selection: &Selection) -> Vec<i64> {
        let mut ids: Vec<_> = selection.ids().iter().copied().collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn single_tracks_and_ranges() {
        let rows = [10, 11, 12, 13, 14, 15];
        let mut selection = Selection::default();
        selection.pick(&rows, 3, Pick::Toggle);
        selection.pick(&rows, 1, Pick::Toggle);
        assert_eq!(ids(&selection), [11, 13]);
        selection.pick(&rows, 3, Pick::Toggle);
        assert_eq!(ids(&selection), [11]);

        // From the last one that was clicked, in both directions, and always from there.
        selection.pick(&rows, 5, RANGE);
        assert_eq!(ids(&selection), [13, 14, 15]);
        selection.pick(&rows, 2, RANGE);
        assert_eq!(ids(&selection), [12, 13]);
        selection.pick(&rows, 0, Pick::Toggle);
        selection.pick(&rows, 1, Pick::Range { add: true });
        assert_eq!(ids(&selection), [10, 11, 12, 13]);

        // Without a beginning, and a row that isn't there.
        selection.clear();
        selection.pick(&rows, 4, RANGE);
        selection.pick(&rows, 6, Pick::Toggle);
        assert_eq!(ids(&selection), [14]);
    }

    #[test]
    fn it_follows_the_list() {
        let mut selection = Selection::default();
        selection.all(&[1, 2, 3, 4]);
        selection.pick(&[1, 2, 3, 4], 0, Pick::Toggle);
        // Sorted, with one gone and one new.
        selection.keep(&[4, 5, 2]);
        assert_eq!(ids(&selection), [2, 4]);
        // The range's beginning is gone, too.
        selection.pick(&[4, 5, 2], 1, RANGE);
        assert_eq!(ids(&selection), [5]);
    }
}
