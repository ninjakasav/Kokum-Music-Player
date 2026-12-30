//! List models. Rows are built when Slint asks for them, so long lists cost little.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::{Rc, Weak};

use kokum_core::smart::SmartPlaylist;
use kokum_core::{Finder, Group, LibraryTrack, Move, Playlist, radio};
use slint::{Color, Image, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::art::{Artwork, Key};
use crate::{Item, OfflineState};

/// Rows whose artwork is fetched before they are seen.
const AHEAD: usize = 12;

/// The design's placeholder gradients.
const GRADIENTS: [(u32, u32); 8] = [
    (0xff5f8f, 0x7c6cff),
    (0x22d3ee, 0x3b82f6),
    (0xfbbf24, 0xf97316),
    (0x34d399, 0x0ea5e9),
    (0xa78bfa, 0xf472b6),
    (0xf87171, 0xfbbf24),
    (0x60a5fa, 0x34d399),
    (0xc084fc, 0x22d3ee),
];

pub fn gradient(seed: &str) -> (Color, Color) {
    let hash = seed.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
    let (top, bottom) = GRADIENTS[hash as usize % GRADIENTS.len()];
    let color = |rgb: u32| Color::from_argb_encoded(0xff00_0000 | rgb);
    (color(top), color(bottom))
}

pub fn time(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn count(tracks: usize) -> String {
    if tracks == 1 { "1 track".into() } else { format!("{tracks} tracks") }
}

fn album_count(albums: u32) -> String {
    if albums == 1 { "1 album".into() } else { format!("{albums} albums") }
}

/// Empty for a track that was never played.
fn plays(count: u32) -> String {
    match count {
        0 => String::new(),
        1 => "1 play".into(),
        n => format!("{n} plays"),
    }
}

/// Where the sources are.
#[derive(Debug, Clone, Default)]
pub struct Reach {
    /// Not on this computer, so that copies of their music help.
    pub remote: HashSet<i64>,
    /// Nobody can reach them now.
    pub away: HashSet<i64>,
}

impl Reach {
    pub fn can_play(&self, track: &LibraryTrack) -> bool {
        track.copied || !self.away.contains(&track.source_id)
    }

    fn state(&self, track: &LibraryTrack) -> OfflineState {
        match (track.copied, track.kept) {
            _ if !self.remote.contains(&track.source_id) => OfflineState::Local,
            (true, true) => OfflineState::Kept,
            (true, false) => OfflineState::Copied,
            (false, true) => OfflineState::Marked,
            (false, false) => OfflineState::Remote,
        }
    }
}

/// An item without artwork.
pub fn track_item(track: &LibraryTrack) -> Item {
    let (top, bottom) = gradient(if track.album.is_empty() { &track.title } else { &track.album });
    let length = if track.is_radio() { "Live".into() } else { time(track.duration_ms) };
    let tags = [track.year.map(|y| y.to_string()), Some(length.clone()), Some(track.genre.clone())];
    let tags: Vec<SharedString> =
        tags.into_iter().flatten().filter(|t| !t.is_empty()).map(Into::into).collect();
    Item {
        id: track.id as i32,
        title: (&track.title).into(),
        subtitle: (&track.artist).into(),
        artists: ModelRc::new(VecModel::from_iter(track.artists.iter().map(SharedString::from))),
        album: (&track.album).into(),
        detail: length.into(),
        tags: ModelRc::new(VecModel::from(tags)),
        top,
        bottom,
        favorite: track.favorite,
        plays: plays(track.play_count).into(),
        offline: REACH.with_borrow(|reach| reach.state(track)),
        away: !REACH.with_borrow(|reach| reach.can_play(track)),
        ..Item::default()
    }
}

/// An album, artist or genre without artwork.
fn group_item(group: &Group) -> Item {
    let (top, bottom) = gradient(&group.name);
    let tracks = match (group.track_count, group.album_count) {
        (tracks, 0) => count(tracks as usize),
        (0, albums) => album_count(albums),
        (tracks, albums) => format!("{}  ·  {}", count(tracks as usize), album_count(albums)),
    };
    // Albums show their artist and the number of tracks; the others only the number.
    let (subtitle, detail) =
        if group.artist.is_empty() { (tracks, String::new()) } else { (group.artist.clone(), tracks) };
    Item {
        title: (&group.name).into(),
        subtitle: subtitle.into(),
        detail: detail.into(),
        top,
        bottom,
        offline: match group.kept {
            Some(true) => OfflineState::Kept,
            Some(false) => {
                let remote = REACH.with_borrow(|r| r.remote.contains(&group.sample.source_id));
                if remote { OfflineState::Remote } else { OfflineState::Local }
            }
            None => OfflineState::Local,
        },
        ..Item::default()
    }
}

fn playlist_item(id: i64, name: &str, subtitle: String, picture: Option<i64>, covers: Vec<Image>) -> Item {
    let (top, bottom) = gradient(name);
    Item {
        id: id as i32,
        title: name.into(),
        subtitle: subtitle.into(),
        covers: ModelRc::new(VecModel::from(covers)),
        own_art: picture.is_some(),
        top,
        bottom,
        ..Item::default()
    }
}

pub enum Rows {
    Tracks(Vec<LibraryTrack>),
    Groups(Vec<Group>),
    /// With the tracks whose covers make up the artwork.
    Playlists(Vec<(Playlist, Vec<LibraryTrack>)>),
    /// With the number of tracks, if that was asked for, and the same.
    Smart(Vec<(SmartPlaylist, Option<usize>, Vec<LibraryTrack>)>),
    /// As the tracks that play them.
    Stations(Vec<LibraryTrack>),
}

impl Rows {
    /// A random order, always the same one for a `seed`: what is added or removed later doesn't move the
    /// other rows. Playlists and stations have an order of their own.
    pub fn shuffle(&mut self, seed: u64) {
        fn place(row: impl Hash) -> u64 {
            let mut hasher = DefaultHasher::new();
            row.hash(&mut hasher);
            hasher.finish()
        }
        match self {
            Rows::Tracks(tracks) => tracks.sort_by_cached_key(|t| place((seed, t.id))),
            Rows::Groups(groups) => groups.sort_by_cached_key(|g| place((seed, &g.name, &g.artist))),
            Rows::Playlists(_) | Rows::Smart(_) | Rows::Stations(_) => {}
        }
    }

    fn len(&self) -> usize {
        match self {
            Rows::Tracks(t) => t.len(),
            Rows::Groups(g) => g.len(),
            Rows::Playlists(p) => p.len(),
            Rows::Smart(p) => p.len(),
            Rows::Stations(s) => s.len(),
        }
    }

    /// The tracks that a row takes its artwork from.
    fn artwork(&self, row: usize) -> &[LibraryTrack] {
        match self {
            Rows::Tracks(t) | Rows::Stations(t) => t.get(row).map(std::slice::from_ref),
            Rows::Groups(g) => g.get(row).map(|g| std::slice::from_ref(&g.sample)),
            Rows::Playlists(p) => p.get(row).map(|(_, tracks)| tracks.as_slice()),
            Rows::Smart(p) => p.get(row).map(|(.., tracks)| tracks.as_slice()),
        }
        .unwrap_or_default()
    }
}

pub struct ItemModel {
    rows: RefCell<Rows>,
    selected: RefCell<HashSet<i64>>,
    artwork: Rc<Artwork>,
    notify: ModelNotify,
}

thread_local! {
    static MODELS: RefCell<Vec<Weak<ItemModel>>> = const { RefCell::new(Vec::new()) };
    static REACH: RefCell<Reach> = RefCell::default();
}

impl ItemModel {
    pub fn new(rows: Rows, artwork: &Rc<Artwork>) -> Rc<Self> {
        let model = Rc::new(Self {
            rows: RefCell::new(rows),
            selected: RefCell::default(),
            artwork: artwork.clone(),
            notify: ModelNotify::default(),
        });
        MODELS.with_borrow_mut(|models| {
            models.retain(|m| m.strong_count() > 0);
            models.push(Rc::downgrade(&model));
        });
        model
    }

    /// No tracks if the rows are something else.
    fn with_tracks<T>(&self, f: impl FnOnce(&[LibraryTrack]) -> T) -> T {
        match &*self.rows.borrow() {
            Rows::Tracks(tracks) => f(tracks),
            Rows::Groups(_) | Rows::Playlists(_) | Rows::Smart(_) | Rows::Stations(_) => f(&[]),
        }
    }

    pub fn tracks(&self) -> Vec<LibraryTrack> {
        self.with_tracks(<[_]>::to_vec)
    }

    /// The tracks' ids.
    pub fn ids(&self) -> Vec<i64> {
        self.with_tracks(|tracks| tracks.iter().map(|t| t.id).collect())
    }

    /// Whether these are its tracks, in this order. They may have changed otherwise.
    pub fn has_same(&self, tracks: &[LibraryTrack]) -> bool {
        self.with_tracks(|own| own.iter().map(|t| t.id).eq(tracks.iter().map(|t| t.id)))
    }

    /// Marks these tracks, and no others.
    pub fn select(&self, ids: &HashSet<i64>) {
        let before = self.selected.replace(ids.clone());
        let changed = |id: &i64| before.contains(id) != ids.contains(id);
        let rows = self.ids().into_iter().enumerate().filter(|(_, id)| changed(id));
        rows.for_each(|(row, _)| self.notify.row_changed(row));
    }

    /// Whether this is true for all that are selected.
    pub fn all_selected(&self, is: impl Fn(&LibraryTrack) -> bool) -> bool {
        let selected = self.selected.borrow();
        match &*self.rows.borrow() {
            Rows::Tracks(t) => t.iter().filter(|t| selected.contains(&t.id)).all(is),
            Rows::Groups(_) | Rows::Playlists(_) | Rows::Smart(_) | Rows::Stations(_) => false,
        }
    }

    /// Moves a row, if it has this track. Returns the track's source.
    pub fn move_track(&self, Move { track: id, from, to }: Move) -> Option<i64> {
        let source = {
            let mut rows = self.rows.borrow_mut();
            let Rows::Tracks(tracks) = &mut *rows else { return None };
            if to >= tracks.len() || tracks.get(from).is_none_or(|t| t.id != id) {
                return None;
            }
            let track = tracks.remove(from);
            let source = track.source_id;
            tracks.insert(to, track);
            source
        };
        (from.min(to)..=from.max(to)).for_each(|row| self.notify.row_changed(row));
        Some(source)
    }

    /// Shows these tracks instead, unless their number is another one.
    pub fn replace_tracks(&self, new: &[LibraryTrack]) -> bool {
        let changed: Vec<_> = {
            let mut rows = self.rows.borrow_mut();
            let Rows::Tracks(tracks) = &mut *rows else { return false };
            if tracks.len() != new.len() {
                return false;
            }
            let changed = (0..new.len()).filter(|&row| tracks[row] != new[row]).collect();
            tracks.clone_from_slice(new);
            changed
        };
        changed.into_iter().for_each(|row| self.notify.row_changed(row));
        true
    }

    /// Tracks are found by title, artist and album, everything else by its name.
    pub fn search(&self, typed: &str) -> Rows {
        let finder = Finder::new(typed);
        match &*self.rows.borrow() {
            Rows::Tracks(tracks) => {
                let text = |t: &LibraryTrack| format!("{} {} {}", t.title, t.artist, t.album);
                Rows::Tracks(tracks.iter().filter(|t| finder.finds(&text(t))).cloned().collect())
            }
            Rows::Groups(groups) => {
                // "kk" is first of all K.K., then Kakkar.
                let fits = |g: &Group| finder.fit(&g.name).map(|fit| (fit, g.clone()));
                let mut found: Vec<_> = groups.iter().filter_map(fits).collect();
                found.sort_by_key(|(fit, _)| *fit);
                Rows::Groups(found.into_iter().map(|(_, group)| group).collect())
            }
            Rows::Playlists(playlists) => {
                Rows::Playlists(playlists.iter().filter(|(p, _)| finder.finds(&p.name)).cloned().collect())
            }
            Rows::Smart(playlists) => {
                Rows::Smart(playlists.iter().filter(|(p, ..)| finder.finds(&p.name)).cloned().collect())
            }
            Rows::Stations(stations) => {
                Rows::Stations(stations.iter().filter(|s| finder.finds(&s.title)).cloned().collect())
            }
        }
    }

    pub fn group(&self, row: usize) -> Option<Group> {
        match &*self.rows.borrow() {
            Rows::Tracks(_) | Rows::Playlists(_) | Rows::Smart(_) | Rows::Stations(_) => None,
            Rows::Groups(g) => g.get(row).cloned(),
        }
    }
}

/// The list is a copy, because a redraw may create models.
fn models() -> Vec<Rc<ItemModel>> {
    MODELS.with_borrow(|m| m.iter().filter_map(Weak::upgrade).collect())
}

/// Greys out the tracks that can't be played now, in every list.
pub fn set_reach(reach: &Reach) {
    let before = REACH.replace(reach.clone());
    let changed: HashSet<i64> = before
        .away
        .symmetric_difference(&reach.away)
        .chain(before.remote.symmetric_difference(&reach.remote))
        .copied()
        .collect();
    if changed.is_empty() {
        return;
    }
    for model in models() {
        let rows: Vec<_> = {
            let rows = model.rows.borrow();
            let playlists = matches!(*rows, Rows::Playlists(_));
            let concerned =
                |row: &usize| playlists || rows.artwork(*row).iter().any(|t| changed.contains(&t.source_id));
            (0..rows.len()).filter(concerned).collect()
        };
        rows.into_iter().for_each(|row| model.notify.row_changed(row));
    }
}

/// Redraws the rows that show this artwork.
pub fn artwork_changed(key: &Key) {
    for model in models() {
        let rows: Vec<_> = {
            let rows = model.rows.borrow();
            (0..rows.len()).filter(|&r| rows.artwork(r).iter().any(|t| key.is_for(t))).collect()
        };
        rows.into_iter().for_each(|row| model.notify.row_changed(row));
    }
}

/// Puts these tracks' new state into every list, which keeps its scroll position.
pub fn tracks_changed(changed: &[LibraryTrack]) {
    let changed: HashMap<i64, &LibraryTrack> = changed.iter().map(|t| (t.id, t)).collect();
    for model in models() {
        let mut rows = Vec::new();
        if let Rows::Tracks(tracks) = &mut *model.rows.borrow_mut() {
            for (row, track) in tracks.iter_mut().enumerate() {
                if let Some(&new) = changed.get(&track.id).filter(|new| **new != track) {
                    *track = new.clone();
                    rows.push(row);
                }
            }
        }
        rows.into_iter().for_each(|row| model.notify.row_changed(row));
    }
}

/// Shows in every list whether this album is kept offline.
pub fn album_kept(name: &str, artist: &str, kept: bool) {
    for model in models() {
        let mut rows = Vec::new();
        if let Rows::Groups(groups) = &mut *model.rows.borrow_mut() {
            for (row, group) in groups.iter_mut().enumerate() {
                if group.kept.is_some() && group.name == name && group.artist == artist {
                    group.kept = Some(kept);
                    rows.push(row);
                }
            }
        }
        rows.into_iter().for_each(|row| model.notify.row_changed(row));
    }
}

impl Model for ItemModel {
    type Data = Item;

    fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<Item> {
        let rows = self.rows.borrow();
        let mut item = match &*rows {
            Rows::Playlists(playlists) => {
                let (playlist, tracks) = playlists.get(row)?;
                let covers = self.artwork.covers(tracks).unwrap_or_default();
                let number = count(playlist.track_count as usize);
                let item = playlist_item(playlist.id, &playlist.name, number, playlist.picture, covers);
                // Copies help as soon as any music isn't on this computer; it can have some of it later.
                let remote = REACH.with_borrow(|reach| !reach.remote.is_empty());
                let offline = match (playlist.kept, remote) {
                    (true, _) => OfflineState::Kept,
                    (false, true) => OfflineState::Remote,
                    (false, false) => OfflineState::Local,
                };
                return Some(Item { offline, ..item });
            }
            Rows::Smart(playlists) => {
                let (playlist, number, tracks) = playlists.get(row)?;
                let covers = self.artwork.covers(tracks).unwrap_or_default();
                let subtitle = match (&playlist.rules, number) {
                    (None, _) => "Made by a newer Kokum".into(),
                    (Some(_), Some(number)) => format!("Smart  ·  {}", count(*number)),
                    (Some(_), None) => "Smart playlist".into(),
                };
                return Some(playlist_item(playlist.id, &playlist.name, subtitle, playlist.picture, covers));
            }
            Rows::Tracks(tracks) => {
                let track = tracks.get(row)?;
                Item { selected: self.selected.borrow().contains(&track.id), ..track_item(track) }
            }
            Rows::Stations(stations) => {
                let station = stations.get(row)?;
                Item {
                    subtitle: radio::host(&station.remote_id).unwrap_or_default().into(),
                    own_art: station.artwork_id.is_some(),
                    ..track_item(station)
                }
            }
            Rows::Groups(groups) => Item { id: row as i32, ..group_item(groups.get(row)?) },
        };
        // Scrolling on should find the covers there.
        (row + 1..=row + AHEAD).filter_map(|r| rows.artwork(r).first()).for_each(|t| self.artwork.ahead(t));
        if let Some(image) = rows.artwork(row).first().and_then(|t| self.artwork.thumb(t)) {
            item.art = image;
            item.has_art = true;
        }
        Some(item)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(time(72_999), "1:12");
        assert_eq!(time(3_725_000), "1:02:05");
        assert_eq!([0, 1, 7].map(plays), ["", "1 play", "7 plays"]);
        assert_eq!((count(1), count(24)), ("1 track".into(), "24 tracks".into()));
    }

    #[test]
    fn changed_tracks_are_updated_in_every_list() {
        let track = |id| LibraryTrack { id, ..Default::default() };
        let library = kokum_core::Library::new(
            kokum_core::db::Db::in_memory().unwrap(),
            kokum_core::ProviderRegistry::default(),
            std::sync::Arc::new(kokum_core::secrets::MemorySecrets::default()),
        );
        let artwork =
            Rc::new(Artwork::new(&std::sync::Arc::new(library), crate::art::Disk::new(None), |_, _| {}));
        let queue = ItemModel::new(Rows::Tracks(vec![track(1), track(2)]), &artwork);
        let list = ItemModel::new(Rows::Tracks(vec![track(2)]), &artwork);
        tracks_changed(&[LibraryTrack { favorite: true, play_count: 2, ..track(2) }]);
        for item in [queue.row_data(1).unwrap(), list.row_data(0).unwrap()] {
            assert!(item.favorite && item.plays == "2 plays");
        }
        assert!(!queue.row_data(0).unwrap().favorite);
        // Moved, and replaced by as many others.
        let moving = ItemModel::new(Rows::Tracks([1, 2, 3, 4].map(track).into()), &artwork);
        let step = |track, from, to| Move { track, from, to };
        moving.select(&HashSet::from([4, 2, 9]));
        assert_eq!(moving.move_track(step(2, 1, 3)), Some(0));
        assert_eq!(moving.move_track(step(4, 2, 0)), Some(0));
        assert_eq!(moving.ids(), [4, 1, 3, 2]);
        assert!(moving.move_track(step(4, 1, 0)).is_none() && moving.move_track(step(2, 3, 4)).is_none());
        assert_eq!([0, 1, 3].map(|row| moving.row_data(row).unwrap().selected), [true, false, true]);
        assert!(!moving.replace_tracks(&[track(1)]) && moving.replace_tracks(&[5, 1, 3, 6].map(track)));
        assert_eq!(moving.ids(), [5, 1, 3, 6]);
        assert!(moving.has_same(&[5, 1, 3, 6].map(track)) && !moving.has_same(&[5, 1, 6, 3].map(track)));
        let group = |name: &str| Group {
            name: name.into(),
            artist: String::new(),
            track_count: 1,
            album_count: 0,
            key: String::new(),
            kept: None,
            sample: track(1),
        };
        let names = |rows: &Rows| match rows {
            Rows::Groups(groups) => groups.iter().map(|g| g.name.clone()).collect::<Vec<_>>(),
            _ => panic!(),
        };
        let shuffled = |letters: &str, seed| {
            let mut rows = Rows::Groups(letters.chars().map(|c| group(&c.to_string())).collect());
            rows.shuffle(seed);
            names(&rows)
        };
        let all = shuffled("abcdefghijkl", 7);
        assert_ne!(all, shuffled("abcdefghijkl", 8));
        assert!(!all.is_sorted());
        // One less, and in another order before.
        let fewer: Vec<_> = all.into_iter().filter(|n| n != "e").collect();
        assert_eq!(shuffled("lkjihgfdcba", 7), fewer);

        let artists =
            ItemModel::new(Rows::Groups(vec![group("Kakkar"), group("K.K."), group("Shaan")]), &artwork);
        let Rows::Groups(found) = artists.search("kk") else { panic!() };
        assert_eq!(found.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["K.K.", "Kakkar"]);
        let Rows::Tracks(found) = queue.search("") else { panic!() };
        assert_eq!(found.len(), 2);
        // Playing from the list queues the new state.
        assert!(list.tracks()[0].favorite);
    }
}
