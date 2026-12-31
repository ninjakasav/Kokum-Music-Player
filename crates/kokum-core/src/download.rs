//! Writes a track's file to the disk, from a server or a folder.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::sync::LazyLock;

use ureq::Agent;

use crate::provider::StreamSource;
use crate::providers::http;
use crate::{Error, Result};

/// Read at once.
const PIECE: usize = 64 * 1024;

/// Why there is no file.
#[derive(Debug)]
pub enum Stopped {
    /// It is larger than it may be.
    NoRoom,
    DiskFull,
    /// It should not go on.
    Halted,
    Failed(Error),
}

impl From<Error> for Stopped {
    fn from(e: Error) -> Self {
        Self::Failed(e)
    }
}

/// Of a file here. Those of a connection go through `http::error`.
impl From<io::Error> for Stopped {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Failed(e.into()),
        }
    }
}

static AGENT: LazyLock<Agent> = LazyLock::new(http::download_agent);

/// Writes what is at `source` into `out`, and returns how many bytes that are, at most `room`. `go_on` is
/// asked again and again; the download waits for it.
pub fn download(
    source: &StreamSource,
    out: &mut File,
    room: Option<u64>,
    go_on: impl Fn() -> bool,
) -> Result<u64, Stopped> {
    let is_url = ["http://", "https://"].iter().any(|scheme| source.location.starts_with(scheme));
    let size =
        if is_url { from_server(source, out, room, go_on)? } else { from_folder(source, out, room, go_on)? };
    // Before the file gets its name: after a power cut, it is whole or not there.
    out.sync_all()?;
    Ok(size)
}

fn from_folder(
    source: &StreamSource,
    out: &mut File,
    room: Option<u64>,
    go_on: impl Fn() -> bool,
) -> Result<u64, Stopped> {
    let gone = |e: io::Error| Error::Offline(format!("{} can't be read: {e}", source.location));
    let mut file = File::open(&source.location).map_err(gone)?;
    let expected = file.metadata().map_err(gone)?.len();
    copy(&mut file, out, Some(expected), room, go_on, gone)
}

fn from_server(
    source: &StreamSource,
    out: &mut File,
    room: Option<u64>,
    go_on: impl Fn() -> bool,
) -> Result<u64, Stopped> {
    let request = source.headers.iter().fold(AGENT.get(&source.location), |r, (k, v)| r.header(k, v));
    let mut response = request.call().map_err(http::error)?;
    // Some servers answer with status 200 and say in the text that it went wrong.
    let kind = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default();
    if ["text/", "application/json", "application/xml"].iter().any(|text| kind.starts_with(text)) {
        return Err(Error::Remote("the server sent no music".into()).into());
    }
    let expected = response.body().content_length();
    let body = &mut response.body_mut().as_reader();
    copy(body, out, expected, room, go_on, |e| http::error(e.into()))
}

fn copy(
    from: &mut impl Read,
    out: &mut File,
    expected: Option<u64>,
    room: Option<u64>,
    go_on: impl Fn() -> bool,
    broken: impl Fn(io::Error) -> Error,
) -> Result<u64, Stopped> {
    let fits = |size: u64| room.is_none_or(|room| size <= room);
    if !expected.is_none_or(fits) {
        return Err(Stopped::NoRoom);
    }
    let mut size = 0;
    let mut piece = vec![0; PIECE];
    loop {
        let read = match from.read(&mut piece) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(broken(e).into()),
        };
        size += read as u64;
        if !fits(size) {
            return Err(Stopped::NoRoom);
        }
        out.write_all(&piece[..read])?;
        if !go_on() {
            return Err(Stopped::Halted);
        }
    }
    if size == 0 || expected.is_some_and(|expected| expected != size) {
        return Err(Error::Remote("the file wasn't complete".into()).into());
    }
    Ok(size)
}
