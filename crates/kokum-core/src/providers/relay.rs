//! Lets the player and downloads get music from a server whose certificate only Kokum accepts. The player
//! has its own way to check certificates, and no way to accept a single one. So it asks here, on this
//! device, and [`tls`](super::tls) makes the connection to the server.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use ureq::Agent;

use super::http;
use super::tls::Fingerprint;
use crate::provider::StreamSource;
use crate::{Result, locked};

/// Enough for a request from the player.
const MAX_HEAD: u64 = 64 * 1024;
/// For a request to arrive, once there is a connection. It doesn't come from far.
const PATIENCE: Duration = Duration::from_secs(10);
/// They belong to one connection, and not to what is asked for.
const OWN_HEADERS: [&str; 4] = ["host", "connection", "accept-encoding", "proxy-connection"];
/// What the player has to know about the answer.
const ANSWER_HEADERS: [&str; 3] = ["content-type", "content-range", "accept-ranges"];

struct Route {
    /// The server's address.
    base: String,
    agent: Agent,
}

/// By a secret that is in the address: every program on this device can connect.
static ROUTES: LazyLock<Mutex<HashMap<String, Arc<Route>>>> = LazyLock::new(Mutex::default);
/// The port, once somebody needs it.
static PORT: Mutex<Option<u16>> = Mutex::new(None);

/// The way to one server, until this is dropped.
pub struct Relay {
    secret: String,
    base: String,
    port: u16,
}

impl Relay {
    /// `base` is the server's address, which every address in a [`StreamSource`] begins with.
    pub fn to(base: &str, allowed: Fingerprint) -> Result<Self> {
        let port = port()?;
        let secret = format!("{:032x}", rand::random::<u128>());
        let route = Route { base: base.into(), agent: http::relay_agent(allowed) };
        locked(&ROUTES).insert(secret.clone(), Arc::new(route));
        Ok(Self { secret, base: base.into(), port })
    }

    pub fn through(&self, source: StreamSource) -> StreamSource {
        let through = |address: String| match address.strip_prefix(&self.base) {
            Some(path) => format!("http://127.0.0.1:{}/{}{path}", self.port, self.secret),
            None => address,
        };
        let part = source.part.map(through);
        StreamSource { location: through(source.location), part, ..source }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        locked(&ROUTES).remove(&self.secret);
    }
}

fn port() -> io::Result<u16> {
    let mut port = locked(&PORT);
    if let Some(port) = *port {
        return Ok(port);
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let new = listener.local_addr()?.port();
    std::thread::Builder::new().name("relay".into()).spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => drop(std::thread::Builder::new().name("relayed".into()).spawn(move || {
                    // The player often goes away in the middle.
                    if let Err(e) = answer(&stream) {
                        log::debug!("relayed: {e}");
                    }
                })),
                // Such as too many open files, which passes.
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    })?;
    *port = Some(new);
    Ok(new)
}

/// Answers one request. Without an answer from the server it just ends, as the server's connection did.
fn answer(mut stream: &TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    let Some((path, headers)) = read_request(stream)? else {
        return refuse(stream, "400 Bad Request");
    };
    let (secret, rest) = path.split_at(path.find(['/', '?']).unwrap_or(path.len()));
    let route = locked(&ROUTES).get(secret).cloned();
    let Some(route) = route else { return refuse(stream, "404 Not Found") };

    let mut request = route.agent.get(format!("{}{rest}", route.base));
    for (name, value) in &headers {
        request = request.header(name, value);
    }
    // Made smaller, it would have another length than the server says.
    let response = request.header("Accept-Encoding", "identity").call().map_err(|e| {
        // The error can hold the address, and with it the sign-in.
        io::Error::other(http::error(e).to_string())
    })?;
    let mut head = format!("HTTP/1.1 {}\r\nConnection: close\r\n", response.status());
    for name in ANSWER_HEADERS {
        if let Some(value) = response.headers().get(name).and_then(|v| v.to_str().ok()) {
            head += &format!("{name}: {value}\r\n");
        }
    }
    let mut body = response.into_body();
    if let Some(length) = body.content_length() {
        write!(stream, "{head}Content-Length: {length}\r\n\r\n")?;
        io::copy(&mut body.as_reader(), &mut stream)?;
        return Ok(());
    }
    // In pieces, so that an end that comes too early can be told from the real one.
    write!(stream, "{head}Transfer-Encoding: chunked\r\n\r\n")?;
    let mut body = body.as_reader();
    let mut piece = vec![0; 64 * 1024];
    loop {
        let read = body.read(&mut piece)?;
        write!(stream, "{read:x}\r\n")?;
        stream.write_all(&piece[..read])?;
        stream.write_all(b"\r\n")?;
        if read == 0 {
            return Ok(());
        }
    }
}

fn refuse(mut stream: &TcpStream, status: &str) -> io::Result<()> {
    write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
}

type Headers = Vec<(String, String)>;

/// The path without its first slash, and the headers to pass on.
fn read_request(stream: &TcpStream) -> io::Result<Option<(String, Headers)>> {
    let mut lines = BufReader::new(stream.take(MAX_HEAD)).lines();
    let first = lines.next().transpose()?.unwrap_or_default();
    let path = first.strip_prefix("GET /").and_then(|rest| rest.split(' ').next());
    let Some(path) = path else { return Ok(None) };
    let mut headers = Vec::new();
    loop {
        // Without the empty line at the end, it isn't complete.
        let Some(line) = lines.next().transpose()? else { return Ok(None) };
        if line.is_empty() {
            return Ok(Some((path.to_owned(), headers)));
        }
        let Some((name, value)) = line.split_once(':') else { return Ok(None) };
        if !OWN_HEADERS.iter().any(|own| name.eq_ignore_ascii_case(own)) {
            headers.push((name.to_owned(), value.trim().to_owned()));
        }
    }
}
