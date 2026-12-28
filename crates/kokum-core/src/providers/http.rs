//! What the server providers share.

use std::time::Duration;

use ureq::Agent;
use ureq::config::RedirectAuthHeaders;
use ureq::unversioned::transport::DefaultConnector;

use super::names::Remembering;
use crate::{Error, Result};

pub const CLIENT: &str = "Kokum";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Tracks per request.
pub const PAGE: usize = 500;
/// A cover that takes longer is asked for again later, so that it doesn't hold up the others.
pub const ARTWORK_TIMEOUT: Option<Duration> = Some(Duration::from_secs(15));
/// A server that sends nothing for so long is gone. It may need a while to make a file smaller.
const SILENCE: Option<Duration> = Some(Duration::from_secs(60));
const MAX_BODY: u64 = 64 * 1024 * 1024;

pub fn agent() -> Agent {
    let config = Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(60)))
        // Covers load several at a time; new secure connections are slow.
        .max_idle_connections_per_host(8)
        .user_agent(format!("{CLIENT}/{VERSION}"))
        .build();
    Agent::with_parts(config, DefaultConnector::default(), Remembering)
}

/// For whole tracks. Some are large and some connections slow, so there is no limit for all of it.
pub fn download_agent() -> Agent {
    let config = Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(SILENCE)
        .timeout_per_write(SILENCE)
        // As with the player, a server can send its own address with "https".
        .redirect_auth_headers(RedirectAuthHeaders::SameHost)
        .user_agent(format!("{CLIENT}/{VERSION}"))
        .build();
    Agent::with_parts(config, DefaultConnector::default(), Remembering)
}

/// Checks a server address and drops its trailing slash.
pub fn base_url(input: Option<&String>) -> Result<String> {
    let url = input.map_or("", String::as_str).trim().trim_end_matches('/');
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    match host {
        Some(h) if !h.is_empty() && !h.contains(['?', '#', '@', ' ']) => Ok(url.to_owned()),
        _ => Err(Error::Settings("The server address must look like https://music.example.com".into())),
    }
}

/// Request errors can hold the URL, and with it credentials, so only known parts are kept.
pub fn error(e: ureq::Error) -> Error {
    match e {
        ureq::Error::StatusCode(401 | 403) => {
            Error::Auth("the server refused the user name or password".into())
        }
        ureq::Error::StatusCode(code) => Error::Remote(format!("HTTP {code}")),
        ureq::Error::Timeout(_) => Error::Offline("the server didn't answer in time".into()),
        ureq::Error::HostNotFound => Error::Offline("the server's address wasn't found".into()),
        ureq::Error::ConnectionFailed => Error::Offline("couldn't connect to the server".into()),
        ureq::Error::Io(e) => Error::Offline(e.to_string()),
        ureq::Error::Json(e) => Error::Json(e),
        ureq::Error::Rustls(e) => Error::Offline(format!("secure connection failed: {e}")),
        _ => Error::Offline("the request failed".into()),
    }
}

pub fn bytes(mut response: ureq::http::Response<ureq::Body>) -> Result<Vec<u8>> {
    response.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(error)
}

/// Percent-encodes a query value or path segment.
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Unix seconds from an ISO 8601 UTC time such as `2026-12-05T11:48:00.123Z`.
pub fn unix_time(text: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (y, m, d) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let time = [number(11..13), number(14..16), number(17..19)].map(|v| v.unwrap_or(0));
    // Days from civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + time[0] * 3600 + time[1] * 60 + time[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_urls() {
        assert_eq!(unix_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_time("2024-02-29T12:30:15.000Z"), Some(1_709_209_815));
        assert_eq!(unix_time("nope"), None);
        assert_eq!(encode("a b&c/é"), "a%20b%26c%2F%C3%A9");
        assert_eq!(base_url(Some(&"https://x.test/music/".into())).unwrap(), "https://x.test/music");
        assert!(base_url(Some(&"x.test".into())).is_err());
        assert!(base_url(Some(&"http://user:pw@x.test".into())).is_err());
    }
}
