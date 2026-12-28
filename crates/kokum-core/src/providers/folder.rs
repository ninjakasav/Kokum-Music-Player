//! Folders of audio files, on this computer or on a mounted network share.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::PictureType;
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};
use walkdir::WalkDir;

use super::best;
use crate::PlaylistSync;
use crate::provider::*;
use crate::{Error, LibraryTrack, Lyrics, Result, Track, Traits};

const EXTENSIONS: &[&str] =
    &["aac", "aif", "aiff", "ape", "flac", "m4a", "mp3", "mpc", "oga", "ogg", "opus", "wav", "wma", "wv"];
const COVERS: &[&str] = &["cover", "folder", "front", "album"];

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Local,
    Network,
}

pub fn local() -> ProviderDescriptor {
    ProviderDescriptor {
        kind: "local-folder",
        name: "Local folder",
        description: "Music files on this computer",
        note: "New, changed and deleted files show up by themselves. Kokum never changes your files. Favorites, play counts and playlists with this music stay \
               in Kokum, on this computer.",
        playlists: PlaylistSync::Off,
        remote: false,
        fields: &[Field {
            key: "path",
            label: "Folder",
            placeholder: "/home/me/Music",
            kind: FieldKind::Path,
            required: true,
        }],
        build: Arc::new(|s| FolderProvider::build(s, Place::Local)),
    }
}

pub fn network() -> ProviderDescriptor {
    ProviderDescriptor {
        kind: "network-folder",
        name: "Network folder",
        description: "A mounted SMB, NFS or WebDAV share",
        note: "The share has to be mounted before Kokum can sync or play it. Changes there show up with the \
               next sync, or when Kokum starts. Kokum never changes its files. \
               Favorites, play counts and playlists with this music stay in Kokum, on this computer.",
        playlists: PlaylistSync::Off,
        remote: true,
        fields: &[Field {
            key: "path",
            label: "Mounted folder",
            placeholder: "/mnt/nas/music or \\\\nas\\music",
            kind: FieldKind::Path,
            required: true,
        }],
        build: Arc::new(|s| FolderProvider::build(s, Place::Network)),
    }
}

struct FolderProvider {
    root: PathBuf,
    place: Place,
}

/// In a Flatpak, a folder that is there can still be out of reach.
fn sandbox_hint() -> &'static str {
    if cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists() {
        ". This Flatpak may only see your Music folder and mounted drives; Flatseal can allow more"
    } else {
        ""
    }
}

impl FolderProvider {
    fn build(settings: &Settings, place: Place) -> Result<Arc<dyn LibraryProvider>> {
        let root = PathBuf::from(settings.get("path").map_or("", String::as_str));
        if !root.is_absolute() {
            return Err(Error::Settings("The folder must be a full path".into()));
        }
        Ok(Arc::new(Self { root, place }))
    }

    /// Ids are paths relative to the root, so a share can be mounted elsewhere later.
    fn resolve(&self, remote_id: &str) -> Result<PathBuf> {
        let relative = Path::new(remote_id);
        if !relative.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(Error::NotFound("track"));
        }
        Ok(self.root.join(relative))
    }
}

impl LibraryProvider for FolderProvider {
    fn check(&self) -> Result<()> {
        match std::fs::read_dir(&self.root) {
            Ok(_) => Ok(()),
            Err(e) if self.place == Place::Network => Err(Error::Offline(format!(
                "{} ({e}). Is the share mounted?{}",
                self.root.display(),
                sandbox_hint()
            ))),
            Err(e) => Err(Error::Offline(format!("{} ({e}){}", self.root.display(), sandbox_hint()))),
        }
    }

    fn scan(&self, known: &KnownTracks, sink: &mut ScanSink) -> Result<Scan> {
        self.check()?;
        let mut result = Scan::Complete;
        let mut found = 0usize;
        for entry in WalkDir::new(&self.root).follow_links(true).sort_by_file_name() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    log::warn!("skipped while scanning: {e}");
                    result = Scan::Partial;
                    continue;
                }
            };
            if !entry.file_type().is_file() || !is_music(entry.path()) {
                continue;
            }
            let relative = entry.path().strip_prefix(&self.root).unwrap_or(entry.path());
            let Some(remote_id) = relative.to_str() else {
                log::warn!("skipped a file whose name isn't valid Unicode: {}", relative.display());
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                result = Scan::Partial;
                continue;
            };
            let modified =
                meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
            let version = format!("{}:{}", modified.as_millis(), meta.len());
            found += 1;
            if known.get(remote_id).is_some_and(|v| v.as_deref() == Some(&version)) {
                sink(ScanItem::Unchanged(remote_id.into()))?;
                continue;
            }
            let mut track = read_track(entry.path(), remote_id);
            track.added_at = modified.as_secs() as i64;
            track.version = Some(version);
            sink(ScanItem::Track(Box::new(track)))?;
        }
        // A mount point without its share or drive looks like an empty folder.
        if found == 0 && !known.is_empty() {
            let hint = match self.place {
                Place::Local => "Is its drive connected? If you deleted the music, remove this source",
                Place::Network => "Is the share mounted?",
            };
            return Err(Error::Offline(format!("there is no music in {}. {hint}", self.root.display())));
        }
        Ok(result)
    }

    fn stream(&self, remote_id: &str) -> Result<StreamSource> {
        let path = self.resolve(remote_id)?;
        if !path.is_file() {
            return Err(Error::Offline(format!("{} can't be read", path.display())));
        }
        let location = path.to_str().ok_or(Error::NotFound("track"))?.to_owned();
        Ok(StreamSource { location, ..Default::default() })
    }

    fn watch(&self) -> Option<PathBuf> {
        // The system doesn't know what others do on a share.
        (self.place == Place::Local).then(|| self.root.clone())
    }

    fn has_track(&self, remote_id: &str) -> Result<bool> {
        Ok(self.resolve(remote_id)?.is_file())
    }

    /// The embedded cover, else `cover.jpg` and friends beside the file.
    fn artwork(&self, artwork_id: &str, _size: u32) -> Result<Option<Vec<u8>>> {
        let path = self.resolve(artwork_id)?;
        if let Ok(file) = lofty::probe::read_from_path(&path) {
            let pictures = || file.tags().iter().flat_map(Tag::pictures);
            let cover =
                pictures().find(|p| p.pic_type() == PictureType::CoverFront).or_else(|| pictures().next());
            if let Some(picture) = cover {
                return Ok(Some(picture.data().to_vec()));
            }
        }
        let Some(folder) = path.parent() else { return Ok(None) };
        for entry in std::fs::read_dir(folder)?.flatten() {
            let path = entry.path();
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            if COVERS.contains(&stem.as_str()) && has_extension(&path, &["jpg", "jpeg", "png", "webp"]) {
                return Ok(Some(std::fs::read(path)?));
            }
        }
        Ok(None)
    }

    /// The `.lrc` file beside the track, else its tags.
    fn lyrics(&self, track: &LibraryTrack) -> Result<Option<Lyrics>> {
        let path = self.resolve(&track.remote_id)?;
        for extension in ["lrc", "LRC"] {
            // Old ones aren't always Unicode; most of their letters are the same.
            if let Ok(text) = std::fs::read(path.with_extension(extension))
                && let Some(lyrics) = Lyrics::parse(&String::from_utf8_lossy(&text))
            {
                return Ok(Some(lyrics));
            }
        }
        if !path.is_file() {
            return Err(Error::Offline(format!("{} can't be read", path.display())));
        }
        let mut options = ParseOptions::new();
        options.read_cover_art(false);
        let Ok(file) = Probe::open(&path).map(|p| p.options(options)).and_then(Probe::read) else {
            return Ok(None);
        };
        let texts = |key| file.tags().iter().flat_map(move |tag| tag.get_strings(key));
        let found = texts(ItemKey::Lyrics).chain(texts(ItemKey::UnsyncLyrics)).filter_map(Lyrics::parse);
        // Either tag can have times.
        Ok(best(found.collect()))
    }
}

fn has_extension(path: &Path, list: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| list.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// By its name.
pub fn is_music(path: &Path) -> bool {
    has_extension(path, EXTENSIONS)
}

/// Falls back to the file name when there are no readable tags.
fn read_track(path: &Path, remote_id: &str) -> Track {
    let mut track = Track {
        remote_id: remote_id.into(),
        title: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        artwork_id: Some(remote_id.into()),
        ..Track::default()
    };
    let mut options = ParseOptions::new();
    options.read_cover_art(false);
    let file = match Probe::open(path).map(|p| p.options(options)).and_then(Probe::read) {
        Ok(file) => file,
        Err(e) => {
            log::warn!("no tags read from {}: {e}", path.display());
            return track;
        }
    };
    track.duration_ms = file.properties().duration().as_millis() as u64;
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        let text = |v: Option<std::borrow::Cow<str>>| v.map(|v| v.trim().to_owned()).unwrap_or_default();
        let title = text(tag.title());
        if !title.is_empty() {
            track.title = title;
        }
        track.artist = text(tag.artist());
        // One tag for each artist, in either of two ways.
        let listed = |key| tag.get_strings(key).map(|a| a.trim().to_owned()).collect::<Vec<_>>();
        track.artists = [ItemKey::TrackArtists, ItemKey::TrackArtist]
            .into_iter()
            .map(listed)
            .find(|artists| artists.len() > 1)
            .unwrap_or_default();
        track.album = text(tag.album());
        track.genre = text(tag.genre());
        track.album_artist = tag.get_string(ItemKey::AlbumArtist).unwrap_or("").trim().to_owned();
        track.album_artists = listed(ItemKey::AlbumArtist);
        track.year = tag.date().map(|d| i32::from(d.year));
        track.track_no = tag.track();
        track.disc_no = tag.disk();
        let first = |key| tag.get_string(key).unwrap_or("").trim();
        let number = |key| first(key).split_whitespace().next()?.replace(',', ".").parse::<f32>().ok();
        track.traits = Traits {
            genres: listed(ItemKey::Genre),
            moods: listed(ItemKey::Mood),
            language: first(ItemKey::Language).into(),
            isrc: first(ItemKey::Isrc).into(),
            tempo: number(ItemKey::Bpm).or_else(|| number(ItemKey::IntegerBpm)),
            gain: number(ItemKey::ReplayGainTrackGain),
            released: first(ItemKey::OriginalReleaseDate).get(..4).and_then(|y| y.parse().ok()),
        };
    }
    track
}
