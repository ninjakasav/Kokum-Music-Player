//! What the lists show. Rows are made when they are drawn, and ask for their covers then.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use kokum_core::{Group, LibraryTrack};
use slint::{Color, Model, ModelNotify, ModelRc, ModelTracker, VecModel};

use crate::Item;
use crate::art::{self, Artwork, Key};

pub struct Rows<T> {
    pub entries: Vec<T>,
    /// Side by side.
    columns: usize,
    artwork: Rc<Artwork>,
    /// The lines that wait for a cover.
    waiting: RefCell<HashMap<Key, Vec<usize>>>,
    notify: ModelNotify,
}

pub trait Entry {
    fn sample(&self) -> &LibraryTrack;
    /// Without its cover.
    fn item(&self, index: usize) -> Item;
}

impl<T: Entry> Rows<T> {
    pub fn new(entries: Vec<T>, columns: usize, artwork: &Rc<Artwork>) -> Rc<Self> {
        Rc::new(Self {
            entries,
            columns: columns.max(1),
            artwork: artwork.clone(),
            waiting: RefCell::default(),
            notify: ModelNotify::default(),
        })
    }

    /// Draws the lines with this cover again.
    pub fn cover_came(&self, key: &Key) {
        let lines = self.waiting.borrow_mut().remove(key);
        for line in lines.into_iter().flatten() {
            self.notify.row_changed(line);
        }
    }

    fn lines(&self) -> usize {
        self.entries.len().div_ceil(self.columns)
    }

    fn item(&self, index: usize) -> Option<Item> {
        let entry = self.entries.get(index)?;
        let mut item = entry.item(index);
        match (self.artwork.thumb(entry.sample()), art::key(entry.sample())) {
            (Some(cover), _) => {
                item.art = cover;
                item.has_art = true;
            }
            (None, Some(key)) => {
                let line = index / self.columns;
                let mut waiting = self.waiting.borrow_mut();
                let lines = waiting.entry(key).or_default();
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
            (None, None) => {}
        }
        Some(item)
    }
}

impl Model for Rows<LibraryTrack> {
    type Data = Item;

    fn row_count(&self) -> usize {
        self.entries.len()
    }

    fn row_data(&self, row: usize) -> Option<Item> {
        self.item(row)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

impl Model for Rows<Group> {
    type Data = ModelRc<Item>;

    fn row_count(&self) -> usize {
        self.lines()
    }

    fn row_data(&self, line: usize) -> Option<ModelRc<Item>> {
        let first = line * self.columns;
        let items: Vec<_> = (first..first + self.columns).map_while(|i| self.item(i)).collect();
        (!items.is_empty()).then(|| ModelRc::new(VecModel::from(items)))
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

impl Entry for LibraryTrack {
    fn sample(&self) -> &LibraryTrack {
        self
    }

    fn item(&self, _: usize) -> Item {
        track_item(self)
    }
}

impl Entry for Group {
    fn sample(&self) -> &LibraryTrack {
        &self.sample
    }

    /// Its id is its place.
    fn item(&self, index: usize) -> Item {
        let (top, bottom) = gradient(&self.name);
        Item {
            id: index as i32,
            title: (&self.name).into(),
            subtitle: (&self.artist).into(),
            top,
            bottom,
            ..Item::default()
        }
    }
}

pub fn track_item(track: &LibraryTrack) -> Item {
    let (top, bottom) = gradient(&track.album);
    Item {
        id: track.id as i32,
        title: (&track.title).into(),
        subtitle: (&track.artist).into(),
        album: (&track.album).into(),
        detail: time(track.duration_ms).into(),
        favorite: track.favorite,
        top,
        bottom,
        ..Item::default()
    }
}

pub fn time(ms: u64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Two of the desktop's gradients.
fn gradient(seed: &str) -> (Color, Color) {
    let (top, bottom) =
        if seed.len().is_multiple_of(2) { (0xffff_5f8f, 0xff7c_6cff) } else { (0xff22_d3ee, 0xff3b_82f6) };
    (Color::from_argb_encoded(top), Color::from_argb_encoded(bottom))
}
