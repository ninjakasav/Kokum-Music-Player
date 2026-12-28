//! Telling servers about plays, also about those that they have missed.

// The helpers count as tests, too.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kokum_core::db::Db;
use kokum_core::secrets::MemorySecrets;
use kokum_core::*;

#[derive(Default)]
struct State {
    offline: bool,
    /// What it answers for every play while it is online, such as a proxy without its server.
    broken: bool,
    gone: Vec<&'static str>,
    refused: Vec<&'static str>,
    slow: bool,
    /// The plays that it knows of.
    heard: Vec<(String, i64)>,
}

/// A server with the tracks "1" to "3".
struct Server(Arc<Mutex<State>>);

impl LibraryProvider for Server {
    fn capabilities(&self) -> Capabilities {
        Capabilities { playback_reports: true, ..Capabilities::default() }
    }
    fn check(&self) -> Result<()> {
        let state = self.0.lock().unwrap();
        match (state.offline, state.broken) {
            (true, _) => Err(Error::Offline("gone".into())),
            (_, true) => Err(Error::Remote("HTTP 404".into())),
            _ => Ok(()),
        }
    }
    fn scan(&self, _: &KnownTracks, sink: &mut ScanSink) -> Result<Scan> {
        self.check()?;
        for id in ["1", "2", "3"] {
            let track = Track { remote_id: id.into(), title: id.into(), ..Track::default() };
            sink(ScanItem::Track(Box::new(track)))?;
        }
        Ok(Scan::Complete)
    }
    fn stream(&self, _: &str) -> Result<StreamSource> {
        Err(Error::NotFound("track"))
    }
    fn artwork(&self, _: &str, _: u32) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    fn report_playback(&self, id: &str, report: PlaybackReport) -> Result<()> {
        if self.0.lock().unwrap().slow {
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut state = self.0.lock().unwrap();
        if state.offline {
            return Err(Error::Offline("gone".into()));
        }
        if state.broken || state.gone.contains(&id) {
            return Err(Error::NotFound("track"));
        }
        if state.refused.contains(&id) {
            return Err(Error::Remote("HTTP 500".into()));
        }
        if let PlaybackReport::Played { at } = report {
            state.heard.push((id.into(), at));
        }
        Ok(())
    }
}

struct Test {
    library: Library,
    source: i64,
    server: Arc<Mutex<State>>,
}

impl Test {
    fn new() -> Self {
        let server = Arc::new(Mutex::new(State::default()));
        let state = server.clone();
        let mut registry = ProviderRegistry::default();
        registry.register(ProviderDescriptor {
            kind: "server",
            name: "Server",
            description: "",
            note: "",
            playlists: PlaylistSync::Off,
            remote: true,
            fields: &[],
            build: Arc::new(move |_| Ok(Arc::new(Server(state.clone())))),
        });
        let library = Library::new(Db::in_memory().unwrap(), registry, Arc::new(MemorySecrets::default()));
        let source = library.add_source("server", "", &Settings::new()).unwrap();
        let test = Self { library, source, server };
        test.sync().unwrap();
        test
    }

    fn set(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.server.lock().unwrap());
    }

    fn sync(&self) -> Result<SyncReport> {
        self.library.sync(self.source, &mut |_| {})
    }

    fn track(&self, title: &str) -> LibraryTrack {
        let tracks = self.library.db().tracks(&TrackQuery::All, None).unwrap();
        tracks.into_iter().find(|t| t.title == title).unwrap()
    }

    fn play(&self, title: &str, at: i64) -> Result<()> {
        self.library.report_playback(&self.track(title), PlaybackReport::Played { at })
    }

    /// What the server knows, as "track at time".
    fn heard(&self) -> Vec<String> {
        self.server.lock().unwrap().heard.iter().map(|(id, at)| format!("{id} at {at}")).collect()
    }

    fn waiting(&self) -> bool {
        self.library.db().missed_play(self.source, 0).unwrap().is_some()
    }
}

#[test]
fn a_sync_tells_the_server_what_it_missed_and_when_it_was() {
    let test = Test::new();
    test.play("1", 100).unwrap();
    test.set(|s| s.offline = true);
    assert!(test.play("2", 200).is_err());
    assert!(test.play("1", 300).is_err());
    assert!(test.sync().is_err());
    assert_eq!(test.heard(), ["1 at 100"]);
    // They count here at once.
    assert_eq!(test.track("1").play_count, 2);

    test.set(|s| s.offline = false);
    test.sync().unwrap();
    assert_eq!(test.heard(), ["1 at 100", "2 at 200", "1 at 300"]);
    // Only once.
    test.sync().unwrap();
    assert_eq!(test.heard().len(), 3);
    assert_eq!(test.track("1").play_count, 2);
}

#[test]
fn the_next_play_takes_missed_ones_along() {
    let test = Test::new();
    test.set(|s| s.offline = true);
    assert!(test.play("1", 100).is_err());
    test.set(|s| s.offline = false);
    // That a track begins is only news at that moment.
    test.library.report_playback(&test.track("2"), PlaybackReport::Started).unwrap();
    assert!(test.heard().is_empty());
    test.play("2", 200).unwrap();
    assert_eq!(test.heard(), ["1 at 100", "2 at 200"]);
}

#[test]
fn a_source_out_of_reach_isnt_asked() {
    let test = Test::new();
    test.set(|s| s.offline = true);
    assert!(test.library.look_for(test.source));
    test.set(|s| s.offline = false);
    assert!(matches!(test.play("1", 100), Err(Error::Offline(_))));
    assert!(test.heard().is_empty());
    assert!(!test.library.look_for(test.source));
    test.sync().unwrap();
    assert_eq!(test.heard(), ["1 at 100"]);
}

#[test]
fn a_refused_play_waits_without_holding_up_others() {
    let test = Test::new();
    test.set(|s| s.refused = vec!["1"]);
    test.play("1", 100).unwrap();
    test.play("2", 200).unwrap();
    assert_eq!(test.heard(), ["2 at 200"]);
    test.set(|s| s.refused.clear());
    test.sync().unwrap();
    assert_eq!(test.heard(), ["2 at 200", "1 at 100"]);
}

#[test]
fn a_track_that_the_server_lost_is_given_up() {
    let test = Test::new();
    test.set(|s| s.gone = vec!["1"]);
    test.play("1", 100).unwrap();
    assert!(!test.waiting());
    assert_eq!(test.library.db().history_len().unwrap(), 1);
}

/// It says "not found" for everything, which means nothing about the track.
#[test]
fn a_proxy_without_its_server_loses_no_plays() {
    let test = Test::new();
    test.set(|s| s.broken = true);
    assert!(test.play("1", 100).is_err());
    assert!(test.play("2", 200).is_err());
    test.set(|s| s.broken = false);
    test.sync().unwrap();
    assert_eq!(test.heard(), ["1 at 100", "2 at 200"]);
}

#[test]
fn plays_at_the_same_time_are_told_once() {
    let test = Test::new();
    test.set(|s| s.slow = true);
    std::thread::scope(|scope| {
        for at in 0..12 {
            let test = &test;
            scope.spawn(move || test.play("1", at).unwrap());
        }
    });
    assert!(!test.waiting());
    let mut heard = test.heard();
    heard.sort();
    heard.dedup();
    assert_eq!((heard.len(), test.heard().len()), (12, 12));
}
