//! Jellyfin's REST API.

use std::sync::{Arc, Mutex};

use serde::Deserialize;
use serde_json::json;
use ureq::Agent;

use super::http::{self, PAGE};
use super::relay::Relay;
use crate::offline::Quality;
use crate::provider::*;
use crate::{
    Error, LibraryTrack, Lyrics, LyricsLine, PlaylistSync, RemotePlaylist, Result, Track, Traits, locked,
};

pub fn descriptor() -> ProviderDescriptor {
    ProviderDescriptor {
        kind: "jellyfin",
        name: "Jellyfin",
        description: "The music on a Jellyfin server",
        note: "Kokum takes over playlists from Jellyfin, but can't create, change or delete them there. What \
               you change about them in Kokum stays in Kokum. Favorites and plays are sent to the server.",
        playlists: PlaylistSync::FromServer,
        remote: true,
        fields: &[
            Field {
                key: "url",
                label: "Server address",
                placeholder: "https://jellyfin.example.com",
                kind: FieldKind::Url,
                required: true,
            },
            Field {
                key: "username",
                label: "User name",
                placeholder: "",
                kind: FieldKind::Text,
                required: true,
            },
            // Jellyfin allows users without a password.
            Field {
                key: "password",
                label: "Password",
                placeholder: "",
                kind: FieldKind::Secret,
                required: false,
            },
            Field::CERTIFICATE,
        ],
        build: Arc::new(|s| {
            let base = http::base_url(s.get("url"))?;
            let username = s.get("username").cloned().unwrap_or_default();
            let allowed = http::allowed(s)?;
            Ok(Arc::new(JellyfinProvider {
                agent: http::agent(allowed),
                relay: allowed.map(|allowed| Relay::to(&base, allowed)).transpose()?,
                device: format!("{:x}", md5::compute(format!("kokum {base} {username}"))),
                password: s.get("password").cloned().unwrap_or_default(),
                base,
                username,
                session: Mutex::new(None),
            }))
        }),
    }
}

#[derive(Clone)]
struct Session {
    token: String,
    user: String,
}

/// What Jellyfin's list of devices says.
const DEVICE: &str = if cfg!(target_os = "android") { "Android" } else { "Desktop" };

struct JellyfinProvider {
    agent: Agent,
    base: String,
    username: String,
    password: String,
    device: String,
    session: Mutex<Option<Session>>,
    /// For music, if the server has a certificate that only Kokum accepts.
    relay: Option<Relay>,
}

type Response = ureq::http::Response<ureq::Body>;

impl JellyfinProvider {
    /// Signs in on first use.
    fn session(&self) -> Result<Session> {
        let mut slot = locked(&self.session);
        if let Some(session) = &*slot {
            return Ok(session.clone());
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Reply {
            access_token: String,
            user: User,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct User {
            id: String,
        }
        let identity = format!(
            "MediaBrowser Client=\"{}\", Device=\"{DEVICE}\", DeviceId=\"{}\", Version=\"{}\"",
            http::CLIENT,
            self.device,
            http::VERSION
        );
        let response = self
            .agent
            .post(format!("{}/Users/AuthenticateByName", self.base))
            .header("Authorization", identity)
            .content_type("application/json")
            .send(json!({ "Username": self.username, "Pw": self.password }).to_string())
            .map_err(http::error)?;
        let reply: Reply = serde_json::from_slice(&http::bytes(response)?)
            .map_err(|_| Error::Remote("this isn't a Jellyfin server".into()))?;
        let session = Session { token: reply.access_token, user: reply.user.id };
        *slot = Some(session.clone());
        Ok(session)
    }

    /// Runs a request, signing in again once if the token has expired.
    fn with_session(
        &self,
        request: impl Fn(&Session, &str) -> Result<Response, ureq::Error>,
    ) -> Result<Response> {
        for retry in [true, false] {
            let session = self.session()?;
            match request(&session, &authorization(&session)) {
                Err(ureq::Error::StatusCode(401)) if retry => *locked(&self.session) = None,
                other => return other.map_err(http::error),
            }
        }
        unreachable!("the second attempt always returns")
    }

    fn items(&self, path: &str, params: &[(&str, &str)]) -> Result<Vec<Item>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Page {
            items: Vec<Item>,
        }
        let response = self.with_session(|session, auth| {
            self.agent
                .get(format!("{}{path}", self.base))
                .query("userId", &session.user)
                .query_pairs(params.iter().copied())
                .header("Authorization", auth)
                .call()
        })?;
        let page: Page = serde_json::from_slice(&http::bytes(response)?)?;
        Ok(page.items)
    }

    fn original(&self, remote_id: &str) -> Result<StreamSource> {
        let session = self.session()?;
        Ok(StreamSource {
            location: format!("{}/Audio/{}/stream?static=true", self.base, http::encode(remote_id)),
            headers: vec![("Authorization".into(), authorization(&session))],
            ..Default::default()
        })
    }

    fn through(&self, source: StreamSource) -> StreamSource {
        match &self.relay {
            Some(relay) => relay.through(source),
            None => source,
        }
    }

    fn set_favorite(&self, remote_id: &str, favorite: bool) -> Result<()> {
        let url = format!("{}/UserFavoriteItems/{}", self.base, http::encode(remote_id));
        self.with_session(|session, auth| {
            if favorite {
                let request = self.agent.post(&url).query("userId", &session.user);
                request.header("Authorization", auth).send_empty()
            } else {
                let request = self.agent.delete(&url).query("userId", &session.user);
                request.header("Authorization", auth).call()
            }
        })
        .map(drop)
    }
}

/// Without commas, because mpv splits header lists on them.
fn authorization(session: &Session) -> String {
    format!("MediaBrowser Token=\"{}\"", session.token)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Item {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    artists: Vec<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    album_id: Option<String>,
    #[serde(default)]
    album_artist: Option<String>,
    #[serde(default)]
    album_artists: Vec<Named>,
    #[serde(default)]
    album_primary_image_tag: Option<String>,
    #[serde(default)]
    image_tags: std::collections::HashMap<String, String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    production_year: Option<i32>,
    #[serde(default)]
    index_number: Option<u32>,
    #[serde(default)]
    parent_index_number: Option<u32>,
    #[serde(default)]
    run_time_ticks: Option<u64>,
    #[serde(default)]
    date_created: Option<String>,
    #[serde(default)]
    user_data: Option<UserData>,
    #[serde(default)]
    normalization_gain: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Named {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct UserData {
    #[serde(default)]
    is_favorite: bool,
    #[serde(default)]
    play_count: Option<u32>,
    #[serde(default)]
    last_played_date: Option<String>,
}

impl From<Item> for Track {
    fn from(i: Item) -> Self {
        let artwork_id = if i.image_tags.contains_key("Primary") {
            Some(i.id.clone())
        } else {
            i.album_id.filter(|_| i.album_primary_image_tag.is_some())
        };
        let user = i.user_data.unwrap_or_default();
        Track {
            remote_id: i.id,
            title: i.name.unwrap_or_default(),
            artist: i.artists.join(", "),
            artists: i.artists,
            album: i.album.unwrap_or_default(),
            album_artist: i.album_artist.unwrap_or_default(),
            album_artists: i.album_artists.into_iter().map(|a| a.name).collect(),
            genre: i.genres.first().cloned().unwrap_or_default(),
            year: i.production_year,
            track_no: i.index_number,
            disc_no: i.parent_index_number,
            duration_ms: i.run_time_ticks.unwrap_or(0) / 10_000,
            added_at: i.date_created.as_deref().and_then(http::unix_time).unwrap_or(0),
            artwork_id,
            favorite: Some(user.is_favorite),
            play_count: user.play_count,
            played_at: user.last_played_date.as_deref().and_then(http::unix_time),
            // To a ten-millionth of a second, so another file has another length.
            version: i.run_time_ticks.map(|ticks| ticks.to_string()),
            // Jellyfin has no tempo, language or ISRC.
            traits: Traits { genres: i.genres, gain: i.normalization_gain, ..Traits::default() },
        }
    }
}

impl LibraryProvider for JellyfinProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities { favorites: true, playback_reports: true }
    }

    fn check(&self) -> Result<()> {
        // Signing in tells as much. Later on, only the server itself can say that it is still there.
        let signed_in = locked(&self.session).is_some();
        self.session()?;
        if signed_in {
            let url = format!("{}/System/Info/Public", self.base);
            self.with_session(|_, auth| self.agent.get(&url).header("Authorization", auth).call())?;
        }
        Ok(())
    }

    fn scan(&self, _known: &KnownTracks, sink: &mut ScanSink) -> Result<Scan> {
        let limit = PAGE.to_string();
        for page in 0.. {
            let start = (page * PAGE).to_string();
            let items = self.items(
                "/Items",
                &[
                    ("includeItemTypes", "Audio"),
                    ("recursive", "true"),
                    ("fields", "Genres,DateCreated"),
                    ("sortBy", "DateCreated,SortName"),
                    ("startIndex", &start),
                    ("limit", &limit),
                ],
            )?;
            let count = items.len();
            for item in items {
                sink(ScanItem::Track(Box::new(item.into())))?;
            }
            if count < PAGE {
                break;
            }
        }
        Ok(Scan::Complete)
    }

    fn has_track(&self, remote_id: &str) -> Result<bool> {
        Ok(self.items("/Items", &[("ids", remote_id)])?.iter().any(|i| i.id == remote_id))
    }

    fn stream(&self, remote_id: &str) -> Result<StreamSource> {
        Ok(self.through(self.original(remote_id)?))
    }

    fn download(&self, remote_id: &str, quality: Quality) -> Result<StreamSource> {
        let source = self.original(remote_id)?;
        let Quality::Limited(kbps) = quality else { return Ok(self.through(source)) };
        // Gives the file as it is, unless it has a higher bit rate. Files have a bit more than their music
        // needs, so one of 320 kbit/s is above that. Jellyfin makes at most 128 kbit/s for each channel.
        let bits = u64::from(kbps) * 1000;
        let location = format!(
            "{}/Audio/{}/universal?userId={}&deviceId={}&maxStreamingBitrate={}\
             &audioBitRate={bits}&container=mp3,aac,m4a,flac,opus,ogg,wav&transcodingContainer=mp3&transcodingProtocol=http\
             &audioCodec=mp3",
            self.base,
            http::encode(remote_id),
            http::encode(&self.session()?.user),
            http::encode(&self.device),
            bits + bits / 20
        );
        Ok(self.through(StreamSource { location, ..source }))
    }

    fn artwork(&self, artwork_id: &str, size: u32) -> Result<Option<Vec<u8>>> {
        let url = format!("{}/Items/{}/Images/Primary", self.base, http::encode(artwork_id));
        let response = self.with_session(|_, auth| {
            self.agent
                .get(&url)
                .query("fillWidth", size.to_string())
                .query("fillHeight", size.to_string())
                .header("Authorization", auth)
                .config()
                .timeout_global(http::ARTWORK_TIMEOUT)
                .build()
                .call()
        });
        match response {
            Ok(response) => http::bytes(response).map(Some),
            Err(Error::Remote(e)) if e == "HTTP 404" => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn lyrics(&self, track: &LibraryTrack) -> Result<Option<Lyrics>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Reply {
            #[serde(default)]
            lyrics: Vec<Line>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Line {
            #[serde(default)]
            text: String,
            /// In units of 100 ns.
            start: Option<u64>,
        }
        let url = format!("{}/Audio/{}/Lyrics", self.base, http::encode(&track.remote_id));
        let response =
            match self.with_session(|_, auth| self.agent.get(&url).header("Authorization", auth).call()) {
                Err(Error::Remote(e)) if e == "HTTP 404" => return Ok(None),
                other => other?,
            };
        let reply: Reply = serde_json::from_slice(&http::bytes(response)?)?;
        let line = |l: Line| LyricsLine { ms: l.start.map(|ticks| ticks / 10_000), text: l.text };
        Ok(Lyrics::new(reply.lyrics.into_iter().map(line).collect()))
    }

    fn playlists(&self) -> Result<Vec<RemotePlaylist>> {
        self.items("/Items", &[("includeItemTypes", "Playlist"), ("recursive", "true")])?
            .into_iter()
            .map(|p| {
                let path = format!("/Playlists/{}/Items", http::encode(&p.id));
                let track_ids = self.items(&path, &[])?.into_iter().map(|i| i.id).collect();
                Ok(RemotePlaylist {
                    remote_id: p.id,
                    name: p.name.unwrap_or_default(),
                    track_ids,
                    read_only: true,
                })
            })
            .collect()
    }

    fn favorites(&self) -> Result<Vec<String>> {
        let filter = [("includeItemTypes", "Audio"), ("recursive", "true"), ("filters", "IsFavorite")];
        Ok(self.items("/Items", &filter)?.into_iter().map(|i| i.id).collect())
    }

    fn set_favorites(&self, remote_ids: &[&str], favorite: bool) -> Result<()> {
        remote_ids.iter().try_for_each(|id| self.set_favorite(id, favorite))
    }

    fn report_playback(&self, remote_id: &str, report: PlaybackReport) -> Result<()> {
        // Jellyfin counts a play for whatever starts, however short. Even if it is only told of progress, it
        // counts one once it hears nothing for five minutes, and may undo others by that. So it doesn't
        // hear of what is playing now.
        let PlaybackReport::Played { at } = report else { return Ok(()) };
        let sent = self.with_session(|session, auth| {
            self.agent
                .post(format!("{}/UserPlayedItems/{}", self.base, http::encode(remote_id)))
                .query("userId", &session.user)
                // Without it, Jellyfin only notes that the track was played at all.
                .query("datePlayed", http::digits(at))
                .header("Authorization", auth)
                .send_empty()
        });
        match sent {
            Err(Error::Remote(e)) if e == "HTTP 404" => Err(Error::NotFound("track")),
            other => other.map(drop),
        }
    }
}
