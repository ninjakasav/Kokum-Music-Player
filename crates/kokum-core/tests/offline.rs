//! Copies of music from a small server that can fail in many ways.

// The helpers count as tests, too.
#![allow(clippy::unwrap_used, clippy::needless_pass_by_value)]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kokum_core::db::{Db, METERED_QUALITY, OFFLINE_LIMIT, OFFLINE_QUALITY};
use kokum_core::secrets::MemorySecrets;
use kokum_core::*;

/// Id, title, album and what is in the file.
type Song = (&'static str, &'static str, &'static str, String);

struct State {
    online: bool,
    songs: Vec<Song>,
    /// This song's download ends after half of it.
    broken: Option<&'static str>,
    /// This song's file is gone, which the server says with status 200.
    missing: Option<&'static str>,
    asked: Vec<String>,
    /// It can start in the middle of what it makes smaller.
    parts: bool,
    /// The last request.
    line: String,
}

type Server = Arc<Mutex<State>>;

fn song(id: &'static str, album: &'static str, size: usize) -> Song {
    (id, id, album, id.repeat(size))
}

fn answer(state: &mut State, line: &str) -> Option<(&'static str, String, usize)> {
    if !state.online {
        return None;
    }
    state.line = line.into();
    let json = |body: &str| {
        let text = format!(r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1"{body}}}}}"#);
        let length = text.len();
        Some(("application/json", text, length))
    };
    let method = line.split("/rest/").nth(1).unwrap().split('.').next().unwrap();
    match method {
        "search3" => {
            let song = |(id, title, album, file): &Song| {
                format!(
                    r#"{{"id":"{id}","title":"{title}","album":"{album}","artist":"Ann","size":{}}}"#,
                    file.len()
                )
            };
            let songs: Vec<_> = state.songs.iter().map(song).collect();
            json(&format!(r#","searchResult3":{{"song":[{}]}}"#, songs.join(",")))
        }
        "stream" => {
            let id = line.split("&id=").nth(1).unwrap().split(['&', ' ']).next().unwrap();
            state.asked.push(id.into());
            if state.missing == Some(id) {
                return json("");
            }
            let file = state.songs.iter().find(|s| s.0 == id).unwrap().3.clone();
            let length = file.len();
            let sent = if state.broken == Some(id) { length / 2 } else { length };
            Some(("audio/flac", file[..sent].into(), length))
        }
        "getOpenSubsonicExtensions" if state.parts => {
            json(r#","openSubsonicExtensions":[{"name":"transcodeOffset","versions":[1]}]"#)
        }
        _ => json(""),
    }
}

fn serve(songs: Vec<Song>) -> (String, Server) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = State {
        online: true,
        songs,
        broken: None,
        missing: None,
        asked: Vec::new(),
        parts: false,
        line: String::new(),
    };
    let state = Arc::new(Mutex::new(state));
    let server = state.clone();
    let reply = move |mut stream: TcpStream| {
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
        let Some(line) = lines.next() else { return };
        lines.take_while(|l| !l.is_empty()).for_each(drop);
        if let Some((kind, body, length)) = answer(&mut server.lock().unwrap(), &line) {
            let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {length}");
            write!(stream, "{head}\r\nConnection: close\r\n\r\n{body}").unwrap();
        }
    };
    std::thread::spawn(move || listener.incoming().flatten().for_each(reply));
    (url, state)
}

struct Test {
    library: Library,
    source: i64,
    server: Server,
    copies: PathBuf,
    _dir: tempfile::TempDir,
}

/// With tracks "a" and "b" on the album "Low", and "c" on "High". Their files have 100 bytes each.
fn test() -> Test {
    let dir = tempfile::tempdir().unwrap();
    let copies = dir.path().join("offline");
    let (url, server) = serve(vec![song("a", "Low", 100), song("b", "Low", 100), song("c", "High", 100)]);
    let db = Db::open(&dir.path().join("library.db")).unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let library = Library::new(db, ProviderRegistry::with_builtin(), secrets).with_copies(copies.clone());
    let settings = [("url", url.as_str()), ("username", "me"), ("password", "x")];
    let settings: Settings = settings.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let source = library.add_source("navidrome", "", &settings).unwrap();
    let test = Test { library, source, server, copies, _dir: dir };
    test.sync();
    test
}

impl Test {
    fn sync(&self) {
        self.library.sync(self.source, &mut |_| {}).unwrap();
    }

    fn server(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.server.lock().unwrap());
    }

    fn track(&self, title: &str) -> LibraryTrack {
        let tracks = self.library.db().tracks(&TrackQuery::All, None).unwrap();
        tracks.into_iter().find(|t| t.title == title).unwrap()
    }

    fn keep(&self, titles: &[&str], keep: bool) {
        let wants: Vec<_> = titles.iter().map(|t| Want::Track(self.track(t).id)).collect();
        self.library.keep_offline(&wants, keep).unwrap();
    }

    fn keep_album(&self, name: &str, keep: bool) {
        self.library.keep_offline(&[Want::Album { name: name.into(), artist: "Ann".into() }], keep).unwrap();
    }

    fn copy(&self) -> CopyEnd {
        self.library.copy_offline(&mut |_| {}).unwrap()
    }

    /// The tracks that have a copy.
    fn copied(&self) -> String {
        let tracks = self.library.db().tracks(&TrackQuery::Offline, None).unwrap();
        let mut titles: Vec<_> = tracks.into_iter().map(|t| t.title).collect();
        titles.sort();
        titles.join(" ")
    }

    /// What the server was asked for since the last time.
    fn asked(&self) -> String {
        std::mem::take(&mut self.server.lock().unwrap().asked).join(" ")
    }

    fn files(&self) -> usize {
        let folder = self.copies.join(self.source.to_string());
        std::fs::read_dir(folder).map_or(0, Iterator::count)
    }

    fn stream(&self, title: &str) -> Result<String> {
        self.library.stream(&self.track(title)).map(|s| s.location)
    }
}

#[test]
fn albums_and_tracks_are_copied_and_played_from_there() {
    let test = test();
    test.keep(&["c"], true);
    test.keep_album("Low", true);
    let mut news = Vec::new();
    let end = test.library.copy_offline(&mut |n| match n {
        CopyNews::Copying(track, left) => news.push(format!("{} {left}", track.title)),
        CopyNews::Changed(ids) => news.push(format!("{} changed", ids.len())),
    });
    assert_eq!(end.unwrap(), CopyEnd::Done);
    // First what was marked first, then the album in its order.
    assert_eq!(news, ["c 3", "1 changed", "a 2", "1 changed", "b 1", "1 changed"]);
    assert_eq!((test.asked().as_str(), test.copied().as_str(), test.files()), ("c a b", "a b c", 3));

    let (a, c) = (test.track("a"), test.track("c"));
    assert_eq!(((a.copied, a.kept), (c.copied, c.kept)), ((true, false), (true, true)));
    let albums = test.library.db().groups(GroupBy::Album).unwrap();
    assert_eq!(
        albums.iter().map(|g| (g.name.as_str(), g.kept)).collect::<Vec<_>>(),
        [("High", Some(false)), ("Low", Some(true))]
    );
    let copy = test.stream("a").unwrap();
    assert!(Path::new(&copy).starts_with(&test.copies));
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "a".repeat(100));

    // Nothing is left to do, and a new track on the album comes along.
    assert_eq!((test.copy(), test.asked().as_str()), (CopyEnd::Done, ""));
    test.server(|s| s.songs.push(song("d", "Low", 100)));
    test.sync();
    assert_eq!((test.copy(), test.asked().as_str()), (CopyEnd::Done, "d"));

    // "a" stays because of its own mark.
    test.keep(&["a"], true);
    test.keep_album("Low", false);
    test.keep(&["c"], false);
    assert_eq!((test.copy(), test.copied().as_str(), test.files()), (CopyEnd::Done, "a", 1));
    assert!(test.stream("c").unwrap().starts_with("http://"));
}

#[test]
fn a_broken_download_leaves_nothing_and_does_not_hold_up_others() {
    let test = test();
    test.server(|s| (s.broken, s.missing) = (Some("a"), Some("b")));
    test.keep(&["a", "b", "c"], true);
    assert!(matches!(test.copy(), CopyEnd::Later(2, _)));
    // The server answers, so it isn't away.
    assert!(!test.library.is_away(test.source));
    assert_eq!((test.copied().as_str(), test.files()), ("c", 1));
    assert!(test.stream("a").unwrap().starts_with("http://"));
    test.server(|s| (s.broken, s.missing) = (None, None));
    assert_eq!((test.copy(), test.copied().as_str()), (CopyEnd::Done, "a b c"));
}

#[test]
fn a_new_version_replaces_the_copy_once_it_is_there() {
    let test = test();
    test.keep(&["a"], true);
    test.copy();
    test.server(|s| {
        s.songs[0] = ("a", "a", "Low", "new".into());
        s.broken = Some("a");
    });
    test.sync();
    assert!(matches!(test.copy(), CopyEnd::Later(1, _)));
    let read = || std::fs::read_to_string(test.stream("a").unwrap()).unwrap();
    assert_eq!(read(), "a".repeat(100));
    test.server(|s| s.broken = None);
    assert_eq!((test.copy(), read()), (CopyEnd::Done, "new".into()));
    test.asked();
    assert_eq!((test.copy(), test.asked().as_str()), (CopyEnd::Done, ""));
    // Tracks that the server deletes lose their copy, too.
    test.server(|s| drop(s.songs.remove(0)));
    test.sync();
    assert_eq!((test.copy(), test.files()), (CopyEnd::Done, 0));
}

#[test]
fn the_limit_is_never_exceeded() {
    let test = test();
    test.library.db().set_preference(OFFLINE_LIMIT, "250").unwrap();
    test.keep(&["a", "b", "c"], true);
    assert_eq!((test.copy(), test.copied().as_str(), test.files()), (CopyEnd::NoRoom, "a b", 2));
    test.library.db().set_preference(OFFLINE_LIMIT, "150").unwrap();
    assert_eq!((test.copy(), test.copied().as_str(), test.files()), (CopyEnd::NoRoom, "a", 1));
    test.library.db().set_preference(OFFLINE_LIMIT, "none").unwrap();
    assert_eq!((test.copy(), test.copied().as_str()), (CopyEnd::Done, "a b c"));
}

#[test]
fn files_that_somebody_deletes_or_changes_are_fetched_again() {
    let test = test();
    test.keep(&["a", "b", "c"], true);
    test.copy();
    std::fs::remove_file(test.stream("a").unwrap()).unwrap();
    std::fs::write(test.stream("b").unwrap(), "short").unwrap();
    std::fs::write(test.copies.join(format!("{}/unknown", test.source)), "?").unwrap();
    // Even before the check, the missing one still plays.
    assert!(test.stream("a").unwrap().starts_with("http://"));
    test.asked();
    test.library.check_copies().unwrap();
    assert_eq!((test.copied().as_str(), test.files()), ("c", 1));
    assert_eq!((test.copy(), test.asked().as_str()), (CopyEnd::Done, "a b"));
}

#[test]
fn without_the_server_only_copies_play() {
    let test = test();
    test.keep(&["a"], true);
    test.copy();
    test.keep(&["b"], true);
    test.server(|s| s.online = false);
    assert!(matches!(test.copy(), CopyEnd::Later(1, _)));
    assert!(test.library.is_away(test.source));
    assert!(test.stream("a").is_ok());
    assert!(matches!(test.stream("c"), Err(Error::Offline(_))));
    // Autoplay offers nothing that can't be played.
    let seed = test.track("c").id;
    let next = test.library.autoplay(&[seed], &[seed], 5).unwrap();
    assert_eq!(next.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["a"]);

    // A failed sync notices as well, and takes nothing away.
    assert!(test.library.sync(test.source, &mut |_| {}).is_err());
    assert_eq!(test.copied(), "a");
    test.server(|s| s.online = true);
    assert!(!test.library.look_for(test.source));
    assert_eq!((test.copy(), test.copied().as_str()), (CopyEnd::Done, "a b"));
}

#[test]
fn a_removed_source_takes_its_copies_along() {
    let test = test();
    test.keep_album("Low", true);
    test.copy();
    assert_eq!(test.files(), 2);
    test.library.remove_source(test.source).unwrap();
    assert_eq!((test.files(), test.library.db().copies().unwrap().len()), (0, 0));
    assert_eq!(test.copy(), CopyEnd::Done);
}

#[test]
fn a_removed_source_takes_the_marks_of_its_albums_along() {
    let test = test();
    let (url, _server) = serve(vec![song("d", "Low", 100)]);
    let settings = [("url", url.as_str()), ("username", "me"), ("password", "x")];
    let settings: Settings = settings.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let other = test.library.add_source("navidrome", "", &settings).unwrap();
    test.library.sync(other, &mut |_| {}).unwrap();
    let marks = || test.library.db().offline_numbers().unwrap().marks;
    // The library misses the last one, perhaps only for a while.
    for album in ["Low", "High", "Gone"] {
        test.keep_album(album, true);
    }
    test.keep(&["a"], true);
    assert_eq!(marks(), 4);
    // "Low" is in the other source as well.
    test.library.remove_source(test.source).unwrap();
    assert_eq!(marks(), 2);
    test.copy();
    assert_eq!(test.copied(), "d");
    test.library.remove_source(other).unwrap();
    assert_eq!(marks(), 0);
}

#[test]
fn less_is_loaded_where_data_is_dear() {
    let test = test();
    assert!(test.stream("a").unwrap().contains("format=raw"));
    test.library.set_metered(true);
    assert!(test.stream("a").unwrap().contains("maxBitRate=192"));
    test.library.db().set_preference(METERED_QUALITY, "original").unwrap();
    assert!(test.stream("a").unwrap().contains("format=raw"));

    test.keep(&["a", "b"], true);
    assert!(matches!(test.copy(), CopyEnd::Later(2, reason) if reason.contains("Wi-Fi")));
    assert_eq!(test.files(), 0);
    test.library.set_metered(false);
    assert_eq!(test.copy(), CopyEnd::Done);
    // Copies cost nothing any more.
    test.library.set_metered(true);
    assert!(!test.stream("a").unwrap().starts_with("http"));
}

#[test]
fn copying_stops_until_the_user_wants_more() {
    let test = test();
    test.keep(&["a", "b"], true);
    // While the first is on its way.
    let end = test.library.copy_offline(&mut |n| {
        if matches!(n, CopyNews::Copying(..)) {
            test.library.stop_copying(true).unwrap();
        }
    });
    assert_eq!((end.unwrap(), test.files()), (CopyEnd::Stopped(2), 0));
    assert_eq!(test.copy(), CopyEnd::Stopped(2));
    // Also after a restart.
    let db = Db::open(&test.copies.with_file_name("library.db")).unwrap();
    let again = Library::new(db, ProviderRegistry::with_builtin(), Arc::new(MemorySecrets::default()));
    let again = again.with_copies(test.copies.clone());
    assert_eq!(again.copy_offline(&mut |_| {}).unwrap(), CopyEnd::Stopped(2));

    test.library.stop_copying(false).unwrap();
    assert_eq!((test.copy(), test.copied().as_str()), (CopyEnd::Done, "a b"));
    // Deleting goes on, and so does everything once something new is wanted.
    test.library.stop_copying(true).unwrap();
    test.keep(&["a"], false);
    assert_eq!((test.copy(), test.copied().as_str()), (CopyEnd::Done, "b"));
    test.keep(&["c"], true);
    assert_eq!((test.copy(), test.copied().as_str()), (CopyEnd::Done, "b c"));
}

#[test]
fn a_copy_is_given_up_where_data_gets_dear() {
    let test = test();
    test.keep(&["a"], true);
    let end = test.library.copy_offline(&mut |_| test.library.set_metered(true));
    assert!(matches!(end.unwrap(), CopyEnd::Later(1, _)));
    assert_eq!(test.files(), 0);
}

#[test]
fn a_server_that_is_back_is_noticed_while_copying() {
    let test = test();
    test.keep(&["a"], true);
    test.server(|s| s.online = false);
    assert!(matches!(test.copy(), CopyEnd::Later(1, _)));
    assert!(test.library.is_away(test.source));
    test.server(|s| s.online = true);
    assert_eq!(test.copy(), CopyEnd::Done);
    assert!(!test.library.is_away(test.source));
}

#[test]
fn smaller_music_can_start_in_the_middle_where_the_server_can() {
    let test = test();
    let source = || test.library.stream(&test.track("a")).unwrap();
    test.library.set_metered(true);
    // It doesn't answer now, so it is asked again later.
    test.server(|s| (s.online, s.parts) = (false, true));
    assert!(source().part.is_none());
    test.server(|s| s.online = true);
    let part = source().starting_at(75).unwrap();
    assert!(part.contains("id=a&") && part.contains("maxBitRate=192") && part.ends_with("&timeOffset=75"));
    // The original can be seeked in.
    test.library.set_metered(false);
    assert!(source().part.is_none());

    let other = self::test();
    other.library.set_metered(true);
    assert!(other.library.stream(&other.track("a")).unwrap().part.is_none());
}

#[test]
fn smaller_copies_are_asked_for_and_local_music_is_not_copied() {
    let test = test();
    let provider = test.library.registry().get("navidrome").unwrap();
    assert!(provider.remote && !test.library.is_remote("local-folder"));
    test.library.db().set_preference(OFFLINE_QUALITY, "192").unwrap();
    test.keep(&["a"], true);
    assert_eq!(test.copy(), CopyEnd::Done);
    test.server(|s| assert!(s.line.contains("maxBitRate=192") && !s.line.contains("format=raw")));

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("here.mp3"), "no music").unwrap();
    let settings: Settings = [("path".to_owned(), dir.path().to_str().unwrap().to_owned())].into();
    let local = test.library.add_source("local-folder", "", &settings).unwrap();
    let network = test.library.add_source("network-folder", "", &settings).unwrap();
    for id in [local, network] {
        test.library.sync(id, &mut |_| {}).unwrap();
    }
    let here = test.library.db().tracks(&TrackQuery::Search("here".into()), None).unwrap();
    let wants: Vec<_> = here.iter().map(|t| Want::Track(t.id)).collect();
    assert_eq!(wants.len(), 2);
    test.library.keep_offline(&wants, true).unwrap();
    assert_eq!(test.copy(), CopyEnd::Done);
    let copies = test.library.db().copies().unwrap();
    assert!(copies.iter().any(|c| c.key.source == network) && !copies.iter().any(|c| c.key.source == local));
}

#[test]
fn a_playlist_takes_its_copies_along_when_it_changes() {
    let test = test();
    let (a, b, c) = (test.track("a").id, test.track("b").id, test.track("c").id);
    let list = test.library.db().create_playlist("Mix", &[c, a]).unwrap();
    let kept = || test.library.db().playlists().unwrap()[0].kept;
    assert!(!kept());
    test.library.keep_offline(&[Want::Playlist(list)], true).unwrap();
    assert!(kept());
    // In its order.
    assert_eq!((test.copy(), test.asked().as_str()), (CopyEnd::Done, "c a"));
    let track = test.track("c");
    assert!(track.copied && !track.kept);

    test.library.db().add_to_playlist(list, &[b]).unwrap();
    assert_eq!((test.copy(), test.asked().as_str()), (CopyEnd::Done, "b"));
    // "c" leaves with its entry, but "a" is on a kept album, too.
    test.keep_album("Low", true);
    test.library.db().remove_from_playlist(list, &[a, c]).unwrap();
    assert_eq!((test.copy(), test.copied().as_str(), test.asked().as_str()), (CopyEnd::Done, "a b", ""));
    test.keep_album("Low", false);
    assert_eq!((test.copy(), test.copied().as_str()), (CopyEnd::Done, "b"));

    // The mark goes with the playlist.
    test.library.db().remove_playlist(list, &[]).unwrap();
    assert_eq!((test.copy(), test.files()), (CopyEnd::Done, 0));
    assert_eq!(test.library.db().offline_numbers().unwrap().marks, 0);
    // One that is gone can't be marked.
    test.library.keep_offline(&[Want::Playlist(list)], true).unwrap();
    assert_eq!(test.library.db().offline_numbers().unwrap().marks, 0);
}

#[test]
fn a_kept_playlist_can_be_unmarked() {
    let test = test();
    let a = test.track("a").id;
    let list = test.library.db().create_playlist("Mix", &[a]).unwrap();
    for (keep, files) in [(true, 1), (true, 1), (false, 0)] {
        test.library.keep_offline(&[Want::Playlist(list)], keep).unwrap();
        assert_eq!((test.copy(), test.files()), (CopyEnd::Done, files));
    }
}
