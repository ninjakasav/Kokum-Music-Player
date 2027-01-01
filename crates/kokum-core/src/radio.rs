//! Internet radio: stations are addresses of live streams, often behind a small playlist file.

use std::time::Duration;

use crate::providers::http;
use crate::{Error, LibraryTrack, Result, Station};

/// The source id of stations when they play as tracks, and of pictures; real sources start at 1.
pub(crate) const RADIO: i64 = 0;
/// Playlist files that lead to other playlist files.
const HOPS: usize = 3;
const TIMEOUT: Option<Duration> = Some(Duration::from_secs(8));
/// Playlist files are tiny; anything longer is something else.
const MAX_PLAYLIST: u64 = 256 * 1024;

impl LibraryTrack {
    /// A live stream: it has no end, can't be seeked, and isn't in the index.
    pub fn is_radio(&self) -> bool {
        self.source_id == RADIO
    }
}

impl Station {
    /// What the player and its queue work with. The id is negative, unlike those in the index.
    pub fn track(&self) -> LibraryTrack {
        LibraryTrack {
            id: -self.id,
            source_id: RADIO,
            remote_id: self.url.clone(),
            title: self.name.clone(),
            artist: "Internet radio".into(),
            artwork_id: self.picture.map(|id| id.to_string()),
            ..LibraryTrack::default()
        }
    }
}

/// Something with this picture as its artwork, for playlists.
pub fn picture(id: i64) -> LibraryTrack {
    LibraryTrack { source_id: RADIO, artwork_id: Some(id.to_string()), ..LibraryTrack::default() }
}

/// What answered at a station's address.
#[derive(Debug, PartialEq)]
pub(crate) struct Found {
    /// The address to keep.
    pub url: String,
    /// The station's own name for itself.
    pub name: Option<String>,
}

/// Checks that there is a stream at an address that somebody typed.
pub(crate) fn find(input: &str) -> Result<Found> {
    let url = input.trim();
    let host = host(url).filter(|h| !h.is_empty() && !url.contains(char::is_whitespace));
    match host {
        None => {
            return Err(Error::Settings(
                "The address must look like https://radio.example.com/stream".into(),
            ));
        }
        // It would end up in the database, readable.
        Some(host) if host.contains('@') => {
            return Err(Error::Settings("The address can't contain a user name or password".into()));
        }
        Some(_) => {}
    }
    let (stream, name) = follow(url)?;
    // The file may lead somewhere else next month, so it is kept when `stream` will follow it.
    Ok(Found { url: if is_playlist(url) { url.into() } else { stream }, name })
}

/// The address that the player can open.
pub(crate) fn stream(url: &str) -> Result<String> {
    if is_playlist(url) { Ok(follow(url)?.0) } else { Ok(url.into()) }
}

/// The host, with its port, of a web address.
pub fn host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    rest.split(['/', '?', '#']).next()
}

fn is_playlist(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    path.ends_with(".pls") || path.ends_with(".m3u")
}

/// Goes through playlist files to the stream, and returns its address and name.
fn follow(url: &str) -> Result<(String, Option<String>)> {
    let agent = http::agent(None);
    let mut url = url.to_owned();
    for _ in 0..HOPS {
        let mut response = match agent.get(&url).config().timeout_global(TIMEOUT).build().call() {
            Ok(response) => response,
            // Old Shoutcast servers don't answer in proper HTTP, but the player understands them.
            Err(ureq::Error::Protocol(_)) => return Ok((url, None)),
            Err(e) => return Err(http::error(e)),
        };
        let header = |name: &str| {
            let value = response.headers().get(name)?;
            Some(String::from_utf8_lossy(value.as_bytes()).trim().to_owned()).filter(|v| !v.is_empty())
        };
        let kind = header("content-type").unwrap_or_default().to_ascii_lowercase();
        let name = header("icy-name");
        if kind.starts_with("text/html") || kind.starts_with("image/") {
            return Err(Error::Settings("There is a web page at this address, not a stream".into()));
        }
        if !is_playlist(&url) && !kind.contains("mpegurl") && !kind.contains("scpls") {
            return Ok((url, name));
        }
        let body = response.body_mut().with_config().limit(MAX_PLAYLIST).lossy_utf8(true).read_to_string();
        let body = body.map_err(http::error)?;
        if body.contains("#EXT-X-") {
            // HLS: this file is the stream.
            return Ok((url, name));
        }
        url = first_entry(&body)
            .ok_or_else(|| Error::Settings("The playlist at this address has no stream in it".into()))?
            .to_owned();
    }
    Err(Error::Settings("This address only leads to more playlists".into()))
}

/// The first web address in an M3U or PLS file.
fn first_entry(body: &str) -> Option<&str> {
    body.lines().find_map(|line| {
        let line = line.trim_start_matches('\u{feff}').trim();
        let entry = match line.split_once('=') {
            Some((key, value)) if key.trim().to_ascii_lowercase().starts_with("file") => value.trim(),
            _ => line,
        };
        host(entry).map(|_| entry)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_files() {
        let pls = "[playlist]\r\nNumberOfEntries=2\r\nFile1=http://a.test/live?x=1\r\nTitle1=A\r\nFile2=http://b.test/";
        assert_eq!(first_entry(pls), Some("http://a.test/live?x=1"));
        assert_eq!(first_entry("#EXTM3U\n#EXTINF:-1,A\nhttps://a.test/s\n"), Some("https://a.test/s"));
        // Nothing on this computer is opened because a server says so.
        assert_eq!(first_entry("#EXTM3U\nfile:///etc/passwd\n/etc/passwd\n"), None);
        assert!(is_playlist("http://a.test/Listen.PLS?sid=1") && is_playlist("http://a.test/x.m3u"));
        assert!(!is_playlist("http://a.test/live.m3u8") && !is_playlist("http://a.test/?f=x.pls"));
    }

    #[test]
    fn addresses() {
        assert_eq!(host("https://a.test:8000/x"), Some("a.test:8000"));
        for bad in ["", "a.test/live", "file:///etc/passwd", "http://", "http://a b", "http://me:pw@a.test/"]
        {
            assert!(matches!(find(bad), Err(Error::Settings(_))), "{bad}");
        }
    }
}
