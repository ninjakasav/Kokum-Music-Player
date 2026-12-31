//! How much of the network's data playing takes.

#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "these are tests")]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kokum_core::{LibraryTrack, StreamSource};
use kokum_player::{Event, Options, Player};

/// Bytes in a second of the server's music.
const SECOND: usize = 44_100 * 4;

/// Serves music of any length: `/SECONDS`, or `/SECONDS/made` as if it were made smaller right now, which
/// nobody can seek in.
struct Server {
    address: String,
    sent: Arc<AtomicUsize>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let sent = Arc::new(AtomicUsize::new(0));
        let counter = sent.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let counter = counter.clone();
                std::thread::spawn(move || answer(&stream.unwrap(), &counter));
            }
        });
        Self { address, sent }
    }

    /// In seconds of music.
    fn sent(&self) -> usize {
        self.sent.load(Ordering::Relaxed) / SECOND
    }

    /// Waits until nothing is loaded any more.
    fn settled(&self) -> usize {
        loop {
            let before = self.sent.load(Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(400));
            if self.sent.load(Ordering::Relaxed) < before + SECOND {
                return self.sent();
            }
        }
    }

    fn player(&self) -> (Player, Receiver<Event>) {
        let (sender, events) = channel();
        let address = self.address.clone();
        let player = Player::new(
            &Options { silent: true, ..Options::default() },
            move |track| {
                Ok(StreamSource {
                    location: format!("http://{address}/{}", track.remote_id),
                    ..Default::default()
                })
            },
            move |event| drop(sender.send(event)),
        );
        (player.unwrap(), events)
    }
}

/// The system would otherwise take megabytes from the server that nobody has asked for.
fn keep_little(stream: &TcpStream) {
    use std::os::fd::AsRawFd;
    let size: libc::c_int = 64 * 1024;
    // SAFETY: the socket is open, and the option is a number of this size.
    unsafe {
        let length = size_of::<libc::c_int>() as libc::socklen_t;
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&raw const size).cast(),
            length,
        );
    }
}

fn answer(mut stream: &TcpStream, sent: &AtomicUsize) -> Option<()> {
    keep_little(stream);
    let mut lines = BufReader::new(stream).lines().map_while(Result::ok).take_while(|l| !l.is_empty());
    let path = lines.next()?.split(' ').nth(1)?.to_owned();
    let range = lines.find_map(|l| l.strip_prefix("Range: bytes=").map(str::to_owned)).unwrap_or_default();
    let mut range = range.split('-').map(|n| n.parse::<usize>().ok());
    let (from, to) = (range.next().flatten(), range.next().flatten());
    let made = path.ends_with("/made");
    let size = path.split('/').nth(1)?.parse::<usize>().ok()? * SECOND;
    let mut head = Vec::new();
    head.extend_from_slice(b"RIFF");
    head.extend_from_slice(&(size as u32 + 36).to_le_bytes());
    head.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    head.extend_from_slice(&44_100u32.to_le_bytes());
    head.extend_from_slice(&(SECOND as u32).to_le_bytes());
    head.extend_from_slice(b"\x04\0\x10\0data");
    head.extend_from_slice(&(size as u32).to_le_bytes());
    let whole = head.len() + size;
    let end = to.filter(|_| !made).map_or(whole, |to| whole.min(to + 1));
    let mut at = from.filter(|_| !made).unwrap_or(0);
    let answer = if made {
        "200 OK\r\nAccept-Ranges: none".into()
    } else {
        format!(
            "206 Partial Content\r\nContent-Range: bytes {at}-{}/{whole}\r\nContent-Length: {}",
            end - 1,
            end - at
        )
    };
    write!(stream, "HTTP/1.1 {answer}\r\nContent-Type: audio/wav\r\nConnection: close\r\n\r\n").ok()?;
    let silence = [0; 16 * 1024];
    while at < end {
        let part =
            head.get(at..).filter(|p| !p.is_empty()).unwrap_or(&silence[..silence.len().min(end - at)]);
        stream.write_all(part).ok()?;
        at += part.len();
        sent.fetch_add(part.len(), Ordering::Relaxed);
    }
    Some(())
}

fn tracks(count: i64, path: &str) -> Vec<LibraryTrack> {
    let track = |id| LibraryTrack { id, source_id: 1, remote_id: path.into(), ..LibraryTrack::default() };
    (1..=count).map(track).collect()
}

/// Waits for a position from which on `is` is true.
fn wait_for(events: &Receiver<Event>, is: impl Fn(u64) -> bool) {
    let begin = Instant::now();
    loop {
        match events.recv_timeout(Duration::from_secs(10)).unwrap() {
            Event::Position { ms, .. } if is(ms) => return,
            Event::Failed { reason, .. } => panic!("{reason}"),
            _ => assert!(begin.elapsed() < Duration::from_secs(20), "it took too long"),
        }
    }
}

fn wait_for_start(events: &Receiver<Event>) {
    while !matches!(events.recv_timeout(Duration::from_secs(10)).unwrap(), Event::Started(_)) {}
    wait_for(events, |ms| ms > 0);
}

/// Plays the first moment of 15 tracks. Returns how many seconds of music that has loaded.
fn skip_through(sparing: bool) -> usize {
    let server = Server::start();
    let (player, events) = server.player();
    player.set_sparing(sparing);
    player.play(tracks(16, "170"), 0);
    for _ in 0..15 {
        wait_for_start(&events);
        std::thread::sleep(Duration::from_millis(300));
        player.next();
    }
    server.settled()
}

#[test]
fn skipped_tracks_cost_little_where_data_is_dear() {
    let loaded = skip_through(true);
    println!("{loaded} s of music for 15 skipped tracks");
    // 20 of each, and a few to find out what it is. Without the limit, it is all 170.
    assert!(loaded < 16 * 32, "{loaded} s");
}

#[test]
fn more_is_loaded_for_someone_who_listens() {
    let server = Server::start();
    let (player, events) = server.player();
    player.set_sparing(true);
    player.play(tracks(1, "170"), 0);
    wait_for_start(&events);
    assert!((18..33).contains(&server.settled()), "{} s", server.sent());
    wait_for(&events, |ms| ms > 16_000);
    let loaded = server.settled();
    assert!((95..125).contains(&loaded), "{loaded} s");
    // Back at home, there is no reason to wait.
    player.set_sparing(false);
    std::thread::sleep(Duration::from_millis(500));
    assert!(server.settled() > 130, "{} s", server.sent());
}

#[test]
fn whole_tracks_are_loaded_once() {
    let server = Server::start();
    let (player, events) = server.player();
    player.set_sparing(true);
    player.play(tracks(5, "2"), 0);
    while events.recv_timeout(Duration::from_secs(10)).unwrap() != Event::Stopped {}
    assert!((10..15).contains(&server.sent()), "{} s", server.sent());
}

#[test]
fn seeking_waits_for_music_that_is_made_while_it_is_sent() {
    let server = Server::start();
    let (player, events) = server.player();
    player.set_sparing(true);
    // At once, as after a restart.
    player.play(tracks(1, "120/made"), 0);
    player.seek(90_000);
    wait_for(&events, |ms| (90_300..95_000).contains(&ms));
    // Back to what is still there, and ahead once more.
    player.seek(85_000);
    wait_for(&events, |ms| (85_300..89_000).contains(&ms));
    player.seek(110_000);
    wait_for(&events, |ms| (110_300..114_000).contains(&ms));
    assert!(server.sent() <= 121, "{} s: it was asked for again", server.sent());
}

#[test]
fn seeking_goes_on_after_loading_had_stopped() {
    let server = Server::start();
    let (player, events) = server.player();
    player.set_sparing(true);
    player.play(tracks(1, "120/made"), 0);
    wait_for_start(&events);
    // The first seconds are there, and mpv rests.
    server.settled();
    player.seek(100_000);
    wait_for(&events, |ms| (100_300..104_000).contains(&ms));
}

#[test]
fn a_pause_holds_while_a_seek_waits() {
    let server = Server::start();
    let (player, events) = server.player();
    player.set_sparing(true);
    player.play(tracks(1, "120/made"), 0);
    wait_for_start(&events);
    player.seek(100_000);
    player.set_paused(true);
    std::thread::sleep(Duration::from_millis(1500));
    while events.try_recv().is_ok() {}
    player.set_paused(false);
    wait_for(&events, |ms| (100_000..100_900).contains(&ms));
}

#[test]
fn seeking_works_in_music_that_does_not_fit_in_memory() {
    let server = Server::start();
    let (player, events) = server.player();
    player.play(tracks(1, "900/made"), 0);
    wait_for_start(&events);
    player.seek(500_000);
    wait_for(&events, |ms| (500_300..505_000).contains(&ms));
    // Long forgotten.
    player.seek(5_000);
    wait_for(&events, |ms| (5_300..9_000).contains(&ms));
}
