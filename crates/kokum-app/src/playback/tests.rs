//! From a list to counted plays, with real files and a real player, and without any window.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kokum_core::db::Db;
use kokum_core::secrets::MemorySecrets;
use kokum_core::{Library, LibraryTrack, ProviderRegistry, Settings, TrackQuery};
use kokum_player::{Event, Options, Repeat};

use super::{Notice, Playback};
use crate::sleep::{SleepTimer, clock};

/// More than anything here takes, even on a busy computer.
const PATIENCE: Duration = Duration::from_secs(20);

/// A library with `count` silent tracks of `ms` in one folder.
fn library(folder: &Path, count: usize, ms: u32) -> Arc<Library> {
    for i in 1..=count {
        std::fs::write(folder.join(format!("{i:02}.wav")), wav(ms)).unwrap();
    }
    let secrets = Arc::new(MemorySecrets::default());
    let library = Library::new(Db::in_memory().unwrap(), ProviderRegistry::with_builtin(), secrets);
    let settings = Settings::from([("path".into(), folder.to_str().unwrap().into())]);
    let id = library.add_source("local-folder", "", &settings).unwrap();
    library.sync(id, &mut |_| {}).unwrap();
    Arc::new(library)
}

fn wav(ms: u32) -> Vec<u8> {
    const RATE: u32 = 8000;
    let size = RATE * ms / 1000 * 2;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + size).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend([1u16, 1].map(u16::to_le_bytes).concat());
    file.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
    file.extend([2u16, 16].map(u16::to_le_bytes).concat());
    file.extend(b"data");
    file.extend(size.to_le_bytes());
    file.resize(file.len() + size as usize, 0);
    file
}

fn tracks(library: &Library) -> Vec<LibraryTrack> {
    let mut tracks = library.db().tracks(&TrackQuery::All, None).unwrap();
    tracks.sort_by(|a, b| a.title.cmp(&b.title));
    tracks
}

fn ids(tracks: &[LibraryTrack]) -> Vec<i64> {
    tracks.iter().map(|t| t.id).collect()
}

fn start(library: &Arc<Library>) -> (Playback, Receiver<Notice>) {
    let (sender, notices) = channel();
    let options = Options { silent: true, ..Options::default() };
    let playback = Playback::new(library.clone(), &options, move |notice| drop(sender.send(notice))).unwrap();
    (playback, notices)
}

/// The first notice that `pick` takes.
fn wait<T>(notices: &Receiver<Notice>, mut pick: impl FnMut(&Notice) -> Option<T>) -> T {
    let end = Instant::now() + PATIENCE;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let notice = notices.recv_timeout(left).expect("it happens in time");
        if let Notice::Player(Event::Failed { track, reason }) = &notice {
            panic!("{}: {reason}", track.title);
        }
        if let Some(found) = pick(&notice) {
            return found;
        }
    }
}

fn wait_for_start(notices: &Receiver<Notice>) -> i64 {
    wait(notices, |n| if let Notice::Player(Event::Started(track)) = n { Some(track.id) } else { None })
}

fn wait_for_sleep(notices: &Receiver<Notice>, text: &str) {
    wait(notices, |n| matches!(n, Notice::Sleep(t) if t == text).then_some(()));
}

#[test]
fn a_list_plays_to_its_end_and_every_track_counts() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 3, 1500);
    let list = tracks(&library);
    let (playback, notices) = start(&library);
    playback.play(list.clone(), 0, true);
    let (mut counted, mut ended) = (Vec::new(), false);
    // The last play may be counted after the end.
    wait(&notices, |n| {
        match n {
            Notice::Counted(id) => counted.push(*id),
            Notice::Player(Event::Stopped) => ended = true,
            _ => {}
        }
        (ended && counted.len() == list.len()).then_some(())
    });
    assert_eq!(counted, ids(&list));
    assert_eq!(playback.queue().len(), 1, "Autoplay adds nothing to a list with an order");
    assert!(tracks(&library).iter().all(|t| t.play_count == 1));
}

#[test]
fn autoplay_goes_on_from_one_track() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 8, 60_000);
    let list = tracks(&library);
    let (playback, notices) = start(&library);
    playback.play(list.clone(), 2, false);
    assert_eq!(wait_for_start(&notices), list[2].id);
    let added = wait(&notices, |n| match n {
        Notice::Player(Event::Queue { upcoming }) if upcoming.len() > 1 => Some(upcoming.len() - 1),
        _ => None,
    });
    assert_eq!(playback.autoplayed(), added);
    // One of them becomes the user's own by being moved, and the others make room for what is added.
    let mine = playback.queue()[1].id;
    playback.move_upcoming(&[mine], Vec::new());
    playback.add(vec![list[2].clone()], false);
    let queue = wait(&notices, |n| match n {
        Notice::Player(Event::Queue { upcoming }) if upcoming.len() == 3 => Some(ids(upcoming)),
        _ => None,
    });
    assert_eq!(queue, [list[2].id, mine, list[2].id]);
}

#[test]
fn autoplay_goes_on_from_what_was_added_to_an_empty_queue() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 8, 60_000);
    let list = tracks(&library);
    let (playback, notices) = start(&library);
    playback.add(vec![list[2].clone()], true);
    wait(&notices, |n| {
        matches!(n, Notice::Player(Event::Queue { upcoming }) if upcoming.len() == 1).then_some(())
    });
    // It waits for the user to begin.
    assert_eq!(playback.autoplayed(), 0);
    playback.player().toggle();
    assert_eq!(wait_for_start(&notices), list[2].id);
    wait(&notices, |n| {
        matches!(n, Notice::Player(Event::Queue { upcoming }) if upcoming.len() > 1).then_some(())
    });
    assert_eq!(playback.queue()[0].id, list[2].id);
}

#[test]
fn the_queue_comes_back_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 3, 60_000);
    let list = tracks(&library);
    let (playback, notices) = start(&library);
    playback.set_repeat(Repeat::One);
    playback.play(list.clone(), 1, true);
    assert_eq!(wait_for_start(&notices), list[1].id);
    playback.player().seek(30_000);
    wait(&notices, |n| matches!(n, Notice::Player(Event::Position { ms: 30_000.., .. })).then_some(()));
    playback.save_now();
    drop(playback);

    let (playback, notices) = start(&library);
    playback.restore();
    assert_eq!(playback.repeat(), Repeat::One);
    let (id, ms) = wait(&notices, |n| match n {
        Notice::Player(Event::Restored { track, ms }) => Some((track.id, *ms)),
        _ => None,
    });
    assert_eq!(id, list[1].id);
    assert!((30_000..35_000).contains(&ms), "{ms}");
    assert_eq!(playback.position_ms(), ms);
    assert_eq!(ids(&playback.queue()), [list[1].id, list[2].id]);
}

#[test]
fn music_goes_on_without_a_window() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 2, 60_000);
    let list = tracks(&library);
    let (playback, notices) = start(&library);
    assert!(!playback.resume(), "there is nothing yet");
    playback.play(list.clone(), 1, true);
    wait_for_start(&notices);
    playback.player().seek(30_000);
    wait(&notices, |n| matches!(n, Notice::Player(Event::Position { ms: 30_000.., .. })).then_some(()));
    playback.save_now();
    drop(playback);

    let (playback, notices) = start(&library);
    // A window may come at the same time.
    playback.restore();
    assert!(playback.resume());
    let ms = wait(&notices, |n| match n {
        Notice::Player(Event::Position { ms, .. }) => Some(*ms),
        _ => None,
    });
    assert!((30_000..35_000).contains(&ms), "{ms}");
    assert_eq!(playback.track().map(|t| t.id), Some(list[1].id));

    playback.player().set_paused(true);
    wait(&notices, |n| matches!(n, Notice::Player(Event::Paused(true))).then_some(()));
    assert!(playback.resume());
    wait(&notices, |n| matches!(n, Notice::Player(Event::Paused(false))).then_some(()));
}

#[test]
fn the_old_queue_does_not_replace_what_the_user_plays() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 2, 60_000);
    let list = tracks(&library);
    let (playback, notices) = start(&library);
    playback.play(vec![list[0].clone()], 0, true);
    wait_for_start(&notices);
    playback.save_now();
    drop(playback);

    let (playback, notices) = start(&library);
    playback.play(vec![list[1].clone()], 0, true);
    playback.restore();
    assert_eq!(wait_for_start(&notices), list[1].id);
    // Long enough for the old one to be found.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(ids(&playback.queue()), [list[1].id]);
}

#[test]
fn the_sleep_timer_ends_the_music_after_the_track() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 3, 1000);
    let list = tracks(&library);
    let (playback, notices) = start(&library);
    playback.set_sleep(SleepTimer::AfterTrack);
    wait_for_sleep(&notices, "Track");
    playback.play(list.clone(), 0, true);
    assert_eq!(wait_for_start(&notices), list[0].id);
    wait(&notices, |n| match n {
        Notice::Player(Event::Started(track)) => panic!("{} began", track.title),
        Notice::Player(Event::Stopped) => Some(()),
        _ => None,
    });
    // It was for this one time.
    wait_for_sleep(&notices, "");
    playback.player().toggle();
    assert_eq!(wait_for_start(&notices), list[1].id);
    assert_eq!(wait_for_start(&notices), list[2].id);
}

#[test]
fn the_sleep_timer_pauses_the_music_on_time() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 1, 60_000);
    let (playback, notices) = start(&library);
    playback.play(tracks(&library), 0, true);
    wait_for_start(&notices);
    let begin = Instant::now();
    playback.set_sleep(SleepTimer::At(clock() + 1500));
    wait_for_sleep(&notices, "2 s");
    wait(&notices, |n| matches!(n, Notice::Player(Event::Paused(true))).then_some(()));
    let took = begin.elapsed();
    assert!((1400..4000).contains(&took.as_millis()), "{took:?}");
}

#[test]
fn a_new_screen_is_told_what_plays() {
    let folder = tempfile::tempdir().unwrap();
    let library = library(folder.path(), 2, 60_000);
    let list = tracks(&library);
    let (playback, notices) = start(&library);
    playback.restore();
    playback.play(list.clone(), 1, true);
    wait_for_start(&notices);
    playback.player().seek(30_000);
    wait(&notices, |n| matches!(n, Notice::Player(Event::Position { ms: 30_000.., .. })).then_some(()));

    playback.restore();
    let ms = wait(&notices, |n| match n {
        Notice::Player(Event::Restored { track, ms }) if track.id == list[1].id => Some(*ms),
        _ => None,
    });
    assert!((30_000..35_000).contains(&ms), "{ms}");
    let paused = wait(&notices, |n| match n {
        Notice::Player(Event::Paused(paused)) => Some(*paused),
        _ => None,
    });
    assert!(!paused, "it goes on playing");
}
