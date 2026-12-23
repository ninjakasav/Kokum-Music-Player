//! The Subsonic API: Navidrome and every other compatible server.

use std::sync::Arc;

use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use ureq::Agent;

use super::http::{self, PAGE};
use crate::provider::*;
use crate::{Error, RemotePlaylist, Result, Track};

const FIELDS: &[Field] = &[
    Field {
        key: "url",
        label: "Server address",
        placeholder: "https://music.example.com",
        kind: FieldKind::Url,
        required: true,
    },
    Field { key: "username", label: "User name", placeholder: "", kind: FieldKind::Text, required: true },
    Field { key: "password", label: "Password", placeholder: "", kind: FieldKind::Secret, required: true },
    Field {
        key: "max_bitrate",
        label: "Maximum bitrate (kbps)",
        placeholder: "Empty for original quality",
        kind: FieldKind::Text,
        required: false,
    },
];

/// Album requests at a time: quick over a slow connection, and light on a small server.
const PARALLEL: usize = 6;

/// How the whole library is listed.
#[derive(Clone, Copy, PartialEq)]
enum Listing {
    /// An empty `search3` returns every song. Fast, but not every server does it.
    Search,
    /// Album list, then one request per album. Works everywhere.
    Albums,
}

pub fn navidrome() -> ProviderDescriptor {
    ProviderDescriptor {
        kind: "navidrome",
        name: "Navidrome",
        description: "A Navidrome server",
        fields: FIELDS,
        build: Arc::new(|s| SubsonicProvider::build(s, Listing::Search)),
    }
}

pub fn subsonic() -> ProviderDescriptor {
    ProviderDescriptor {
        kind: "subsonic",
        name: "Subsonic",
        description: "Any Subsonic-compatible server",
        fields: FIELDS,
        build: Arc::new(|s| SubsonicProvider::build(s, Listing::Albums)),
    }
}

struct SubsonicProvider {
    agent: Agent,
    base: String,
    username: String,
    token: String,
    salt: String,
    max_bitrate: Option<u32>,
    listing: Listing,
}

impl SubsonicProvider {
    fn build(settings: &Settings, listing: Listing) -> Result<Arc<dyn LibraryProvider>> {
        let get = |key: &str| settings.get(key).cloned().unwrap_or_default();
        let base = http::base_url(settings.get("url"))?;
        let max_bitrate = match settings.get("max_bitrate") {
            Some(v) => {
                Some(v.parse().map_err(|_| Error::Settings("The maximum bitrate must be a number".into()))?)
            }
            None => None,
        };
        let salt = format!("{:016x}", rand::random::<u64>());
        Ok(Arc::new(Self {
            agent: http::agent(),
            base: base.strip_suffix("/rest").unwrap_or(&base).to_owned(),
            username: get("username"),
            token: format!("{:x}", md5::compute(get("password") + &salt)),
            salt,
            max_bitrate,
            listing,
        }))
    }

    /// Holds the sign-in token: never log it.
    fn url(&self, method: &str, params: &[(&str, &str)]) -> String {
        let auth = [
            ("u", self.username.as_str()),
            ("t", &self.token),
            ("s", &self.salt),
            ("v", "1.16.1"),
            ("c", http::CLIENT),
            ("f", "json"),
        ];
        let query: Vec<_> =
            auth.iter().chain(params).map(|(k, v)| format!("{k}={}", http::encode(v))).collect();
        format!("{}/rest/{method}.view?{}", self.base, query.join("&"))
    }

    fn call<T: DeserializeOwned>(&self, method: &str, params: &[(&str, &str)]) -> Result<T> {
        let response = self.agent.get(self.url(method, params)).call().map_err(http::error)?;
        parse(&http::bytes(response)?)
    }

    fn playlist_list(&self) -> Result<Vec<Ref>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default)]
            playlists: List,
        }
        #[derive(Deserialize, Default)]
        struct List {
            #[serde(default)]
            playlist: Vec<Ref>,
        }
        Ok(self.call::<Reply>("getPlaylists", &[])?.playlists.playlist)
    }

    fn change_playlist(&self, method: &str, params: &[(&str, &str)]) -> Result<()> {
        self.call::<serde_json::Value>(method, params).map(drop).map_err(|e| match e {
            // Such as a playlist that another user shares.
            Error::Auth(reason) => {
                Error::Remote(format!("this account can't change the playlist ({reason})"))
            }
            e => e,
        })
    }
}

/// Some servers accept a change without making it.
fn not_kept() -> Error {
    Error::Remote("the server accepted the change but didn't keep it".into())
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(rename = "subsonic-response")]
        response: serde_json::Value,
    }
    #[derive(Deserialize)]
    struct Status {
        status: String,
        error: Option<Failure>,
    }
    #[derive(Deserialize)]
    struct Failure {
        code: i32,
        #[serde(default)]
        message: String,
    }
    let envelope: Envelope =
        serde_json::from_slice(body).map_err(|_| Error::Remote("this isn't a Subsonic server".into()))?;
    let status = Status::deserialize(&envelope.response)?;
    if status.status != "ok" {
        let e = status.error.unwrap_or(Failure { code: 0, message: "unknown error".into() });
        return Err(match e.code {
            40..=44 | 50 => Error::Auth(e.message),
            70 => Error::NotFound("item"),
            _ => Error::Remote(e.message),
        });
    }
    Ok(T::deserialize(envelope.response)?)
}

/// Old servers send numeric ids.
fn id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Id {
        Text(String),
        Number(i64),
    }
    Ok(match Id::deserialize(d)? {
        Id::Text(s) => s,
        Id::Number(n) => n.to_string(),
    })
}

fn optional_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    id(d).map(Some)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Song {
    #[serde(deserialize_with = "id")]
    id: String,
    title: String,
    artist: String,
    display_album_artist: String,
    /// One by one; only from OpenSubsonic servers.
    artists: Vec<Named>,
    album_artists: Vec<Named>,
    album: String,
    genre: String,
    year: Option<i32>,
    track: Option<u32>,
    disc_number: Option<u32>,
    duration: u64,
    created: String,
    #[serde(deserialize_with = "optional_id")]
    cover_art: Option<String>,
    starred: Option<String>,
    play_count: Option<u32>,
    /// When it was last played; only from OpenSubsonic servers.
    played: Option<String>,
    is_video: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Named {
    name: String,
}

impl From<Song> for Track {
    fn from(s: Song) -> Self {
        Track {
            remote_id: s.id,
            title: s.title,
            artist: s.artist,
            album: s.album,
            album_artist: s.display_album_artist,
            artists: s.artists.into_iter().map(|a| a.name).collect(),
            album_artists: s.album_artists.into_iter().map(|a| a.name).collect(),
            genre: s.genre,
            year: s.year,
            track_no: s.track,
            disc_no: s.disc_number,
            duration_ms: s.duration * 1000,
            added_at: http::unix_time(&s.created).unwrap_or(0),
            artwork_id: s.cover_art,
            favorite: Some(s.starred.is_some()),
            play_count: s.play_count,
            played_at: s.played.as_deref().and_then(http::unix_time),
            version: None,
        }
    }
}

#[derive(Deserialize)]
struct Ref {
    #[serde(deserialize_with = "id")]
    id: String,
    #[serde(default)]
    name: String,
}

impl LibraryProvider for SubsonicProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities { favorites: true, playlists: true, edit_playlists: true, playback_reports: true }
    }

    fn check(&self) -> Result<()> {
        self.call::<serde_json::Value>("ping", &[]).map(drop)
    }

    fn scan(&self, _known: &KnownTracks, sink: &mut ScanSink) -> Result<Scan> {
        let size = PAGE.to_string();
        let mut emit = |songs: Vec<Song>| -> Result<()> {
            for song in songs.into_iter().filter(|s| !s.is_video) {
                sink(ScanItem::Track(Box::new(song.into())))?;
            }
            Ok(())
        };
        if self.listing == Listing::Search {
            #[derive(Deserialize)]
            struct Page {
                #[serde(rename = "searchResult3", default)]
                result: Songs,
            }
            #[derive(Deserialize, Default)]
            struct Songs {
                #[serde(default)]
                song: Vec<Song>,
            }
            for page in 0.. {
                let offset = (page * PAGE).to_string();
                let page: Page = self.call(
                    "search3",
                    &[
                        ("query", ""),
                        ("artistCount", "0"),
                        ("albumCount", "0"),
                        ("songCount", &size),
                        ("songOffset", &offset),
                    ],
                )?;
                let count = page.result.song.len();
                emit(page.result.song)?;
                if count < PAGE {
                    break;
                }
            }
            return Ok(Scan::Complete);
        }

        #[derive(Deserialize)]
        struct Page {
            #[serde(rename = "albumList2", default)]
            list: Albums,
        }
        #[derive(Deserialize, Default)]
        struct Albums {
            #[serde(default)]
            album: Vec<Ref>,
        }
        #[derive(Deserialize)]
        struct AlbumReply {
            album: Album,
        }
        #[derive(Deserialize)]
        struct Album {
            #[serde(default)]
            song: Vec<Song>,
        }
        for page in 0.. {
            let offset = (page * PAGE).to_string();
            let page: Page = self.call(
                "getAlbumList2",
                &[("type", "alphabeticalByName"), ("size", &size), ("offset", &offset)],
            )?;
            for albums in page.list.album.chunks(PARALLEL) {
                let replies: Vec<Result<AlbumReply>> = std::thread::scope(|scope| {
                    let requests: Vec<_> = albums
                        .iter()
                        .map(|album| scope.spawn(|| self.call("getAlbum", &[("id", &album.id)])))
                        .collect();
                    requests.into_iter().map(|r| r.join().expect("a request doesn't panic")).collect()
                });
                for reply in replies {
                    match reply {
                        Ok(reply) => emit(reply.album.song)?,
                        // Removed since the list was read.
                        Err(Error::NotFound(_)) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            if page.list.album.len() < PAGE {
                break;
            }
        }
        Ok(Scan::Complete)
    }

    fn stream(&self, remote_id: &str) -> Result<StreamSource> {
        let bitrate = self.max_bitrate.map(|b| b.to_string());
        let quality = match &bitrate {
            Some(b) => ("maxBitRate", b.as_str()),
            None => ("format", "raw"),
        };
        Ok(StreamSource { location: self.url("stream", &[("id", remote_id), quality]), headers: Vec::new() })
    }

    fn artwork(&self, artwork_id: &str, size: u32) -> Result<Option<Vec<u8>>> {
        let url = self.url("getCoverArt", &[("id", artwork_id), ("size", &size.to_string())]);
        let response = match self.agent.get(url).config().timeout_global(http::ARTWORK_TIMEOUT).build().call()
        {
            Err(ureq::Error::StatusCode(404)) => return Ok(None),
            other => other.map_err(http::error)?,
        };
        // Failures arrive as JSON with status 200.
        let is_image = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("image/"));
        let body = http::bytes(response)?;
        if is_image {
            return Ok(Some(body));
        }
        match parse::<serde_json::Value>(&body) {
            Err(Error::NotFound(_)) | Ok(_) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn playlists(&self) -> Result<Vec<RemotePlaylist>> {
        #[derive(Deserialize)]
        struct One {
            playlist: Entries,
        }
        #[derive(Deserialize)]
        struct Entries {
            #[serde(default)]
            entry: Vec<Ref>,
        }
        self.playlist_list()?
            .into_iter()
            .map(|p| {
                let one: One = self.call("getPlaylist", &[("id", &p.id)])?;
                let track_ids = one.playlist.entry.into_iter().map(|e| e.id).collect();
                Ok(RemotePlaylist { remote_id: p.id, name: p.name, track_ids })
            })
            .collect()
    }

    fn rename_playlist(&self, remote_id: &str, name: &str) -> Result<()> {
        self.change_playlist("updatePlaylist", &[("playlistId", remote_id), ("name", name)])?;
        let kept = self.playlist_list()?.iter().any(|p| p.id == remote_id && p.name == name);
        if kept { Ok(()) } else { Err(not_kept()) }
    }

    fn delete_playlist(&self, remote_id: &str) -> Result<()> {
        match self.change_playlist("deletePlaylist", &[("id", remote_id)]) {
            Err(Error::NotFound(_)) => return Ok(()),
            other => other?,
        }
        let gone = self.playlist_list()?.iter().all(|p| p.id != remote_id);
        if gone { Ok(()) } else { Err(not_kept()) }
    }

    fn favorites(&self) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default)]
            starred2: Starred,
        }
        #[derive(Deserialize, Default)]
        struct Starred {
            #[serde(default)]
            song: Vec<Ref>,
        }
        let reply: Reply = self.call("getStarred2", &[])?;
        Ok(reply.starred2.song.into_iter().map(|s| s.id).collect())
    }

    fn set_favorite(&self, remote_id: &str, favorite: bool) -> Result<()> {
        let method = if favorite { "star" } else { "unstar" };
        self.call::<serde_json::Value>(method, &[("id", remote_id)]).map(drop)
    }

    fn report_playback(&self, remote_id: &str, report: PlaybackReport) -> Result<()> {
        let submission = if report == PlaybackReport::Played { "true" } else { "false" };
        self.call::<serde_json::Value>("scrobble", &[("id", remote_id), ("submission", submission)]).map(drop)
    }
}
