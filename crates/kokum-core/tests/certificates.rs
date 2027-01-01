//! Servers with a certificate that nobody has signed but themselves. The keys in `data/certificates` are
//! only for this.

// The helpers count as tests, too.
#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use kokum_core::db::Db;
use kokum_core::secrets::MemorySecrets;
use kokum_core::*;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// As `openssl x509 -noout -fingerprint -sha256` shows them.
const FIRST: &str =
    "CE:08:50:78:F1:4B:22:62:9E:4A:C7:20:17:AE:F9:D8:82:6E:53:70:80:85:F5:AD:4D:B6:07:BE:87:3A:12:57";
const SECOND: &str =
    "8E:E1:B4:F9:97:A9:A4:09:29:C4:E6:69:9F:DB:90:2C:15:BF:BA:94:3C:6B:E0:67:84:CB:33:57:0C:81:E3:BE";
const MUSIC: &str = "0123456789";

fn config(name: &str) -> Arc<ServerConfig> {
    let file = |end: &str| format!("{}/tests/data/certificates/{name}{end}.pem", env!("CARGO_MANIFEST_DIR"));
    let certificate = CertificateDer::from_pem_file(file("")).unwrap();
    let key = PrivateKeyDer::from_pem_file(file("-key")).unwrap();
    Arc::new(
        ServerConfig::builder_with_provider(rustls::crypto::aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .unwrap(),
    )
}

/// A server with one track. Its certificate can change.
struct Server {
    url: String,
    config: Arc<Mutex<Arc<ServerConfig>>>,
    /// The heads of the requests for music.
    asked: Arc<Mutex<Vec<String>>>,
}

fn serve() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    let config = Arc::new(Mutex::new(config("first")));
    let asked = Arc::<Mutex<Vec<String>>>::default();
    let (now, log) = (config.clone(), asked.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (config, log) = (now.lock().unwrap().clone(), log.clone());
            std::thread::spawn(move || reply(stream, config, &log));
        }
    });
    Server { url, config, asked }
}

fn reply(stream: TcpStream, config: Arc<ServerConfig>, log: &Mutex<Vec<String>>) {
    let mut stream = StreamOwned::new(ServerConnection::new(config).unwrap(), stream);
    let mut head = String::new();
    // Whoever refuses the certificate goes away.
    for line in BufReader::new(&mut stream).lines().map_while(std::result::Result::ok) {
        if line.is_empty() {
            break;
        }
        head += &(line + "\n");
    }
    let json = |body: &str| {
        let text = format!(r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1"{body}}}}}"#);
        format!("200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}", text.len())
    };
    let answer = if head.contains("/search3") {
        json(r#","searchResult3":{"song":[{"id":"a","title":"a","album":"Low","artist":"Ann","size":10}]}"#)
    } else if head.contains("/stream") {
        log.lock().unwrap().push(head.clone());
        if head.contains("maxBitRate") {
            // It doesn't know how long that gets.
            "200 OK\r\nContent-Type: audio/mpeg\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n012\r\n2\r\n34\r\n0\r\n\r\n"
                .into()
        } else if head.to_lowercase().contains("range: bytes=4-") {
            let (end, music) = (MUSIC.len(), &MUSIC[4..]);
            format!(
                "206 Partial Content\r\nContent-Type: audio/flac\r\nContent-Range: bytes 4-{}/{end}\r\n\
                 Content-Length: {}\r\n\r\n{music}",
                end - 1,
                music.len()
            )
        } else {
            format!("200 OK\r\nContent-Type: audio/flac\r\nContent-Length: {}\r\n\r\n{MUSIC}", MUSIC.len())
        }
    } else {
        json("")
    };
    if !head.is_empty() {
        let answer = answer.replacen("\r\n", "\r\nConnection: close\r\n", 1);
        let _ = write!(stream, "HTTP/1.1 {answer}");
        stream.conn.send_close_notify();
        let _ = stream.flush();
    }
}

fn library() -> (Library, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let library = Library::new(Db::in_memory().unwrap(), ProviderRegistry::with_builtin(), secrets);
    (library.with_copies(dir.path().join("offline")), dir)
}

fn settings(server: &Server, certificate: &str) -> Settings {
    let all =
        [("url", server.url.as_str()), ("username", "me"), ("password", "x"), (CERTIFICATE, certificate)];
    all.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The fingerprint and the reason of a refusal.
fn refused<T: std::fmt::Debug>(result: Result<T>) -> (String, String) {
    match result {
        Err(Error::Certificate { reason, fingerprint }) => (fingerprint, reason),
        other => panic!("{other:?}"),
    }
}

/// Asks as the player does.
fn get(address: &str, headers: &str) -> String {
    let rest = address.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    write!(stream, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n{headers}\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

#[test]
fn only_the_allowed_certificate_is_accepted() {
    let (server, (library, _dir)) = (serve(), library());
    let (fingerprint, reason) = refused(library.add_source("navidrome", "", &settings(&server, "")));
    assert_eq!(fingerprint, FIRST);
    assert!(reason.contains("signed"), "{reason}");
    let (_, reason) = refused(library.add_source("navidrome", "", &settings(&server, SECOND)));
    assert!(reason.contains("allowed"), "{reason}");
    assert!(library.add_source("navidrome", "", &settings(&server, "nonsense")).is_err());
    assert!(library.db().sources().unwrap().is_empty());

    let id = library.add_source("navidrome", "", &settings(&server, FIRST)).unwrap();
    assert_eq!(library.sync(id, &mut |_| {}).unwrap().changed, 1);

    // The server gets a new one. Nothing is sent there until the user has allowed it, too.
    *server.config.lock().unwrap() = config("second");
    assert_eq!(refused(library.sync(id, &mut |_| {})).0, SECOND);
    assert!(!library.is_away(id));
    let mut unchanged = settings(&server, FIRST);
    unchanged.insert("password".into(), String::new());
    assert_eq!(refused(library.edit_source(id, "", &unchanged)).0, SECOND);
    unchanged.insert(CERTIFICATE.into(), SECOND.into());
    assert!(library.edit_source(id, "", &unchanged).unwrap());
    library.sync(id, &mut |_| {}).unwrap();
}

#[test]
fn music_comes_through_kokum() {
    let (server, (library, _dir)) = (serve(), library());
    let id = library.add_source("navidrome", "", &settings(&server, FIRST)).unwrap();
    library.sync(id, &mut |_| {}).unwrap();
    let track = library.db().tracks(&TrackQuery::All, None).unwrap().remove(0);
    let address = library.stream(&track).unwrap().location;
    assert!(address.starts_with("http://127.0.0.1:"));
    assert!(get(&address, "").ends_with(&format!("\r\n\r\n{MUSIC}")));
    let part = get(&address, "Range: bytes=4-\r\n").to_lowercase();
    assert!(part.starts_with("http/1.1 206") && part.contains("content-range: bytes 4-9/10"), "{part}");
    assert!(part.ends_with("\r\n\r\n456789"));
    let asked = server.asked.lock().unwrap().last().unwrap().to_lowercase();
    assert!(!asked.contains("host: 127.0.0.1\n") && asked.contains("accept-encoding: identity"), "{asked}");

    // Of unknown length.
    library.set_metered(true);
    let smaller = get(&library.stream(&track).unwrap().location, "");
    assert!(
        smaller.ends_with("\r\n\r\n5\r\n01234\r\n0\r\n\r\n") || smaller.ends_with("2\r\n34\r\n0\r\n\r\n"),
        "{smaller}"
    );
    library.set_metered(false);

    library.keep_offline(&[Want::Track(track.id)], true).unwrap();
    assert_eq!(library.copy_offline(&mut |_| {}).unwrap(), CopyEnd::Done);
    let copy = library.stream(&track).unwrap().location;
    assert_eq!(std::fs::read_to_string(copy).unwrap(), MUSIC);

    // Other programs on this device don't know the secret, and it ends with the source.
    let (start, secret) = address.split_at(address.find("/rest/").unwrap());
    let host = &start[..start.rfind('/').unwrap()];
    assert!(get(&format!("{host}{secret}"), "").starts_with("HTTP/1.1 404"));
    library.remove_source(id).unwrap();
    assert!(get(&address, "").starts_with("HTTP/1.1 404"));
}
