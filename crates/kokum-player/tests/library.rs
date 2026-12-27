//! From a library source to sound: real files, and a stream that needs a header.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use kokum_core::db::Db;
use kokum_core::secrets::MemorySecrets;
use kokum_core::*;
use kokum_player::{Event, Options, Player};

const FORMATS: [(&str, &str); 6] = [
    ("flac", "flac"),
    ("mp3", "libmp3lame"),
    ("m4a", "aac"),
    ("opus", "libopus"),
    ("ogg", "libvorbis"),
    ("wav", "pcm_s16le"),
];

#[test]
fn scans_and_plays_every_common_format() {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("skipped: this test makes its files with ffmpeg");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for (extension, codec) in FORMATS {
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=duration=0.4:sample_rate=48000", "-c:a", codec])
            .args(["-metadata", &format!("title=In {extension}"), "-metadata", "artist=Tester"])
            .arg(dir.path().join(format!("x.{extension}")))
            .status()
            .unwrap();
        assert!(status.success(), "{extension}");
    }
    let secrets = Arc::new(MemorySecrets::default());
    let library = Arc::new(Library::new(Db::in_memory().unwrap(), ProviderRegistry::with_builtin(), secrets));
    let settings = Settings::from([("path".into(), dir.path().to_str().unwrap().into())]);
    let id = library.add_source("local-folder", "", &settings).unwrap();
    library.sync(id, &mut |_| {}).unwrap();
    let tracks = library.db().tracks(&TrackQuery::Artist("tester".into()), None).unwrap();
    assert_eq!(tracks.len(), FORMATS.len());
    assert!(tracks.iter().all(|t| t.title.starts_with("In ") && t.duration_ms >= 390), "{tracks:#?}");

    let (sender, events) = channel();
    let resolver = library.clone();
    let player = Player::new(
        &Options { silent: true },
        move |t| resolver.stream(t).map_err(|e| e.to_string()),
        move |e| drop(sender.send(e)),
    )
    .unwrap();
    player.play(tracks, 0);
    let mut started = 0;
    loop {
        match events.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Started(_) => started += 1,
            Event::Failed { track, reason } => panic!("{}: {reason}", track.title),
            Event::Stopped => break,
            _ => {}
        }
    }
    assert_eq!(started, FORMATS.len());
}

#[test]
fn streams_send_their_headers() {
    const TOKEN: &str = "MediaBrowser Token=\"a=b%c\"";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Audio/1/stream?static=true", listener.local_addr().unwrap());
    let (sender, header) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
            for line in lines.take_while(|l| !l.is_empty()) {
                if let Some(value) = line.strip_prefix("Authorization: ") {
                    let _ = sender.send(value.to_owned());
                }
            }
            let _ =
                stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let resolve = move |_: &LibraryTrack| {
        Ok(StreamSource {
            location: url.clone(),
            headers: vec![("Authorization".into(), TOKEN.into())],
            gain: Some(-3.5),
        })
    };
    let player = Player::new(&Options { silent: true }, resolve, |_| {}).unwrap();
    player.play(vec![remote_track()], 0);
    assert_eq!(header.recv_timeout(Duration::from_secs(5)).unwrap(), TOKEN);
}

fn remote_track() -> LibraryTrack {
    LibraryTrack {
        id: 1,
        source_id: 1,
        remote_id: "1".into(),
        title: "T".into(),
        artist: String::new(),
        artists: Vec::new(),
        album: String::new(),
        genre: String::new(),
        year: None,
        duration_ms: 0,
        artwork_id: None,
        favorite: false,
        play_count: 0,
    }
}

/// Without a limit, mpv keeps up to 200 MB of a stream in memory.
#[test]
fn a_long_stream_is_not_downloaded_at_once() {
    const SIZE: u32 = 300_000_000;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/long.wav", listener.local_addr().unwrap());
    let sent = Arc::new(AtomicUsize::new(0));
    let counter = sent.clone();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        while request.read_line(&mut line).unwrap() > 2 {
            line.clear();
        }
        let rate = 44_100u32;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(SIZE + 36).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 4).to_le_bytes());
        wav.extend_from_slice(b"\x04\0\x10\0data");
        wav.extend_from_slice(&SIZE.to_le_bytes());
        let length = SIZE as usize + wav.len();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {length}\r\n\r\n")
            .unwrap();
        stream.write_all(&wav).unwrap();
        let chunk = [0; 65536];
        while counter.load(Ordering::Relaxed) < SIZE as usize && stream.write_all(&chunk).is_ok() {
            counter.fetch_add(chunk.len(), Ordering::Relaxed);
        }
    });

    let (sender, events) = channel();
    let player = Player::new(
        &Options { silent: true },
        move |_| Ok(StreamSource { location: url.clone(), ..Default::default() }),
        move |e| drop(sender.send(e)),
    )
    .unwrap();
    player.play(vec![remote_track()], 0);
    while !matches!(events.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Position { ms: 1.., .. }) {}
    // Wait until the download pauses.
    let mut before = 0;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let now = sent.load(Ordering::Relaxed);
        if now < before + 2_000_000 {
            break;
        }
        before = now;
    }
    let megabytes = sent.load(Ordering::Relaxed) / 1_000_000;
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        println!(
            "{megabytes} MB fetched; {}",
            status.lines().find(|l| l.starts_with("RssAnon")).unwrap_or("")
        );
    }
    assert!((5..60).contains(&megabytes), "{megabytes} MB fetched");
}
