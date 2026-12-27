//! Artwork: fetched and scaled on worker threads, kept on disk, and the latest in memory.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use kokum_core::{Error, Library, LibraryTrack, locked};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::accent;

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Lists and cards.
pub const THUMB: u32 = 160;
/// The current track.
pub const COVER: u32 = 480;
/// About 20 MB of thumbnails, several screens full. The disk has the others.
const KEPT: usize = 200;
const WORKERS: usize = 6;
/// Requests beyond this are for rows that were scrolled past long ago.
const WAITING: usize = 200;
/// Rows ahead are only fetched while there is little else to do.
const WAITING_AHEAD: usize = 60;
/// Covers can change without a new id, so older ones are fetched again after they were shown.
const FRESH: Duration = Duration::from_secs(7 * 24 * 3600);
const DISK_LIMIT: u64 = 300_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    source: i64,
    artwork: String,
}

impl Key {
    pub fn is_for(&self, track: &LibraryTrack) -> bool {
        self.source == track.source_id && track.artwork_id.as_ref() == Some(&self.artwork)
    }
}

pub fn key(track: &LibraryTrack) -> Option<Key> {
    Some(Key { source: track.source_id, artwork: track.artwork_id.clone()? })
}

/// How a request for artwork ended.
#[derive(Debug)]
pub enum Outcome<T> {
    Found(T),
    /// The source has none.
    Missing,
    /// It may work later.
    Failed(String),
}

/// Scaled covers on disk; `None` keeps nothing.
#[derive(Clone)]
pub struct Disk(pub Option<PathBuf>);

impl Disk {
    fn path(&self, track: &LibraryTrack, size: u32) -> Option<PathBuf> {
        let artwork = track.artwork_id.as_ref()?;
        let name = format!("{:x}-{size}", md5::compute(artwork));
        Some(self.0.as_ref()?.join(track.source_id.to_string()).join(name))
    }

    /// The image, and whether it is still fresh.
    fn read(&self, track: &LibraryTrack, size: u32) -> Option<(RgbaImage, bool)> {
        let path = self.path(track, size)?;
        let image = image::load_from_memory(&std::fs::read(&path).ok()?).ok()?;
        let written = path.metadata().and_then(|m| m.modified()).ok()?;
        Some((image.into_rgba8(), written.elapsed().is_ok_and(|age| age < FRESH)))
    }

    fn write(&self, track: &LibraryTrack, size: u32, image: &RgbaImage) {
        let Some(path) = self.path(track, size) else { return };
        let write = || -> anyhow::Result<()> {
            let data = encode(image)?;
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new("")))?;
            // Renamed when complete, so that nobody reads half a file.
            let partial = path.with_extension(format!("{:?}", std::thread::current().id()));
            std::fs::write(&partial, data)?;
            Ok(std::fs::rename(&partial, &path)?)
        };
        if let Err(e) = write() {
            log::warn!("a cover wasn't kept: {e}");
        }
    }

    /// Deletes the covers of sources that are gone, and the oldest ones beyond the limit.
    pub fn clean(&self, sources: &[i64], limit: u64) {
        let Some(root) = &self.0 else { return };
        let list = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
        let mut files = Vec::new();
        for dir in list(root) {
            // Only folders named like a source are ours.
            let Some(id) = dir.file_name().to_str().and_then(|n| n.parse::<i64>().ok()) else { continue };
            if !sources.contains(&id) {
                let _ = std::fs::remove_dir_all(dir.path());
                continue;
            }
            files.extend(list(&dir.path()).filter_map(|f| {
                let data = f.metadata().ok()?;
                Some((data.modified().unwrap_or(SystemTime::UNIX_EPOCH), data.len(), f.path()))
            }));
        }
        files.sort_unstable();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        for (_, size, path) in files {
            if total <= limit {
                break;
            }
            let _ = std::fs::remove_file(path);
            total -= size;
        }
    }
}

fn encode(image: &RgbaImage) -> image::ImageResult<Vec<u8>> {
    let mut data = Vec::new();
    if image.pixels().all(|p| p.0[3] == 255) {
        let rgb = DynamicImage::ImageRgba8(image.clone()).into_rgb8();
        rgb.write_with_encoder(JpegEncoder::new_with_quality(&mut data, 88))?;
    } else {
        image.write_to(&mut Cursor::new(&mut data), ImageFormat::Png)?;
    }
    Ok(data)
}

/// Artwork that the user picked, scaled for the library, and what to show of it until it is saved.
pub fn import(path: &Path) -> anyhow::Result<(Vec<u8>, Pixels)> {
    let mut decoder = ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
    // Cameras save photos sideways, with a note.
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let side = image.width().min(image.height()).min(COVER);
    let image = image.resize_to_fill(side, side, FilterType::Triangle).into_rgba8();
    Ok((encode(&image)?, pixels(&image)))
}

/// The most urgent request is at the back.
#[derive(Default)]
struct Requests {
    waiting: VecDeque<(Key, LibraryTrack)>,
    closed: bool,
}

struct Entry {
    /// `None` when there is no artwork.
    image: Option<Image>,
    used: u64,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    clock: u64,
}

/// Lives on the interface thread.
pub struct Artwork {
    requests: Arc<(Mutex<Requests>, Condvar)>,
    pending: RefCell<HashSet<Key>>,
    failures: RefCell<HashMap<Key, u32>>,
    cache: RefCell<Cache>,
    disk: Disk,
}

impl Artwork {
    /// `ready` runs on a worker thread; it must pass its arguments to [`Artwork::store`].
    pub fn new(
        library: &Arc<Library>,
        disk: Disk,
        ready: impl Fn(Key, Outcome<Pixels>) + Send + Clone + 'static,
    ) -> Self {
        let requests = Arc::new((Mutex::new(Requests::default()), Condvar::new()));
        for _ in 0..WORKERS {
            let (requests, library, ready) = (requests.clone(), library.clone(), ready.clone());
            let disk = disk.clone();
            std::thread::spawn(move || {
                while let Some((key, track)) = next(&requests) {
                    let (outcome, fresh) = load(&library, &disk, &track, THUMB);
                    ready(key, map(outcome, |i| pixels(&i)));
                    // An old cover is replaced for the next time, unless others are waiting.
                    if !fresh && locked(&requests.0).waiting.is_empty() {
                        fetch(&library, &disk, &track, THUMB);
                    }
                }
            });
        }
        if disk.0.is_some() {
            let (library, disk) = (library.clone(), disk.clone());
            std::thread::spawn(move || {
                let sources = library.db().sources();
                if let Ok(sources) = sources {
                    disk.clean(&sources.iter().map(|s| s.id).collect::<Vec<_>>(), DISK_LIMIT);
                }
            });
        }
        Self {
            requests,
            pending: RefCell::default(),
            failures: RefCell::default(),
            cache: RefCell::default(),
            disk,
        }
    }

    pub fn disk(&self) -> &Disk {
        &self.disk
    }

    /// The thumbnail, if it is there. Otherwise it is fetched, before all others.
    pub fn thumb(&self, track: &LibraryTrack) -> Option<Image> {
        let key = key(track)?;
        let mut cache = self.cache.borrow_mut();
        cache.clock += 1;
        let clock = cache.clock;
        if let Some(entry) = cache.entries.get_mut(&key) {
            entry.used = clock;
            return entry.image.clone();
        }
        let (requests, wake) = &*self.requests;
        let mut pending = self.pending.borrow_mut();
        let waiting = &mut locked(requests).waiting;
        if pending.insert(key.clone()) {
            waiting.push_back((key, track.clone()));
            if waiting.len() > WAITING
                && let Some((old, _)) = waiting.pop_front()
            {
                pending.remove(&old);
            }
            wake.notify_one();
        } else if let Some(place) = waiting.iter().position(|(k, _)| *k == key) {
            // It was asked for ahead of time, and is needed now.
            let request = waiting.remove(place).expect("it was just found there");
            waiting.push_back(request);
        }
        None
    }

    /// Fetches a thumbnail that may be needed soon, after all others.
    pub fn ahead(&self, track: &LibraryTrack) {
        let Some(key) = key(track) else { return };
        if self.cache.borrow().entries.contains_key(&key) || self.pending.borrow().contains(&key) {
            return;
        }
        let (requests, wake) = &*self.requests;
        let waiting = &mut locked(requests).waiting;
        if waiting.len() < WAITING_AHEAD {
            self.pending.borrow_mut().insert(key.clone());
            waiting.push_front((key, track.clone()));
            wake.notify_one();
        }
    }

    /// These tracks' covers, or `None` while some are still on their way. Missing ones are left out.
    pub fn covers(&self, tracks: &[LibraryTrack]) -> Option<Vec<Image>> {
        let images: Vec<_> = tracks.iter().map(|t| (key(t), self.thumb(t))).collect();
        let cache = self.cache.borrow();
        let known = |key: &Option<Key>| key.as_ref().is_none_or(|k| cache.entries.contains_key(k));
        images.iter().all(|(key, _)| known(key)).then(|| images.into_iter().filter_map(|(_, i)| i).collect())
    }

    /// Returns when to call [`Artwork::retry`], if it failed.
    pub fn store(&self, key: Key, outcome: Outcome<Pixels>) -> Option<Duration> {
        self.pending.borrow_mut().remove(&key);
        let mut retry = None;
        let image = match outcome {
            Outcome::Found(pixels) => {
                self.failures.borrow_mut().remove(&key);
                Some(Image::from_rgba8(pixels))
            }
            Outcome::Missing => None,
            Outcome::Failed(reason) => {
                let mut failures = self.failures.borrow_mut();
                let count = failures.entry(key.clone()).or_default();
                if *count == 0 {
                    log::info!("a cover will be tried again: {reason}");
                }
                retry = Some(Duration::from_secs(5 << (*count).min(6)));
                *count += 1;
                None
            }
        };
        let mut cache = self.cache.borrow_mut();
        if cache.entries.len() >= KEPT {
            // Drop the older half at once, so that this stays rare.
            let mut ages: Vec<_> = cache.entries.values().map(|e| e.used).collect();
            ages.sort_unstable();
            let limit = ages[ages.len() / 2];
            cache.entries.retain(|_, e| e.used > limit);
        }
        let used = cache.clock;
        cache.entries.insert(key, Entry { image, used });
        retry
    }

    /// Forgets that this failed, so that it is fetched when it is drawn next.
    pub fn retry(&self, key: &Key) {
        let mut cache = self.cache.borrow_mut();
        if cache.entries.get(key).is_some_and(|e| e.image.is_none()) {
            cache.entries.remove(key);
        }
    }

    /// Looks again for artwork that was missing, after a sync.
    pub fn retry_missing(&self) {
        self.failures.borrow_mut().clear();
        self.cache.borrow_mut().entries.retain(|_, e| e.image.is_some());
    }
}

impl Drop for Artwork {
    fn drop(&mut self) {
        locked(&self.requests.0).closed = true;
        self.requests.1.notify_all();
    }
}

fn next(requests: &(Mutex<Requests>, Condvar)) -> Option<(Key, LibraryTrack)> {
    let mut guard = locked(&requests.0);
    loop {
        if guard.closed {
            return None;
        }
        if let Some(request) = guard.waiting.pop_back() {
            return Some(request);
        }
        guard = requests.1.wait(guard).expect("no thread has panicked with this lock");
    }
}

fn map<T, U>(outcome: Outcome<T>, f: impl FnOnce(T) -> U) -> Outcome<U> {
    match outcome {
        Outcome::Found(value) => Outcome::Found(f(value)),
        Outcome::Missing => Outcome::Missing,
        Outcome::Failed(reason) => Outcome::Failed(reason),
    }
}

/// From the disk or else the source. Also returns whether it is up to date.
fn load(library: &Library, disk: &Disk, track: &LibraryTrack, size: u32) -> (Outcome<RgbaImage>, bool) {
    match disk.read(track, size) {
        Some((image, fresh)) => (Outcome::Found(image), fresh),
        None => (fetch(library, disk, track, size), true),
    }
}

/// From the source; what it finds is kept on disk.
fn fetch(library: &Library, disk: &Disk, track: &LibraryTrack, size: u32) -> Outcome<RgbaImage> {
    let bytes = match library.artwork(track, size) {
        Ok(Some(bytes)) => bytes,
        // The latter when its source was just removed.
        Ok(None) | Err(Error::NotFound(_)) => return Outcome::Missing,
        Err(e) => return Outcome::Failed(format!("{}: {e}", track.title)),
    };
    let image = match image::load_from_memory(&bytes) {
        Ok(image) => image,
        Err(e) => {
            log::info!("unreadable artwork for {}: {e}", track.title);
            return Outcome::Missing;
        }
    };
    let image = if image.width().min(image.height()) > size {
        image.resize_to_fill(size, size, FilterType::Triangle)
    } else {
        image
    };
    let image = image.into_rgba8();
    disk.write(track, size, &image);
    Outcome::Found(image)
}

/// Puts the large cover of the next track on disk.
pub fn prepare(library: &Library, disk: &Disk, track: &LibraryTrack) {
    if track.artwork_id.is_some() && disk.path(track, COVER).is_some_and(|p| !p.exists()) {
        fetch(library, disk, track, COVER);
    }
}

/// What the player shows of a track's artwork.
pub struct Cover {
    pub image: Pixels,
    /// The window's background.
    pub backdrop: Pixels,
    /// The visualizer's, from top to bottom.
    pub colors: [[u8; 3]; 2],
    /// The one that stands out from the window, if the cover has colors.
    pub accent: Option<[u8; 3]>,
}

pub fn cover(library: &Library, disk: &Disk, track: &LibraryTrack) -> Option<Cover> {
    let (Outcome::Found(cover), _) = load(library, disk, track, COVER) else { return None };
    // Blurring a tiny copy and scaling it up looks the same as a large blur, at almost no cost.
    let tiny = imageops::resize(&cover, 24, 24, FilterType::Triangle);
    let soft = imageops::blur(&tiny, 2.5);
    // Less tiny, so that small details keep their color.
    let accent = accent::of_cover(&imageops::resize(&cover, 64, 64, FilterType::Triangle), &soft);
    let backdrop = DynamicImage::ImageRgba8(soft).resize_exact(256, 256, FilterType::CatmullRom).into_rgba8();
    Some(Cover { image: pixels(&cover), backdrop: pixels(&backdrop), colors: colors(&tiny), accent })
}

/// The cover's most vivid color, and another vivid one that differs from it.
fn colors(tiny: &RgbaImage) -> [[u8; 3]; 2] {
    let vivid = |c: &[f32; 3]| {
        let (high, low) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        (high - low) * (0.3 + high)
    };
    let all: Vec<[f32; 3]> =
        tiny.pixels().map(|p| [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0)).collect();
    let best = |score: &dyn Fn(&[f32; 3]) -> f32| {
        all.iter().copied().max_by(|a, b| score(a).total_cmp(&score(b))).unwrap_or([1.0; 3])
    };
    let first = best(&vivid);
    let distance = |c: &[f32; 3]| (0..3).map(|i| (c[i] - first[i]).abs()).sum::<f32>();
    let second = best(&|c| (0.05 + vivid(c)) * distance(c));
    // Dark colors would disappear on the dark panel.
    [first, second].map(|c| {
        let high = c[0].max(c[1]).max(c[2]).max(0.01);
        c.map(|v| ((v * (0.92 / high).max(1.0) * 0.88 + 0.12).min(1.0) * 255.0) as u8)
    })
}

fn pixels(image: &RgbaImage) -> Pixels {
    Pixels::clone_from_slice(image.as_raw(), image.width(), image.height())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Instant;

    use kokum_core::db::Db;
    use kokum_core::secrets::MemorySecrets;
    use kokum_core::*;

    use super::*;

    /// A slow server. Cover "bad" fails, and "none" doesn't exist.
    struct Slow(Arc<AtomicUsize>);

    impl LibraryProvider for Slow {
        fn check(&self) -> Result<()> {
            Ok(())
        }
        fn scan(&self, _: &KnownTracks, _: &mut ScanSink) -> Result<Scan> {
            Ok(Scan::Complete)
        }
        fn stream(&self, _: &str) -> Result<StreamSource> {
            Err(Error::NotFound("track"))
        }
        fn artwork(&self, id: &str, size: u32) -> Result<Option<Vec<u8>>> {
            self.0.fetch_add(1, SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            match id {
                "bad" => return Err(Error::Offline("no answer".into())),
                "none" => return Ok(None),
                _ => {}
            }
            let mut png = Cursor::new(Vec::new());
            RgbaImage::from_pixel(size, size, image::Rgba([200, 40, 90, 255]))
                .write_to(&mut png, ImageFormat::Png)
                .unwrap();
            Ok(Some(png.into_inner()))
        }
    }

    fn library() -> (Arc<Library>, i64, Arc<AtomicUsize>) {
        let fetched = Arc::new(AtomicUsize::new(0));
        let counter = fetched.clone();
        let mut registry = ProviderRegistry::default();
        registry.register(ProviderDescriptor {
            kind: "slow",
            name: "Slow",
            description: "",
            note: "",
            playlists: PlaylistSync::Off,
            fields: &[],
            build: Arc::new(move |_| Ok(Arc::new(Slow(counter.clone())))),
        });
        let db = Db::in_memory().unwrap();
        let library = Library::new(db, registry, Arc::new(MemorySecrets::default()));
        let id = library.add_source("slow", "", &Settings::new()).unwrap();
        (Arc::new(library), id, fetched)
    }

    fn track(source_id: i64, artwork: &str) -> LibraryTrack {
        LibraryTrack { source_id, artwork_id: Some(artwork.into()), ..Default::default() }
    }

    type Results = Receiver<(Key, Outcome<Pixels>)>;

    fn artwork(library: &Arc<Library>, dir: &Path) -> (Artwork, Results) {
        let (sender, results) = channel();
        let ready = move |key, outcome| drop(sender.send((key, outcome)));
        (Artwork::new(library, Disk(Some(dir.into())), ready), results)
    }

    #[test]
    fn covers_are_fetched_once_and_then_come_from_the_disk() {
        let (library, id, fetched) = library();
        let dir = tempfile::tempdir().unwrap();
        for round in 0..2 {
            let (artwork, results) = artwork(&library, dir.path());
            let begin = Instant::now();
            for i in 0..24 {
                assert!(artwork.thumb(&track(id, &i.to_string())).is_none());
            }
            for _ in 0..24 {
                let (key, outcome) = results.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(matches!(&outcome, Outcome::Found(p) if p.width() == THUMB), "{key:?}");
                assert_eq!(artwork.store(key, outcome), None);
            }
            println!("round {round}: 24 covers in {:?}", begin.elapsed());
            assert!(artwork.thumb(&track(id, "7")).is_some());
            assert_eq!(fetched.load(SeqCst), 24);
        }
    }

    #[test]
    fn failures_are_tried_again_and_missing_covers_are_not() {
        let (library, id, fetched) = library();
        let dir = tempfile::tempdir().unwrap();
        let (artwork, results) = artwork(&library, dir.path());
        let mut waits = Vec::new();
        for _ in 0..2 {
            assert!(artwork.thumb(&track(id, "bad")).is_none());
            let (key, outcome) = results.recv_timeout(Duration::from_secs(5)).unwrap();
            waits.push(artwork.store(key.clone(), outcome).unwrap().as_secs());
            artwork.retry(&key);
        }
        assert_eq!(waits, [5, 10]);
        artwork.thumb(&track(id, "none"));
        let (key, outcome) = results.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(outcome, Outcome::Missing));
        assert_eq!(artwork.store(key, outcome), None);
        artwork.thumb(&track(id, "none"));
        assert_eq!(fetched.load(SeqCst), 3);
    }

    #[test]
    fn what_is_on_screen_goes_first() {
        let (library, id, _) = library();
        let dir = tempfile::tempdir().unwrap();
        let (artwork, _results) = artwork(&library, dir.path());
        // Keeps the workers busy.
        (0..WORKERS).for_each(|i| drop(artwork.thumb(&track(id, &format!("busy{i}")))));
        while !artwork.requests.0.lock().unwrap().waiting.is_empty() {
            std::thread::yield_now();
        }
        artwork.thumb(&track(id, "seen"));
        artwork.ahead(&track(id, "next"));
        artwork.ahead(&track(id, "later"));
        let order = || -> Vec<String> {
            let requests = artwork.requests.0.lock().unwrap();
            requests.waiting.iter().rev().map(|(k, _)| k.artwork.clone()).collect()
        };
        assert_eq!(order(), ["seen", "next", "later"]);
        artwork.thumb(&track(id, "later"));
        assert_eq!(order(), ["later", "seen", "next"]);
    }

    #[test]
    fn pictures_are_made_square_and_small() {
        let dir = tempfile::tempdir().unwrap();
        // The name doesn't matter.
        let path = dir.path().join("picture.txt");
        RgbaImage::from_pixel(1200, 700, image::Rgba([1, 2, 3, 255]))
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        let (data, shown) = import(&path).unwrap();
        assert_eq!((shown.width(), shown.height()), (COVER, COVER));
        assert_eq!(image::load_from_memory(&data).unwrap().width(), COVER);
        std::fs::write(&path, "text").unwrap();
        assert!(import(&path).is_err());
    }

    #[test]
    fn old_covers_and_those_of_removed_sources_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let disk = Disk(Some(dir.path().into()));
        let image = RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        let see_through = RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 100]));
        disk.write(&track(1, "a"), 8, &image);
        disk.write(&track(2, "a"), 8, &see_through);
        std::fs::create_dir(dir.path().join("notes")).unwrap();
        assert_eq!(disk.read(&track(2, "a"), 8).unwrap(), (see_through, true));
        disk.clean(&[2], u64::MAX);
        assert!(disk.read(&track(1, "a"), 8).is_none());
        assert!(disk.read(&track(2, "a"), 8).is_some());
        disk.clean(&[2], 0);
        assert!(disk.read(&track(2, "a"), 8).is_none());
        assert!(dir.path().join("notes").exists());
    }

    #[test]
    fn colors_come_from_the_cover_and_are_bright() {
        // Mostly grey, with some dark red and blue.
        let cover = RgbaImage::from_fn(24, 24, |x, _| {
            image::Rgba(if x < 4 {
                [120, 10, 10, 255]
            } else if x < 8 {
                [10, 20, 110, 255]
            } else {
                [90, 90, 90, 255]
            })
        });
        let [first, second] = colors(&cover);
        assert!(first[0] > 200 && first[0] > first[2] + 80, "{first:?}");
        assert!(second[2] > 200 && second[2] > second[0] + 80, "{second:?}");
        let [grey, _] = colors(&RgbaImage::from_pixel(24, 24, image::Rgba([0, 0, 0, 255])));
        assert!(grey[0] == grey[1] && grey[1] == grey[2]);
    }
}
