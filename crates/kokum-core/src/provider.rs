//! The interface every library source implements, and the registry that lists them.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use crate::offline::Quality;
use crate::{Error, LibraryTrack, Lyrics, PlaylistSync, RemotePlaylist, Result, Track};

/// The setting with the fingerprint of the one certificate that the user has allowed for a server.
pub const CERTIFICATE: &str = "certificate";

/// Values for a provider's [`Field`]s, by key.
pub type Settings = BTreeMap<String, String>;

/// Tracks the index already has: remote id to version.
pub type KnownTracks = HashMap<String, Option<String>>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub favorites: bool,
    pub playback_reports: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScanItem {
    Track(Box<Track>),
    /// Still there, with the version the index has.
    Unchanged(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scan {
    /// Everything was listed: tracks that weren't seen are gone.
    Complete,
    /// Parts could not be read: nothing may be removed.
    Partial,
}

/// Receives what a scan finds. An error means "stop": return it from `scan`.
pub type ScanSink<'a> = dyn FnMut(ScanItem) -> Result<()> + 'a;

/// Something libmpv can open.
#[derive(Clone, Default, PartialEq)]
pub struct StreamSource {
    /// A path or URL. URLs may be signed: don't log them.
    pub location: String,
    pub headers: Vec<(String, String)>,
    /// How much louder it should be, in dB. The library fills this in: a stream may lack what the file
    /// says about it.
    pub gain: Option<f32>,
    /// For music that is made smaller while it is sent, so that nobody can seek in it: where to get it from
    /// a later time on. The seconds are missing at the end.
    pub part: Option<String>,
}

impl StreamSource {
    /// Its music from there on, if the source can do that.
    pub fn starting_at(&self, seconds: u64) -> Option<String> {
        self.part.as_ref().map(|part| format!("{part}{seconds}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackReport {
    Started,
    /// Listened to for long enough to count as a play, at this time in Unix seconds. It may be long ago.
    Played {
        at: i64,
    },
}

/// A configured library source. Calls may block; they are made on worker threads.
pub trait LibraryProvider: Send + Sync {
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    /// Verifies that the source can be reached with its settings.
    fn check(&self) -> Result<()>;

    /// Lists every track.
    fn scan(&self, known: &KnownTracks, sink: &mut ScanSink) -> Result<Scan>;

    fn stream(&self, remote_id: &str) -> Result<StreamSource>;

    /// To play it with no more than this many kbit/s, if the source can do that.
    fn stream_limited(&self, remote_id: &str, kbps: u32) -> Result<StreamSource> {
        self.download(remote_id, Quality::Limited(kbps))
    }

    /// What a copy of the track is made from. A source that can't make files smaller gives the original.
    fn download(&self, remote_id: &str, _quality: Quality) -> Result<StreamSource> {
        self.stream(remote_id)
    }

    /// The folder with all of its files, if the system reports what changes there. Only asked of providers
    /// without secrets.
    fn watch(&self) -> Option<PathBuf> {
        None
    }

    /// Whether a track is there. It tells the same library at a new address from another one.
    fn has_track(&self, _remote_id: &str) -> Result<bool> {
        Ok(true)
    }

    /// Encoded image data, or `None` when there is no artwork.
    fn artwork(&self, artwork_id: &str, size: u32) -> Result<Option<Vec<u8>>>;

    /// `None` when there are none.
    fn lyrics(&self, _track: &LibraryTrack) -> Result<Option<Lyrics>> {
        Ok(None)
    }

    // Playlists: what works is in ProviderDescriptor::playlists.

    fn playlists(&self) -> Result<Vec<RemotePlaylist>> {
        Err(Error::Unsupported("playlists"))
    }

    /// Makes an empty playlist and returns its id.
    fn create_playlist(&self, _name: &str) -> Result<String> {
        Err(Error::Unsupported("changing playlists"))
    }

    /// Fails when the playlist doesn't have the tracks `from` any more.
    fn set_playlist_tracks(&self, _remote_id: &str, _from: &[String], _to: &[String]) -> Result<()> {
        Err(Error::Unsupported("changing playlists"))
    }

    fn rename_playlist(&self, _remote_id: &str, _name: &str) -> Result<()> {
        Err(Error::Unsupported("changing playlists"))
    }

    /// Deletes it for good. One that is gone already is no error.
    fn delete_playlist(&self, _remote_id: &str) -> Result<()> {
        Err(Error::Unsupported("changing playlists"))
    }

    /// The ids of all favorite tracks: a quick way to notice changes between scans.
    fn favorites(&self) -> Result<Vec<String>> {
        Err(Error::Unsupported("favorites"))
    }

    /// Ends with the first failure, so some may be changed even then.
    fn set_favorites(&self, _remote_ids: &[&str], _favorite: bool) -> Result<()> {
        Err(Error::Unsupported("favorites"))
    }

    /// [`Error::NotFound`] means that the server doesn't have the track.
    fn report_playback(&self, _remote_id: &str, _report: PlaybackReport) -> Result<()> {
        Err(Error::Unsupported("playback reports"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Path,
    Url,
    /// Kept in the keychain.
    Secret,
    /// A certificate's fingerprint. Not in the forms: it is there once the user has allowed one.
    Certificate,
}

/// One setting; the forms to add and edit a source are built from these.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub kind: FieldKind,
    pub required: bool,
}

impl Field {
    /// For servers.
    pub const CERTIFICATE: Self = Self {
        key: CERTIFICATE,
        label: "Certificate",
        placeholder: "",
        kind: FieldKind::Certificate,
        required: false,
    };
}

type Build = dyn Fn(&Settings) -> Result<Arc<dyn LibraryProvider>> + Send + Sync;

#[derive(Clone)]
pub struct ProviderDescriptor {
    /// Stored with each source: never change it.
    pub kind: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// What doesn't work with it, for the user.
    pub note: &'static str,
    /// The most that it can do for playlists.
    pub playlists: PlaylistSync,
    /// Its music can be out of reach, so that copies help.
    pub remote: bool,
    pub fields: &'static [Field],
    /// Creates the provider without contacting it.
    pub build: Arc<Build>,
}

impl ProviderDescriptor {
    pub fn secrets(&self) -> impl Iterator<Item = &'static Field> + use<> {
        self.fields.iter().filter(|f| f.kind == FieldKind::Secret)
    }

    /// Trims the values, drops unknown and empty ones, and checks the required ones.
    pub fn clean(&self, settings: &Settings) -> Result<Settings> {
        let mut out = Settings::new();
        for field in self.fields {
            let raw = settings.get(field.key).map_or("", String::as_str);
            // Spaces can be part of a password.
            let value = if field.kind == FieldKind::Secret { raw } else { raw.trim() };
            if !value.is_empty() {
                out.insert(field.key.into(), value.into());
            } else if field.required {
                return Err(Error::Settings(format!("{} is required", field.label)));
            }
        }
        Ok(out)
    }
}

#[derive(Default, Clone)]
pub struct ProviderRegistry {
    descriptors: Vec<ProviderDescriptor>,
}

impl ProviderRegistry {
    /// Local and network folders, Navidrome, Subsonic and Jellyfin.
    pub fn with_builtin() -> Self {
        let mut registry = Self::default();
        for descriptor in crate::providers::builtin() {
            registry.register(descriptor);
        }
        registry
    }

    /// Adds a provider, replacing one of the same kind.
    pub fn register(&mut self, descriptor: ProviderDescriptor) {
        self.descriptors.retain(|d| d.kind != descriptor.kind);
        self.descriptors.push(descriptor);
    }

    pub fn get(&self, kind: &str) -> Result<&ProviderDescriptor> {
        self.descriptors.iter().find(|d| d.kind == kind).ok_or(Error::NotFound("provider"))
    }

    pub fn iter(&self) -> impl Iterator<Item = &ProviderDescriptor> {
        self.descriptors.iter()
    }
}
