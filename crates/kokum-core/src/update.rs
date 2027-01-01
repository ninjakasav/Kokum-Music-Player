//! Which version of Kokum is the latest, as GitHub knows it.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::Deserialize;

use crate::providers::http;
use crate::{Error, Result};

const LATEST: &str = "https://api.github.com/repos/ninjakasav/Kokum-Music-Player/releases/latest";
const RELEASES: &str = "https://github.com/ninjakasav/Kokum-Music-Player/releases";
const TIMEOUT: Option<Duration> = Some(Duration::from_secs(15));
const MAX_ANSWER: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl FromStr for Version {
    type Err = Error;

    /// Such as "0.3.7" or "v0.3.7"; Kokum has no others.
    fn from_str(text: &str) -> Result<Self> {
        let numbers: Option<Vec<u32>> =
            text.strip_prefix('v').unwrap_or(text).split('.').map(|n| n.parse().ok()).collect();
        numbers
            .and_then(|n| n.try_into().ok())
            .map(Self)
            .ok_or_else(|| Error::Remote("the version has an unknown form".into()))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    /// The names of its files.
    pub files: Vec<String>,
}

impl Release {
    /// The page that says what is new.
    pub fn page(&self) -> String {
        format!("{RELEASES}/tag/v{}", self.version)
    }

    /// Where a file of it is, if it has that file.
    pub fn download(&self, file: &str) -> Option<String> {
        let found = self.files.iter().any(|f| f == file);
        found.then(|| format!("{RELEASES}/download/v{}/{file}", self.version))
    }

    pub fn is_newer(&self) -> bool {
        http::VERSION.parse().is_ok_and(|own: Version| self.version > own)
    }
}

/// Asks GitHub. It learns nothing but the running version.
pub fn latest() -> Result<Release> {
    let request = http::agent(None).get(LATEST).header("Accept", "application/vnd.github+json");
    let mut response = request.config().timeout_global(TIMEOUT).build().call().map_err(|e| match e {
        // Everyone behind the same address shares a limit.
        ureq::Error::StatusCode(403 | 429) => {
            Error::Remote("GitHub had too many requests; try again in an hour".into())
        }
        e => http::error(e),
    })?;
    let answer = response.body_mut().with_config().limit(MAX_ANSWER).read_to_vec().map_err(http::error)?;
    parse(&answer)
}

fn parse(answer: &[u8]) -> Result<Release> {
    #[derive(Deserialize)]
    struct Answer {
        tag_name: String,
        #[serde(default)]
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
    }
    let answer: Answer = serde_json::from_slice(answer)?;
    let files = answer.assets.into_iter().map(|a| a.name).collect();
    Ok(Release { version: answer.tag_name.parse()?, files })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        let v = |text: &str| text.parse::<Version>().unwrap();
        assert!(v("0.10.0") > v("0.9.9") && v("v1.0.0") > v("0.99.99") && v("v0.3.7") == v("0.3.7"));
        assert_eq!(v("v0.3.7").to_string(), "0.3.7");
        for bad in ["", "v", "1.2", "1.2.3.4", "1.2.3-beta", "1.2.x", "../../x"] {
            assert!(bad.parse::<Version>().is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_what_github_answers() {
        let answer = br#"{"tag_name":"v99.0.1","draft":false,"assets":[{"name":"a.deb","size":1}]}"#;
        let release = parse(answer).unwrap();
        assert!(release.is_newer());
        assert_eq!(release.page(), format!("{RELEASES}/tag/v99.0.1"));
        assert_eq!(release.download("a.deb"), Some(format!("{RELEASES}/download/v99.0.1/a.deb")));
        assert_eq!(release.download("a.rpm"), None);
        assert!(!parse(br#"{"tag_name":"v0.0.1"}"#).unwrap().is_newer());
        assert!(parse(b"<html>").is_err() && parse(br#"{"tag_name":"nightly"}"#).is_err());
        let own = Release { version: http::VERSION.parse().unwrap(), files: Vec::new() };
        assert!(!own.is_newer());
    }
}
