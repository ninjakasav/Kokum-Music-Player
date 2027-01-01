//! The Subsonic API: Navidrome and every other compatible server.

use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;
use ureq::Agent;

use super::best;
use super::http::{self, PAGE};
use super::relay::Relay;
use crate::offline::Quality;
use crate::provider::*;
use crate::{Error, LibraryTrack, Lyrics, LyricsLine, PlaylistSync, RemotePlaylist, Result, Track, Traits};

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
    Field::CERTIFICATE,
];

/// Album requests at a time: quick over a slow connection, and light on a small server.
const PARALLEL: usize = 6;

/// Tracks added to a playlist, or removed, per request: their ids are part of the address.
const PER_CHANGE: usize = 50;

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
        note: "The server only gets the tracks of a playlist that are its own. Kokum doesn't change \
               playlists that belong to other users, and Navidrome refuses new tracks in smart playlists. \
               Artwork that you choose for a playlist stays in Kokum.",
        playlists: PlaylistSync::Both,
        remote: true,
        fields: FIELDS,
        build: Arc::new(|s| SubsonicProvider::build(s, Listing::Search)),
    }
}

pub fn subsonic() -> ProviderDescriptor {
    ProviderDescriptor {
        kind: "subsonic",
        name: "Subsonic",
        description: "Any Subsonic-compatible server",
        note: "The server only gets the tracks of a playlist that are its own. Kokum doesn't change \
               playlists that belong to other users. Artwork that you choose for a playlist stays in Kokum. \
               Not every server can do everything: some don't save changed playlists, favorites or plays.",
        playlists: PlaylistSync::Both,
        remote: true,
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
    /// Whether it can start in the middle of music that it makes smaller, once it has said so.
    parts: OnceLock<bool>,
    /// For music, if the server has a certificate that only Kokum accepts.
    relay: Option<Relay>,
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
        let base = base.strip_suffix("/rest").unwrap_or(&base).to_owned();
        let allowed = http::allowed(settings)?;
        Ok(Arc::new(Self {
            agent: http::agent(allowed),
            relay: allowed.map(|allowed| Relay::to(&base, allowed)).transpose()?,
            base,
            username: get("username"),
            token: format!("{:x}", md5::compute(get("password") + &salt)),
            salt,
            max_bitrate,
            listing,
            parts: OnceLock::new(),
        }))
    }

    /// A track's file, made smaller if its bit rate is higher than this.
    fn file(&self, remote_id: &str, max_bitrate: Option<u32>) -> StreamSource {
        let bitrate = max_bitrate.map(|b| b.to_string());
        let quality = match &bitrate {
            Some(b) => ("maxBitRate", b.as_str()),
            None => ("format", "raw"),
        };
        let location = self.url("stream", &[("id", remote_id), quality]);
        let source = StreamSource { location, ..Default::default() };
        match &self.relay {
            Some(relay) => relay.through(source),
            None => source,
        }
    }

    /// The same to play it, for which one may want to go elsewhere in it.
    fn music(&self, remote_id: &str, max_bitrate: Option<u32>) -> StreamSource {
        let source = self.file(remote_id, max_bitrate);
        let part =
            (max_bitrate.is_some() && self.has_parts()).then(|| source.location.clone() + "&timeOffset=");
        StreamSource { part, ..source }
    }

    /// Only from OpenSubsonic servers, and not from all of them.
    fn has_parts(&self) -> bool {
        if let Some(known) = self.parts.get() {
            return *known;
        }
        match self.extensions() {
            Ok(names) => *self.parts.get_or_init(|| names.iter().any(|name| name == "transcodeOffset")),
            // It is asked again for the next track.
            Err(Error::Offline(_)) => false,
            Err(e) => {
                log::info!("the server has no list of what it can do: {e}");
                *self.parts.get_or_init(|| false)
            }
        }
    }

    fn extensions(&self) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Reply {
            #[serde(default)]
            open_subsonic_extensions: Vec<Extension>,
        }
        #[derive(Deserialize)]
        struct Extension {
            name: String,
        }
        let request = self.agent.get(self.url("getOpenSubsonicExtensions", &[]));
        let request = request.config().timeout_global(http::QUESTION_TIMEOUT).build();
        let reply: Reply = parse(&http::bytes(request.call().map_err(http::error)?)?)?;
        Ok(reply.open_subsonic_extensions.into_iter().map(|e| e.name).collect())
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

    fn playlist_list(&self) -> Result<Vec<PlaylistRef>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default)]
            playlists: List,
        }
        #[derive(Deserialize, Default)]
        struct List {
            #[serde(default)]
            playlist: Vec<PlaylistRef>,
        }
        Ok(self.call::<Reply>("getPlaylists", &[])?.playlists.playlist)
    }

    /// Its tracks, and whether that is all of them: servers leave out what they can't play.
    fn playlist_tracks(&self, remote_id: &str) -> Result<(Vec<String>, bool)> {
        #[derive(Deserialize)]
        struct One {
            playlist: Entries,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Entries {
            #[serde(default)]
            entry: Vec<Ref>,
            song_count: Option<usize>,
        }
        let list = self.call::<One>("getPlaylist", &[("id", remote_id)])?.playlist;
        let complete = list.song_count.is_none_or(|count| count == list.entry.len());
        Ok((list.entry.into_iter().map(|e| e.id).collect(), complete))
    }

    /// `None` if the server doesn't know this newer way.
    fn lyrics_by_id(&self, remote_id: &str) -> Result<Option<Vec<Lyrics>>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Reply {
            lyrics_list: Option<List>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct List {
            #[serde(default)]
            structured_lyrics: Vec<Structured>,
        }
        /// One language, or the same lyrics with and without times.
        #[derive(Deserialize)]
        struct Structured {
            /// In milliseconds; what is positive lets the lines begin earlier.
            #[serde(default)]
            offset: f64,
            #[serde(default)]
            line: Vec<Line>,
        }
        #[derive(Deserialize)]
        struct Line {
            start: Option<f64>,
            #[serde(default)]
            value: String,
        }
        let list = match self.call::<Reply>("getLyricsBySongId", &[("id", remote_id)]) {
            Ok(Reply { lyrics_list: Some(list) }) => list,
            Ok(_) | Err(Error::Remote(_) | Error::NotFound(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let line = |l: Line| LyricsLine { ms: l.start.map(|ms| ms.max(0.0) as u64), text: l.value };
        let read = |s: Structured| {
            let lyrics = Lyrics::new(s.line.into_iter().map(line).collect())?;
            Some(lyrics.earlier(s.offset as i64))
        };
        Ok(Some(list.structured_lyrics.into_iter().filter_map(read).collect()))
    }

    fn lyrics_by_name(&self, artist: &str, title: &str) -> Result<Option<Lyrics>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default)]
            lyrics: Text,
        }
        #[derive(Deserialize, Default)]
        struct Text {
            #[serde(default)]
            value: String,
        }
        match self.call::<Reply>("getLyrics", &[("artist", artist), ("title", title)]) {
            Ok(reply) => Ok(Lyrics::parse(&reply.lyrics.value)),
            Err(Error::Remote(_) | Error::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn change_playlist(&self, method: &str, params: &[(&str, &str)]) -> Result<()> {
        self.call::<Value>(method, params).map(drop).map_err(|e| match e {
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
        response: Value,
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
    /// Of the file, in bytes. Another size is another file.
    size: Option<u64>,
    /// The rest is only from OpenSubsonic servers.
    genres: Value,
    moods: Value,
    isrc: Value,
    bpm: Value,
    replay_gain: Value,
}

/// The texts in a list, bare or as names, or a single one. These fields are extras, so an unusual
/// server must not make the sync fail.
fn texts(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(list) => list.iter().flat_map(texts).collect(),
        Value::Object(named) => named.get("name").map(texts).unwrap_or_default(),
        _ => Vec::new(),
    }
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
            version: s.size.map(|size| size.to_string()),
            traits: Traits {
                genres: texts(&s.genres),
                moods: texts(&s.moods),
                isrc: texts(&s.isrc).into_iter().next().unwrap_or_default(),
                tempo: s.bpm.as_f64().map(|t| t as f32),
                // Servers say 0 when they don't know.
                gain: s.replay_gain["trackGain"].as_f64().filter(|g| *g != 0.0).map(|g| g as f32),
                ..Traits::default()
            },
        }
    }
}

#[derive(Deserialize)]
struct Ref {
    #[serde(deserialize_with = "id")]
    id: String,
}

#[derive(Deserialize)]
struct PlaylistRef {
    #[serde(deserialize_with = "id")]
    id: String,
    #[serde(default)]
    name: String,
    owner: Option<String>,
    /// From OpenSubsonic: such as a smart playlist.
    readonly: Option<bool>,
}

impl LibraryProvider for SubsonicProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities { favorites: true, playback_reports: true }
    }

    fn check(&self) -> Result<()> {
        self.call::<Value>("ping", &[]).map(drop)
    }

    #[expect(clippy::too_many_lines, reason = "to be divided when it changes")]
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

    fn has_track(&self, remote_id: &str) -> Result<bool> {
        match self.call::<Value>("getSong", &[("id", remote_id)]) {
            Ok(_) => Ok(true),
            // Not every server has the right code for it.
            Err(Error::NotFound(_) | Error::Remote(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn lyrics(&self, track: &LibraryTrack) -> Result<Option<Lyrics>> {
        match self.lyrics_by_id(&track.remote_id)? {
            Some(found) => Ok(best(found)),
            None => self.lyrics_by_name(&track.artist, &track.title),
        }
    }

    fn stream(&self, remote_id: &str) -> Result<StreamSource> {
        Ok(self.music(remote_id, self.max_bitrate))
    }

    fn stream_limited(&self, remote_id: &str, kbps: u32) -> Result<StreamSource> {
        let most = self.max_bitrate.map_or(kbps, |own| own.min(kbps));
        Ok(self.music(remote_id, Some(most)))
    }

    fn download(&self, remote_id: &str, quality: Quality) -> Result<StreamSource> {
        Ok(self.file(
            remote_id,
            match quality {
                Quality::Original => None,
                Quality::Limited(kbps) => Some(kbps),
            },
        ))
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
        match parse::<Value>(&body) {
            Err(Error::NotFound(_)) | Ok(_) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn playlists(&self) -> Result<Vec<RemotePlaylist>> {
        self.playlist_list()?
            .into_iter()
            .map(|p| {
                let foreign = p.owner.is_some_and(|o| !o.eq_ignore_ascii_case(&self.username));
                let (track_ids, _) = self.playlist_tracks(&p.id)?;
                Ok(RemotePlaylist {
                    remote_id: p.id,
                    name: p.name,
                    track_ids,
                    read_only: foreign || p.readonly.unwrap_or(false),
                })
            })
            .collect()
    }

    fn create_playlist(&self, name: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Reply {
            playlist: Option<Ref>,
        }
        let before: Vec<_> = self.playlist_list()?.into_iter().map(|p| p.id).collect();
        if let Some(created) = self.call::<Reply>("createPlaylist", &[("name", name)])?.playlist {
            return Ok(created.id);
        }
        // Older servers don't say.
        let mut now = self.playlist_list()?.into_iter();
        now.find(|p| p.name == name && !before.contains(&p.id)).map(|p| p.id).ok_or_else(not_kept)
    }

    fn set_playlist_tracks(&self, remote_id: &str, from: &[String], to: &[String]) -> Result<()> {
        let (now, complete) = self.playlist_tracks(remote_id)?;
        if now != from {
            return Err(Error::Remote("it was just changed on the server; sync again".into()));
        }
        // Keeps what is in the right order already, and adds the rest at the end.
        let mut wanted = to.iter().peekable();
        let gone: Vec<_> = (0..from.len())
            .filter(|&i| wanted.next_if(|id| **id == from[i]).is_none())
            .map(|i| i.to_string())
            .collect();
        if !gone.is_empty() && !complete {
            // Tracks are removed by their place, which nobody knows here.
            return Err(Error::Remote("the server hides some of its tracks, so none can be removed".into()));
        }
        let change = |key: &str, values: &[&str]| {
            let values = values.iter().map(|v| (key, *v));
            let params: Vec<_> = std::iter::once(("playlistId", remote_id)).chain(values).collect();
            self.change_playlist("updatePlaylist", &params)
        };
        // Adding first leaves the places of the others as they are.
        for new in wanted.map(String::as_str).collect::<Vec<_>>().chunks(PER_CHANGE) {
            change("songIdToAdd", new)?;
        }
        for old in gone.iter().map(String::as_str).collect::<Vec<_>>().rchunks(PER_CHANGE) {
            change("songIndexToRemove", old)?;
        }
        if self.playlist_tracks(remote_id)?.0 == to { Ok(()) } else { Err(not_kept()) }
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

    fn set_favorites(&self, remote_ids: &[&str], favorite: bool) -> Result<()> {
        let method = if favorite { "star" } else { "unstar" };
        remote_ids.chunks(PER_CHANGE).try_for_each(|ids| {
            let ids: Vec<_> = ids.iter().map(|id| ("id", *id)).collect();
            self.call::<Value>(method, &ids).map(drop)
        })
    }

    fn report_playback(&self, remote_id: &str, report: PlaybackReport) -> Result<()> {
        let sent = match report {
            PlaybackReport::Started => {
                self.call::<Value>("scrobble", &[("id", remote_id), ("submission", "false")])
            }
            PlaybackReport::Played { at } => {
                let ms = (at * 1000).to_string();
                self.call("scrobble", &[("id", remote_id), ("submission", "true"), ("time", &ms)])
            }
        };
        sent.map(drop)
    }
}
