//! The order of a page's list: sorted by one of a few things, or shuffled.

use std::cmp::Reverse;

use kokum_core::{Group, Library, Result, TrackSort};

use crate::model::Rows;
use crate::{Page, SortOption};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Sort {
    Tracks(TrackSort),
    // Albums and artists
    Name,
    Artist,
    Year,
    TrackCount,
}

#[derive(Debug, Clone, PartialEq)]
struct Choice {
    name: &'static str,
    sort: Sort,
    /// Kept for each one, also while another is chosen.
    descending: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    choices: Vec<Choice>,
    chosen: usize,
    /// Of the shuffled order, while there is one.
    seed: Option<u64>,
}

impl Order {
    /// The first order of a page, if its order can be changed.
    pub fn of(page: Page) -> Option<Self> {
        let choices: &[_] = match page {
            Page::Tracks | Page::Favorites => &[
                ("Title", Sort::Tracks(TrackSort::Title), false),
                ("Artist", Sort::Tracks(TrackSort::Artist), false),
                ("Album", Sort::Tracks(TrackSort::Album), false),
                ("Year", Sort::Tracks(TrackSort::Year), true),
                ("Play count", Sort::Tracks(TrackSort::Plays), true),
                ("Date added", Sort::Tracks(TrackSort::Added), true),
            ],
            Page::Albums => &[
                ("Name", Sort::Name, false),
                ("Artist", Sort::Artist, false),
                ("Year", Sort::Year, true),
                ("Track count", Sort::TrackCount, true),
            ],
            Page::Artists => &[("Name", Sort::Name, false), ("Track count", Sort::TrackCount, true)],
            _ => return None,
        };
        let choice = |&(name, sort, descending): &_| Choice { name, sort, descending };
        Some(Self { choices: choices.iter().map(choice).collect(), chosen: 0, seed: None })
    }

    /// Choosing the same again turns it around. After a shuffle, the first choice only sorts again.
    pub fn choose(&mut self, choice: usize) {
        let shuffled = self.seed.take().is_some();
        if choice == self.chosen && !shuffled {
            self.choices[choice].descending ^= true;
        } else if choice < self.choices.len() {
            self.chosen = choice;
        }
    }

    pub fn shuffle(&mut self) {
        self.seed = Some(rand::random());
    }

    pub fn is_shuffled(&self) -> bool {
        self.seed.is_some()
    }

    pub fn options(&self) -> Vec<SortOption> {
        let option = |(i, c): (usize, &Choice)| SortOption {
            name: c.name.into(),
            descending: c.descending,
            chosen: i == self.chosen,
        };
        self.choices.iter().enumerate().map(option).collect()
    }

    /// The library gives every list sorted by name, but what it `found` with the best matches first.
    /// Those stay on top until another order is chosen.
    pub fn apply(&self, rows: &mut Rows, found: bool, library: &Library) -> Result<()> {
        if let Some(seed) = self.seed {
            if !found {
                rows.shuffle(seed);
            }
            return Ok(());
        }
        let Choice { sort, descending, .. } = self.choices[self.chosen];
        if self.chosen == 0 && !descending {
            return Ok(());
        }
        match (rows, sort) {
            (Rows::Tracks(tracks), Sort::Tracks(by)) => library.db().sort_tracks(tracks, by, descending)?,
            (Rows::Groups(groups), sort) => sort_groups(groups, sort, descending),
            _ => {}
        }
        Ok(())
    }
}

/// Equal ones stay sorted by name.
fn sort_groups(groups: &mut [Group], sort: Sort, descending: bool) {
    match sort {
        // As the library sorts them.
        Sort::Name => sort_by(groups, descending, |g| Some(g.name.to_ascii_lowercase())),
        Sort::Artist => sort_by(groups, descending, |g| {
            Some(g.artist.to_ascii_lowercase()).filter(|artist| !artist.is_empty())
        }),
        Sort::Year => sort_by(groups, descending, |g| g.sample.year.filter(|&y| y > 0)),
        Sort::TrackCount => sort_by(groups, descending, |g| Some(g.track_count)),
        Sort::Tracks(_) => {}
    }
}

/// What has no key comes last in both directions.
fn sort_by<K: Ord>(groups: &mut [Group], descending: bool, key: impl Fn(&Group) -> Option<K>) {
    if descending {
        groups.sort_by_cached_key(|g| key(g).map_or((true, None), |k| (false, Some(Reverse(k)))));
    } else {
        groups.sort_by_cached_key(|g| key(g).map_or((true, None), |k| (false, Some(k))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_again_turns_around() {
        let mut order = Order::of(Page::Tracks).unwrap();
        let chosen = |order: &Order| {
            let option = order.options().into_iter().find(|o| o.chosen).unwrap();
            (option.name.to_string(), option.descending)
        };
        assert_eq!(chosen(&order), ("Title".into(), false));
        order.choose(4);
        assert_eq!(chosen(&order), ("Play count".into(), true));
        order.choose(4);
        assert_eq!(chosen(&order), ("Play count".into(), false));
        // Each keeps its direction.
        order.choose(0);
        assert_eq!(chosen(&order), ("Title".into(), false));
        order.choose(4);
        assert_eq!(chosen(&order), ("Play count".into(), false));

        order.shuffle();
        let first = order.seed;
        order.shuffle();
        assert!(order.is_shuffled() && order.seed != first);
        // The way back doesn't turn it around.
        order.choose(4);
        assert!(!order.is_shuffled());
        assert_eq!(chosen(&order), ("Play count".into(), false));
        assert!(Order::of(Page::Genres).is_none());
    }

    #[test]
    fn groups_are_sorted() {
        let group = |name: &str, artist: &str, year, track_count| Group {
            name: name.into(),
            artist: artist.into(),
            track_count,
            album_count: 0,
            key: String::new(),
            kept: None,
            sample: kokum_core::LibraryTrack { year, ..Default::default() },
        };
        let albums = [
            group("alpha", "Zed", Some(1990), 3),
            group("Beta", "", None, 9),
            group("Gamma", "abe", Some(2020), 3),
        ];
        let sorted = |sort, descending| {
            let mut groups = albums.to_vec();
            sort_groups(&mut groups, sort, descending);
            groups.iter().map(|g| g.name.chars().next().unwrap()).collect::<String>()
        };
        assert_eq!((sorted(Sort::Name, false), sorted(Sort::Name, true)), ("aBG".into(), "GBa".into()));
        assert_eq!((sorted(Sort::Artist, false), sorted(Sort::Artist, true)), ("GaB".into(), "aGB".into()));
        assert_eq!((sorted(Sort::Year, false), sorted(Sort::Year, true)), ("aGB".into(), "GaB".into()));
        assert_eq!(sorted(Sort::TrackCount, false), "aGB");
        assert_eq!(sorted(Sort::TrackCount, true), "BaG");
    }
}
