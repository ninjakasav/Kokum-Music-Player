//! Plays real files through libmpv, without a sound device.

// The helpers count as tests, too.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kokum_core::{LibraryTrack, Move, Station, StreamSource};
use kokum_player::{EQ_BANDS, Event, Options, Player, Repeat, Snapshot};

fn track(dir: &Path, id: i64, ms: u64) -> LibraryTrack {
    let path = dir.join(format!("{id}.wav"));
    let data = (44_100 * ms / 1000) as u32 * 2;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + data).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1u16, 1].map(u16::to_le_bytes).concat());
    wav.extend([44_100u32, 88_200].map(u32::to_le_bytes).concat());
    wav.extend([2u16, 16].map(u16::to_le_bytes).concat());
    wav.extend(b"data");
    wav.extend(data.to_le_bytes());
    wav.resize(wav.len() + data as usize, 0);
    std::fs::write(&path, wav).unwrap();
    LibraryTrack {
        id,
        source_id: 1,
        remote_id: path.to_str().unwrap().into(),
        title: format!("Track {id}"),
        artist: String::new(),
        artists: Vec::new(),
        album: String::new(),
        genre: String::new(),
        year: None,
        duration_ms: ms,
        artwork_id: None,
        favorite: false,
        play_count: 0,
    }
}

fn player() -> (Player, Receiver<Event>) {
    let (sender, events) = channel();
    let resolve = |t: &LibraryTrack| match t.remote_id.as_str() {
        "unresolvable" => Err("offline".to_string()),
        path => Ok(StreamSource { location: path.into(), ..Default::default() }),
    };
    let player = Player::new(&Options { silent: true }, resolve, move |e| drop(sender.send(e))).unwrap();
    (player, events)
}

/// Collects events until one matches.
fn until(events: &Receiver<Event>, mut matches: impl FnMut(&Event) -> bool) -> Vec<Event> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    while let Ok(event) = events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        let done = matches(&event);
        seen.push(event);
        if done {
            return seen;
        }
    }
    panic!("not seen in time; got {seen:#?}");
}

fn started(events: &[Event]) -> Vec<i64> {
    events.iter().filter_map(|e| if let Event::Started(t) = e { Some(t.id) } else { None }).collect()
}

#[test]
fn plays_through_the_queue_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    player.play((1..=4).map(|i| track(dir.path(), i, 300)).collect(), 1);
    let begin = Instant::now();
    let seen = until(&events, |e| *e == Event::Stopped);
    assert_eq!(started(&seen), [2, 3, 4]);
    assert!(begin.elapsed() < Duration::from_millis(2500), "gaps between tracks: {:?}", begin.elapsed());
    // Play after the end starts the last track again.
    player.toggle();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [4]);
}

#[test]
fn skips_failures_and_never_loops_on_them() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let good = track(dir.path(), 1, 200);
    let missing = LibraryTrack { id: 2, remote_id: "/nowhere/x.flac".into(), ..good.clone() };
    let offline = LibraryTrack { id: 3, remote_id: "unresolvable".into(), ..good.clone() };
    let last = track(dir.path(), 4, 200);
    player.play(vec![missing.clone(), good, offline.clone(), missing.clone(), last], 0);
    let seen = until(&events, |e| *e == Event::Stopped);
    let playable: Vec<_> = started(&seen).into_iter().filter(|id| *id != 2).collect();
    assert_eq!(playable, [1, 4], "{seen:#?}");

    player.set_repeat(Repeat::All);
    player.play(vec![missing, offline], 0);
    until(&events, |e| *e == Event::Stopped);
}

#[test]
fn controls() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let tracks: Vec<_> = (1..=5).map(|i| track(dir.path(), i, 60_000)).collect();
    player.play(tracks, 0);
    until(&events, |e| matches!(e, Event::Position { ms: 1.., .. }));

    player.next();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [2]);
    until(&events, |e| matches!(e, Event::Position { ms: 1.., .. }));
    player.seek(30_000);
    until(&events, |e| matches!(e, Event::Position { ms: 30_000, .. }));
    until(&events, |e| matches!(e, Event::Position { ms: 30_001.., duration_ms: 60_000 }));
    // Late in the track, "previous" restarts it; early, it goes back.
    player.previous();
    until(&events, |e| matches!(e, Event::Position { ms: 0, .. }));
    until(&events, |e| matches!(e, Event::Position { ms: 1..3000, .. }));
    player.previous();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [1]);

    player.toggle();
    until(&events, |e| *e == Event::Paused(true));
    player.set_shuffle(true);
    let seen = until(&events, |e| matches!(e, Event::Queue { upcoming } if upcoming.len() == 5));
    let Some(Event::Queue { upcoming }) = seen.last() else { unreachable!() };
    assert_eq!(upcoming[0].id, 1, "shuffling keeps the current track");
    let third = upcoming[2].id;
    player.jump(2);
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [third]);

    // The preloaded track follows a change of the repeat mode.
    player.set_repeat(Repeat::One);
    player.seek(59_800);
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [third]);
}

#[test]
fn removing_a_source_takes_its_tracks_out_of_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let mut tracks: Vec<_> = (1..=5).map(|i| track(dir.path(), i, 60_000)).collect();
    for i in [0, 2, 3] {
        tracks[i].source_id = 2;
    }
    let upcoming = |event: &Event| match event {
        Event::Queue { upcoming } => Some(upcoming.iter().map(|t| t.id).collect::<Vec<_>>()),
        _ => None,
    };
    // Track 3 is playing, so what's left after it goes on.
    player.play(tracks, 2);
    until(&events, |e| matches!(e, Event::Position { ms: 1.., .. }));
    player.remove_source(2);
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [5]);
    until(&events, |e| upcoming(e) == Some(vec![5]));
    player.previous();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [2]);
    // Nothing is left.
    player.remove_source(1);
    until(&events, |e| *e == Event::Stopped);
    until(&events, |e| upcoming(e) == Some(vec![]));
}

#[test]
fn added_tracks_play_next_or_last() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let mut tracks: Vec<_> = (1..=4).map(|id| track(dir.path(), id, 400)).collect();
    let (last, next) = (tracks.pop().unwrap(), tracks.pop().unwrap());
    // Into an empty queue: it waits there until the user plays it.
    player.add(vec![tracks.remove(0)], true);
    until(&events, |e| matches!(e, Event::Queue { upcoming } if upcoming.len() == 1));
    player.toggle();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [1]);
    player.add(tracks, false);
    player.add(vec![last], false);
    player.add(vec![next], true);
    // The track that was to come next is already loaded, and makes way.
    assert_eq!(started(&until(&events, |e| *e == Event::Stopped)), [3, 2, 4]);
}

#[test]
fn a_moved_track_is_the_one_that_plays_next() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let tracks: Vec<_> = (1..=4).map(|i| track(dir.path(), i, 60_000)).collect();
    player.play(tracks, 0);
    // By now the second track is open already.
    until(&events, |e| matches!(e, Event::Position { ms: 1.., .. }));
    player.move_upcoming(vec![Move { track: 4, from: 3, to: 1 }]);
    // Too late: track 4 is there now.
    player.move_upcoming(vec![Move { track: 2, from: 1, to: 3 }, Move { track: 3, from: 3, to: 1 }]);
    player.seek(59_800);
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [4]);
    player.next();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [2]);
}

#[test]
fn a_queue_is_extended_only_at_the_expected_end() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let tracks: Vec<_> = (1..=5).map(|id| track(dir.path(), id, 400)).collect();
    player.play(tracks[..2].to_vec(), 0);
    until(&events, |e| matches!(e, Event::Started(_)));
    player.extend(vec![tracks[4].clone()], 1);
    player.extend(tracks[2..4].to_vec(), 2);
    player.remove_upcoming(vec![1, 3]);
    assert_eq!(started(&until(&events, |e| *e == Event::Stopped)), [2, 4]);
}

/// A tone that begins after a second of silence.
fn late_tone(dir: &Path, channels: u16) -> LibraryTrack {
    let mut track = track(dir, 90 + i64::from(channels), 100);
    track.duration_ms = 2500;
    let samples = (0..44_100 * 5 / 2).flat_map(|i| {
        let loud = if i < 44_100 { 0.0 } else { 9000.0 };
        let value = (f64::from(i) / 44_100.0 * 1000.0 * std::f64::consts::TAU).sin() * loud;
        std::iter::repeat_n(value as i16, channels.into())
    });
    let data: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
    let mut wav = std::fs::read(&track.remote_id).unwrap();
    wav.truncate(40);
    wav[22..24].copy_from_slice(&channels.to_le_bytes());
    wav[28..32].copy_from_slice(&(88_200 * u32::from(channels)).to_le_bytes());
    wav[32..34].copy_from_slice(&(2 * channels).to_le_bytes());
    wav[4..8].copy_from_slice(&(36 + data.len() as u32).to_le_bytes());
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    std::fs::write(&track.remote_id, wav).unwrap();
    track
}

#[cfg(unix)]
#[test]
fn levels_match_what_is_heard() {
    let dir = tempfile::tempdir().unwrap();
    for channels in [1, 2, 6] {
        let (player, events) = player();
        player.measure_levels(true);
        player.play(vec![late_tone(dir.path(), channels)], 0);
        let mut position = (Instant::now(), 0);
        let (mut quiet, mut loud) = (0, None);
        until(&events, |e| {
            match e {
                Event::Position { ms, .. } => position = (Instant::now(), *ms),
                Event::Levels(levels) => {
                    let loudest = (0..levels.len()).max_by(|a, b| levels[*a].total_cmp(&levels[*b])).unwrap();
                    if levels[loudest] < -60.0 {
                        quiet += 1;
                    } else if loud.is_none() {
                        loud = Some((position.1 + position.0.elapsed().as_millis() as u64, loudest));
                    }
                }
                _ => {}
            }
            *e == Event::Stopped
        });
        let (heard, band) = loud.expect("the tone was measured");
        assert!((900..1200).contains(&heard), "{channels} channels: at {heard} ms");
        // 735 to 1051 Hz.
        assert_eq!(band, 8);
        assert!(quiet > 15, "{quiet}");
    }
}

#[test]
fn stops_after_the_track_and_waits_with_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let tracks: Vec<_> = (1..=3).map(|i| track(dir.path(), i, 1500)).collect();
    player.play(tracks, 0);
    until(&events, |e| matches!(e, Event::Position { ms, .. } if *ms > 0));
    // By now the next one is ready to follow without a gap.
    player.stop_after_track(true);
    let seen = until(&events, |e| matches!(e, Event::Restored { .. }));
    assert!(started(&seen).is_empty());
    assert!(seen.contains(&Event::Stopped));
    assert!(matches!(seen.last(), Some(Event::Restored { track, ms: 0 }) if track.id == 2));
    std::thread::sleep(Duration::from_millis(400));
    assert!(events.try_iter().all(|e| !matches!(e, Event::Started(_) | Event::Position { .. })));
    // It was for this one time.
    player.toggle();
    assert_eq!(started(&until(&events, |e| *e == Event::Stopped)), [2, 3]);
}

#[test]
fn stopping_after_the_track_can_be_called_off() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let tracks: Vec<_> = (1..=2).map(|i| track(dir.path(), i, 1500)).collect();
    player.play(tracks, 0);
    player.stop_after_track(true);
    until(&events, |e| matches!(e, Event::Position { ms, .. } if *ms > 0));
    player.stop_after_track(false);
    assert_eq!(started(&until(&events, |e| *e == Event::Stopped)), [2]);
}

#[cfg(unix)]
#[test]
fn the_equalizer_changes_what_is_heard() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    player.measure_levels(true);
    player.set_repeat(Repeat::One);
    player.play(vec![late_tone(dir.path(), 2)], 0);
    // The tone is in this band.
    let tone = |e: &Event| if let Event::Levels(l) = e { Some(l[8]) } else { None };
    let next = |from: f32, to: f32| until(&events, |e| tone(e).is_some_and(|l| (from..to).contains(&l)));
    next(-21.0, -17.0);
    let mut gains = [0.0; EQ_BANDS];
    gains[5] = -6.0;
    player.set_equalizer(gains);
    next(-27.0, -23.0);
    gains[5] = -12.0;
    player.set_equalizer(gains);
    next(-33.0, -29.0);
    // It is still so after a seek, and the next time.
    player.seek(0);
    for _ in 0..2 {
        next(f32::MIN, -60.0);
        let seen = next(-33.0, -29.0);
        assert!(!seen.iter().filter_map(tone).any(|l| l > -29.0));
    }
}

#[cfg(unix)]
#[test]
fn levels_can_be_switched_while_playing() {
    let dir = tempfile::tempdir().unwrap();
    let (player, events) = player();
    let has_levels = |events: &[Event]| events.iter().any(|e| matches!(e, Event::Levels(_)));
    let past = |from: u64| move |e: &Event| matches!(e, Event::Position { ms, .. } if *ms > from);
    player.play(vec![track(dir.path(), 1, 4000)], 0);
    assert!(!has_levels(&until(&events, past(300))));
    for _ in 0..2 {
        player.measure_levels(true);
        until(&events, |e| matches!(e, Event::Levels(_)));
        player.measure_levels(false);
        // Those that were on their way.
        std::thread::sleep(Duration::from_millis(200));
        while events.try_recv().is_ok() {}
        // The music goes on without them.
        assert!(!has_levels(&until(&events, |e| matches!(e, Event::Position { ms, .. } if *ms > 0))));
    }
    assert!(!has_levels(&until(&events, |e| *e == Event::Stopped)));
}

/// A Shoutcast-like server that announces a song, and another one once the second flag is set. Three
/// seconds after that it goes off the air, until the first flag is set again: some versions of FFmpeg
/// connect again when a stream ends.
fn station() -> (String, Arc<AtomicBool>, Arc<AtomicBool>) {
    let on_air = Arc::new(AtomicBool::new(true));
    let second_song = Arc::new(AtomicBool::new(false));
    let flags = (on_air.clone(), second_song.clone());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/live", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (on_air, second_song) = flags.clone();
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let mut request = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while request.read_line(&mut line).unwrap_or(0) > 2 {
                    line.clear();
                }
                if !on_air.load(Relaxed) {
                    let _ = stream.write_all(b"HTTP/1.0 404 Off the air\r\n\r\n");
                    return;
                }
                // Silence as raw samples, with a title after every `EVERY` bytes.
                const EVERY: usize = 8820;
                let head = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: audio/L16;rate=44100;channels=1\r\nicy-metaint: {EVERY}\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes());
                // A second at once, and the rest in real time as a station does: mpv only looks for a new title
                // about once a second, and only while something arrives.
                let (mut sent, mut left) = (0, 30);
                while left > 0 {
                    if sent >= 10 {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    sent += 1;
                    let song = if second_song.load(Relaxed) {
                        left -= 1;
                        "KODA - Rain"
                    } else {
                        "Maren - Tide"
                    };
                    let mut title = format!("StreamTitle='{song}';").into_bytes();
                    title.resize(title.len().next_multiple_of(16), 0);
                    let mut chunk = vec![0; EVERY];
                    chunk.push((title.len() / 16) as u8);
                    chunk.extend(title);
                    if stream.write_all(&chunk).is_err() {
                        return;
                    }
                }
                on_air.store(false, Relaxed);
            });
        }
    });
    (url, on_air, second_song)
}

#[test]
fn radio_stations_announce_songs_and_never_turn_into_another() {
    let station = |id, url: String| Station { id, name: format!("Station {id}"), url, picture: None }.track();
    let (player, events) = player();
    let (first, on_air, second_song) = self::station();
    player.play(vec![station(1, first), station(2, self::station().0)], 0);
    let mut titles = Vec::new();
    let seen = until(&events, |e| {
        if let Event::StreamTitle(title) = e {
            titles.push(title.clone());
            second_song.store(true, Relaxed);
        }
        *e == Event::Stopped
    });
    // It ended by itself, without going on to the second one.
    assert_eq!(started(&seen), [-1]);
    assert_eq!(titles, ["Maren - Tide", "KODA - Rain"]);
    assert!(seen.iter().all(|e| !matches!(e, Event::Position { duration_ms: 1.., .. })));

    // Play tunes in again; next and previous change the station.
    on_air.store(true, Relaxed);
    player.toggle();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [-1]);
    player.next();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [-2]);
    until(&events, |e| matches!(e, Event::Position { ms: 1.., .. }));
    player.seek_by(10_000);
    on_air.store(true, Relaxed);
    player.previous();
    assert_eq!(started(&until(&events, |e| matches!(e, Event::Started(_)))), [-1]);

    // One that isn't there is reported, not skipped.
    let gone = Station { id: 3, name: "Gone".into(), url: "unresolvable".into(), picture: None }.track();
    player.play(vec![gone, station(4, self::station().0)], 0);
    let seen = until(&events, |e| *e == Event::Stopped);
    assert!(seen.iter().any(|e| matches!(e, Event::Failed { track, .. } if track.id == -3)));
    assert!(!started(&seen).contains(&-4));
}

/// mpv must not call back into a player that is gone. That crashed now and then.
#[test]
fn closes_while_mpv_is_busy() {
    let sound = LibraryTrack {
        remote_id: "av://lavfi:anoisesrc=d=0.05".into(),
        ..Station { id: 1, name: String::new(), url: String::new(), picture: None }.track()
    };
    std::thread::scope(|scope| {
        for thread in 0..12 {
            let sound = &sound;
            scope.spawn(move || {
                for i in 0..60 {
                    let (player, _events) = player();
                    player.play(vec![sound.clone()], 0);
                    std::thread::sleep(Duration::from_micros((i * 1370 + thread * 991) % 90_000));
                }
            });
        }
    });
}

#[test]
fn a_restored_queue_waits_and_goes_on_where_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let tracks: Vec<_> = (1..=3).map(|id| track(dir.path(), id, 6000)).collect();
    let some = |tracks: &[LibraryTrack]| tracks.iter().cloned().map(Some).collect::<Vec<_>>();
    let (player, events) = player();
    let snapshot = Snapshot { tracks: vec![1, 2, 3], order: vec![2, 0, 1], position: 1, shuffle: true };
    player.restore(snapshot.clone(), some(&tracks), 3000);
    let seen = until(&events, |e| matches!(e, Event::Restored { .. }));
    assert_eq!(seen[1..], [Event::Changed(snapshot), Event::Restored { track: tracks[0].clone(), ms: 3000 }]);
    let Event::Queue { upcoming } = &seen[0] else { panic!("{seen:?}") };
    assert_eq!(upcoming.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 2]);
    // Nothing plays.
    assert!(events.recv_timeout(Duration::from_millis(400)).is_err());

    // It can be moved before it plays; clicking twice doesn't lose the place.
    player.seek_by(1000);
    until(&events, |e| *e == Event::Position { ms: 4000, duration_ms: 6000 });
    player.toggle();
    player.set_paused(false);
    let seen = until(&events, |e| matches!(e, Event::Position { ms, .. } if *ms > 4000));
    assert_eq!(started(&seen).last(), Some(&1));
    for event in &seen {
        if let Event::Position { ms, .. } = event {
            assert!(*ms >= 4000, "{seen:?}");
        }
    }
    // The next one begins at its start, and the one before is still there.
    player.next();
    let seen = until(&events, |e| matches!(e, Event::Position { ms, .. } if (1..3000).contains(ms)));
    assert_eq!(started(&seen), [2]);
    player.jump(0);
    until(&events, |e| matches!(e, Event::Started(t) if t.id == 2));
    player.previous();
    until(&events, |e| matches!(e, Event::Started(t) if t.id == 1));
}
