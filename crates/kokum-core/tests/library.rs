//! The library and every built-in provider, end to end. Servers are small local mocks.

// The helpers count as tests, too.
#![allow(clippy::unwrap_used, clippy::too_many_lines, clippy::needless_pass_by_value)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kokum_core::db::{Db, MERGE_ARTISTS, SPLIT_ARTISTS};
use kokum_core::secrets::{MemorySecrets, SecretStore};
use kokum_core::smart::*;
use kokum_core::*;

fn library() -> (Library, Arc<MemorySecrets>) {
    let secrets = Arc::new(MemorySecrets::default());
    let library = Library::new(Db::in_memory().unwrap(), ProviderRegistry::with_builtin(), secrets.clone());
    (library, secrets)
}

fn settings(pairs: &[(&str, &str)]) -> Settings {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn titles(library: &Library, query: TrackQuery) -> Vec<String> {
    library.db().tracks(&query, None).unwrap().into_iter().map(|t| t.title).collect()
}

fn set_favorite(library: &Library, track: &LibraryTrack, favorite: bool) -> Result<()> {
    let change = library.set_favorites(std::slice::from_ref(track), favorite);
    assert_eq!(change.changed.is_empty(), change.error.is_some());
    change.error.map_or(Ok(()), Err)
}

fn sync(library: &Library, id: i64) -> Result<SyncReport> {
    library.sync(id, &mut |_| {})
}

/// A second of silence, tagged through a RIFF INFO chunk.
fn write_wav(path: &Path, title: &str, artist: &str) {
    let chunk = |id: &[u8], data: &[u8]| {
        let mut out = [id, &(data.len() as u32).to_le_bytes(), data].concat();
        if data.len() % 2 == 1 {
            out.push(0);
        }
        out
    };
    let rate = 8000u32;
    let format = [
        &1u16.to_le_bytes()[..],
        &1u16.to_le_bytes(),
        &rate.to_le_bytes(),
        &(rate * 2).to_le_bytes(),
        &2u16.to_le_bytes(),
        &16u16.to_le_bytes(),
    ]
    .concat();
    let text = |s: &str| [s.as_bytes(), b"\0"].concat();
    let info = [b"INFO".to_vec(), chunk(b"INAM", &text(title)), chunk(b"IART", &text(artist))].concat();
    let body = [
        b"WAVE".to_vec(),
        chunk(b"fmt ", &format),
        chunk(b"LIST", &info),
        chunk(b"data", &vec![0; rate as usize * 2]),
    ]
    .concat();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, chunk(b"RIFF", &body)).unwrap();
}

#[test]
fn local_folder_scans_incrementally_and_removes_deleted_files() {
    let dir = tempfile::tempdir().unwrap();
    write_wav(&dir.path().join("a/one.wav"), "One", "Ann");
    write_wav(&dir.path().join("a/two.wav"), "Two", "Bob");
    std::fs::write(dir.path().join("a/cover.jpg"), b"jpeg").unwrap();
    std::fs::write(dir.path().join("a/notes.txt"), b"no").unwrap();

    let (library, _) = library();
    let id =
        library.add_source("local-folder", "", &settings(&[("path", dir.path().to_str().unwrap())])).unwrap();
    assert_eq!(sync(&library, id).unwrap(), SyncReport { found: 2, changed: 2, removed: 0, complete: true });
    assert_eq!(library.db().sources().unwrap()[0].name, "Local folder");

    let track = library.db().tracks(&TrackQuery::Search("ann on".into()), None).unwrap().remove(0);
    assert_eq!((track.title.as_str(), track.duration_ms), ("One", 1000));
    assert_eq!(library.artwork(&track, 100).unwrap().unwrap(), b"jpeg");
    assert!(Path::new(&library.stream(&track).unwrap().location).ends_with("a/one.wav"));

    // The favorite is local, and a rescan that re-reads the file keeps it.
    set_favorite(&library, &track, true).unwrap();
    write_wav(&dir.path().join("a/one.wav"), "One again", "Ann");
    std::fs::remove_file(dir.path().join("a/two.wav")).unwrap();
    assert_eq!(sync(&library, id).unwrap(), SyncReport { found: 1, changed: 1, removed: 1, complete: true });
    assert_eq!(titles(&library, TrackQuery::Favorites), ["One again"]);
    assert!(titles(&library, TrackQuery::Search("bob".into())).is_empty());
}

#[test]
fn an_unmounted_network_share_keeps_its_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let share = dir.path().join("share");
    write_wav(&share.join("one.wav"), "One", "Ann");
    let (library, _) = library();
    let id =
        library.add_source("network-folder", "NAS", &settings(&[("path", share.to_str().unwrap())])).unwrap();
    sync(&library, id).unwrap();

    // The mount point is left as an empty folder.
    std::fs::remove_file(share.join("one.wav")).unwrap();
    assert!(matches!(sync(&library, id), Err(Error::Offline(_))));
    assert_eq!(titles(&library, TrackQuery::All), ["One"]);
    assert!(library.db().sources().unwrap()[0].error.as_ref().unwrap().contains("mounted"));

    std::fs::remove_dir(&share).unwrap();
    assert!(matches!(sync(&library, id), Err(Error::Offline(_))));
    assert_eq!(titles(&library, TrackQuery::All), ["One"]);
}

/// Such as a mount point without its drive. A sync at the next start must not take everything away.
#[test]
fn an_emptied_local_folder_keeps_its_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.wav");
    write_wav(&file, "One", "Ann");
    let (library, _) = library();
    let id =
        library.add_source("local-folder", "", &settings(&[("path", dir.path().to_str().unwrap())])).unwrap();
    // Without any music so far, that is no failure.
    std::fs::remove_file(&file).unwrap();
    assert_eq!(sync(&library, id).unwrap(), SyncReport { found: 0, changed: 0, removed: 0, complete: true });
    write_wav(&file, "One", "Ann");
    sync(&library, id).unwrap();
    let track = library.db().tracks(&TrackQuery::All, None).unwrap().remove(0);
    set_favorite(&library, &track, true).unwrap();
    library.report_playback(&track, PlaybackReport::Played { at: 1_709_209_815 }).unwrap();

    std::fs::remove_file(&file).unwrap();
    // Other files, such as a note on the mount point, are no music.
    std::fs::write(dir.path().join("readme.txt"), "").unwrap();
    assert!(matches!(sync(&library, id), Err(Error::Offline(_))));
    assert_eq!(titles(&library, TrackQuery::Favorites), ["One"]);
    assert!(library.db().sources().unwrap()[0].error.as_ref().unwrap().contains("drive"));

    write_wav(&file, "One", "Ann");
    sync(&library, id).unwrap();
    let back = library.db().tracks(&TrackQuery::All, None).unwrap().remove(0);
    assert_eq!((back.id, back.favorite, back.play_count), (track.id, true, 1));
}

struct Request {
    line: String,
    authorization: String,
    host: String,
    body: String,
}

/// Answers each request with (status, content type, body).
fn serve(
    handler: impl Fn(&Request) -> (u16, &'static str, String) + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let (handler, seen) = (handler.clone(), seen.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let mut headers = HashMap::new();
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let Some((k, v)) = header.trim().split_once(": ") else { break };
                    headers.insert(k.to_lowercase(), v.to_string());
                }
                let length = headers.get("content-length").map_or(0, |l| l.parse().unwrap());
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request = Request {
                    line: line.trim_end_matches(" HTTP/1.1\r\n").into(),
                    host: headers.remove("host").unwrap_or_default(),
                    authorization: headers.remove("authorization").unwrap_or_default(),
                    body: String::from_utf8(body).unwrap(),
                };
                seen.lock().unwrap().push(request.line.clone());
                let (status, kind, body) = handler(&request);
                write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            });
        }
    });
    (url, log)
}

fn subsonic_reply(line: &str) -> (u16, &'static str, String) {
    let json = |body: &str| {
        (
            200,
            "application/json",
            format!(r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1"{body}}}}}"#),
        )
    };
    let songs = r#"[{"id":"s1","title":"Tide","artist":"Maren","album":"Low","genre":"Ambient","year":2023,
        "duration":245,"created":"2024-02-29T12:30:15Z","coverArt":"c1","starred":"2024-03-01T00:00:00Z","playCount":7,"played":"2024-03-02T00:00:00Z",
        "bpm":92,"moods":["Calm"],"isrc":["USRC17607839"],"genres":[{"name":"Ambient"},{"name":"Drone"}],"replayGain":{"trackGain":-6.5}},
        {"id":2,"title":"Rain","artist":"KODA with Maren","artists":[{"id":"k","name":"KODA"},{"id":"m","name":"Maren"}],"album":"Low","duration":10,"isVideo":false,
        "bpm":0,"moods":null,"isrc":"","replayGain":{"trackGain":0},"genres":"odd"}]"#;
    let method = line.split("/rest/").nth(1).unwrap().split('.').next().unwrap();
    match method {
        _ if !line.contains("u=me&t=") => {
            (200, "application/json", r#"{"subsonic-response":{"status":"failed","error":{"code":40,"message":"Wrong username or password"}}}"#.into())
        }
        "search3" => json(&format!(r#","searchResult3":{{"song":{songs}}}"#)),
        "getAlbumList2" => json(r#","albumList2":{"album":[{"id":"a1","name":"Low"}]}"#),
        "getAlbum" => json(&format!(r#","album":{{"id":"a1","song":{songs}}}"#)),
        "getPlaylists" => json(r#","playlists":{"playlist":[{"id":"p1","name":"Mix"}]}"#),
        "getPlaylist" => json(r#","playlist":{"id":"p1","entry":[{"id":"2"},{"id":"s1"},{"id":"gone"}]}"#),
        // Rain was starred, and Tide unstarred, in the server's own interface.
        "getStarred2" => json(r#","starred2":{"song":[{"id":"2","title":"Rain"}]}"#),
        "getCoverArt" => (200, "image/png", "png".into()),
        _ => json(""),
    }
}

#[test]
fn navidrome_and_subsonic() {
    for (kind, listing) in [("navidrome", "search3"), ("subsonic", "getAlbum.view")] {
        let (url, log) = serve(|r| subsonic_reply(&r.line));
        let (library, secrets) = library();
        let wrong = settings(&[("url", &url), ("username", "you"), ("password", "x")]);
        assert!(matches!(library.add_source(kind, "", &wrong), Err(Error::Auth(_))));
        assert!(library.db().sources().unwrap().is_empty());

        let good = settings(&[("url", &url), ("username", "me"), ("password", "sesame")]);
        let provider = (library.registry().get(kind).unwrap().build)(&good).unwrap();
        let mut traits = Vec::new();
        let mut sink = |item| {
            if let ScanItem::Track(track) = item {
                traits.push(track.traits);
            }
            Ok(())
        };
        provider.scan(&KnownTracks::new(), &mut sink).unwrap();
        let known = Traits {
            genres: vec!["Ambient".into(), "Drone".into()],
            moods: vec!["Calm".into()],
            isrc: "USRC17607839".into(),
            tempo: Some(92.0),
            gain: Some(-6.5),
            ..Traits::default()
        };
        // The second track has these fields, too, but nothing useful in them.
        let nothing = Traits { genres: vec!["odd".into()], tempo: Some(0.0), ..Traits::default() };
        assert_eq!(traits, [known, nothing]);

        let id = library.add_source(kind, "Home server", &good).unwrap();
        assert_eq!(sync(&library, id).unwrap().found, 2);
        assert!(log.lock().unwrap().iter().any(|l| l.contains(listing)), "{kind}");

        // The password is only in the keychain, and is never sent.
        assert_eq!(
            library.db().sources().unwrap()[0].settings,
            settings(&[("url", &url), ("username", "me")])
        );
        assert_eq!(secrets.get(&format!("source-{id}-password")).unwrap().unwrap(), "sesame");
        assert!(!log.lock().unwrap().iter().any(|l| l.contains("sesame")));

        let tide = library.db().tracks(&TrackQuery::Favorites, None).unwrap().remove(0);
        assert_eq!((tide.title.as_str(), tide.duration_ms, tide.year), ("Tide", 245_000, Some(2023)));
        assert_eq!(library.artwork(&tide, 64).unwrap().unwrap(), b"png");
        let stream = library.stream(&tide).unwrap();
        // For streams that lack it.
        assert_eq!(stream.gain, Some(-6.5));
        assert_eq!(library.db().tracks_with_gain().unwrap(), 1);
        let stream = stream.location;
        assert!(
            stream.contains("/rest/stream.view?")
                && stream.contains("id=s1")
                && stream.contains("format=raw")
        );

        assert_eq!(artists(&library.db()), [("KODA".into(), 1, 1), ("Maren".into(), 2, 2)]);

        let playlist = library.db().playlists().unwrap().remove(0);
        assert_eq!((playlist.name.as_str(), playlist.track_count), ("Mix", 2));
        assert_eq!(titles(&library, TrackQuery::Playlist(playlist.id)), ["Rain", "Tide"]);

        let next = library.autoplay(&[tide.id], &[tide.id], 5).unwrap();
        assert_eq!(next.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Rain"]);

        // The server's plays count here too.
        assert_eq!(tide.play_count, 7);
        assert_eq!(titles(&library, TrackQuery::MostPlayed), ["Tide"]);

        assert_eq!(library.refresh_favorites(id).unwrap().len(), 2);
        assert_eq!(titles(&library, TrackQuery::Favorites), ["Rain"]);
        assert!(library.refresh_favorites(id).unwrap().is_empty());

        // This server ignores changes, which must not go unnoticed.
        assert!(matches!(set_favorite(&library, &tide, true), Err(Error::Remote(_))));
        assert_eq!(titles(&library, TrackQuery::Favorites), ["Rain"]);
        set_favorite(&library, &tide, false).unwrap();
        library.report_playback(&tide, PlaybackReport::Played { at: 1_709_209_815 }).unwrap();
        // The mock server still says 7: the new play isn't lost.
        sync(&library, id).unwrap();
        assert_eq!(library.db().track(tide.id).unwrap().play_count, 8);
        let log = log.lock().unwrap();
        assert!(log.iter().any(|l| l.contains("/rest/unstar.view")));
        assert!(
            log.iter().any(
                |l| l.contains("/rest/scrobble.view") && l.contains("submission=true&time=1709209815000")
            )
        );
        drop(log);
        assert_eq!(titles(&library, TrackQuery::RecentlyPlayed), ["Tide"]);

        library.remove_source(id).unwrap();
        assert!(titles(&library, TrackQuery::All).is_empty());
        assert_eq!(secrets.get(&format!("source-{id}-password")).unwrap(), None);
    }
}

#[test]
fn jellyfin_signs_in_again_when_its_token_expires() {
    let logins = Mutex::new(0);
    let favorite = Mutex::new(true);
    let (url, log) = serve(move |r| {
        let json = |body: &str| (200, "application/json", body.to_string());
        let mut logins = logins.lock().unwrap();
        if r.line.starts_with("POST /Users/AuthenticateByName") {
            if !r.body.contains(r#""Pw":"sesame""#) || !r.authorization.contains("DeviceId=") {
                return (401, "text/plain", String::new());
            }
            *logins += 1;
            return json(&format!(r#"{{"AccessToken":"t{logins}","User":{{"Id":"u1"}}}}"#));
        }
        // The first token never works.
        if *logins < 2 || r.authorization != format!("MediaBrowser Token=\"t{logins}\"") {
            return (401, "text/plain", String::new());
        }
        match r.line.as_str() {
            l if l.starts_with("DELETE /UserFavoriteItems/j1") => {
                *favorite.lock().unwrap() = false;
                json("{}")
            }
            l if l.contains("filters=IsFavorite") && !*favorite.lock().unwrap() => json(r#"{"Items":[]}"#),
            // It has them once, then not any more.
            "GET /Audio/j1/Lyrics" if *favorite.lock().unwrap() => json(
                r#"{"Metadata":{"IsSynced":true},"Lyrics":[{"Text":"One","Start":10000000},{"Text":"Two","Start":25000000}]}"#,
            ),
            "GET /Audio/j1/Lyrics" => (404, "text/plain", String::new()),
            l if l.contains("ids=j1") => json(r#"{"Items":[{"Id":"j1"}]}"#),
            l if l.contains("ids=") => json(r#"{"Items":[]}"#),
            l if l.contains("includeItemTypes=Audio") => json(
                r#"{"Items":[{"Id":"j1","Name":"Orbit","Artists":["A","B, C"],"AlbumArtist":"B, C","AlbumArtists":[{"Name":"B, C","Id":"b"}],"Album":"Sat","AlbumId":"al","AlbumPrimaryImageTag":"x",
                   "Genres":["Lo-fi"],"ProductionYear":2022,"RunTimeTicks":3110000000,"DateCreated":"2024-01-01T00:00:00.0000000Z",
                   "UserData":{"IsFavorite":true,"PlayCount":3,"LastPlayedDate":"2024-03-02T00:00:00Z"}}],"TotalRecordCount":1}"#,
            ),
            l if l.contains("includeItemTypes=Playlist") => json(r#"{"Items":[{"Id":"p","Name":"Mix"}]}"#),
            l if l.contains("/Playlists/p/Items") => json(r#"{"Items":[{"Id":"j1"}]}"#),
            l if l.contains("/Images/Primary") => (404, "text/plain", String::new()),
            _ => (204, "text/plain", String::new()),
        }
    });
    let (library, _) = library();
    let id = library
        .add_source("jellyfin", "", &settings(&[("url", &url), ("username", "me"), ("password", "sesame")]))
        .unwrap();
    assert_eq!(sync(&library, id).unwrap().found, 1);
    let track = library.db().tracks(&TrackQuery::Favorites, None).unwrap().remove(0);
    assert_eq!(
        (track.artist.as_str(), track.duration_ms, track.artwork_id.as_deref()),
        ("A, B, C", 311_000, Some("al"))
    );
    assert_eq!(artists(&library.db()), [("A".into(), 1, 1), ("B, C".into(), 1, 1)]);
    assert_eq!(library.artwork(&track, 64).unwrap(), None);
    assert_eq!(library.db().playlists().unwrap()[0].track_count, 1);
    assert_eq!(track.play_count, 3);
    assert_eq!(titles(&library, TrackQuery::RecentlyPlayed), ["Orbit"]);
    library.db().set_favorites(&[track.id], false).unwrap();
    assert_eq!(library.refresh_favorites(id).unwrap(), [track.id]);
    let stream = library.stream(&track).unwrap();
    assert_eq!(stream.location, format!("{url}/Audio/j1/stream?static=true"));
    assert_eq!(stream.headers[0].1, "MediaBrowser Token=\"t2\"");
    assert_eq!(lyrics(&library, "Orbit").unwrap(), "1000 One|2500 Two");
    set_favorite(&library, &track, false).unwrap();
    assert_eq!(lyrics(&library, "Orbit"), None);
    library.report_playback(&track, PlaybackReport::Started).unwrap();
    library.report_playback(&track, PlaybackReport::Played { at: 1_709_209_815 }).unwrap();
    // Written in another way, so the track is looked for.
    let address = settings(&[("url", &format!("{url}/")), ("username", "me")]);
    assert!(library.edit_source(id, "", &address).unwrap());
    let log = log.lock().unwrap();
    assert!(log.iter().any(|l| l.contains("ids=j1")));
    assert!(log.iter().any(|l| l.starts_with("DELETE /UserFavoriteItems/j1?userId=u1")));
    assert!(log.iter().any(|l| l.contains("filters=IsFavorite")));
    // It would count that as a play.
    assert!(!log.iter().any(|l| l.contains("/Sessions/Playing")));
    assert!(log.iter().any(|l| l == "POST /UserPlayedItems/j1?userId=u1&datePlayed=20240229123015"));
}

/// A provider the library knows nothing about: it fails or stops early on request.
struct Custom(Mutex<Vec<(u32, Result<Scan>)>>);

impl LibraryProvider for Custom {
    fn check(&self) -> Result<()> {
        Ok(())
    }
    fn scan(&self, _: &KnownTracks, sink: &mut ScanSink) -> Result<Scan> {
        let (count, outcome) = self.0.lock().unwrap().remove(0);
        for i in 0..count {
            let track = Track {
                remote_id: i.to_string(),
                title: format!("T{i:03}"),
                album: "X".into(),
                ..Track::default()
            };
            sink(ScanItem::Track(Box::new(track)))?;
        }
        outcome
    }
    fn stream(&self, _: &str) -> Result<StreamSource> {
        Err(Error::NotFound("track"))
    }
    fn artwork(&self, _: &str, _: u32) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

#[test]
fn custom_providers_plug_in_and_failed_syncs_remove_nothing() {
    let mut registry = ProviderRegistry::default();
    registry.register(ProviderDescriptor {
        kind: "custom",
        name: "Custom",
        description: "",
        note: "",
        playlists: PlaylistSync::Off,
        remote: true,
        fields: &[],
        build: Arc::new(|_| {
            Ok(Arc::new(Custom(Mutex::new(vec![
                (450, Ok(Scan::Complete)),
                (210, Err(Error::Offline("gone".into()))),
                (1, Ok(Scan::Partial)),
                (3, Ok(Scan::Complete)),
            ]))))
        }),
    });
    let library = Library::new(Db::in_memory().unwrap(), registry, Arc::new(MemorySecrets::default()));
    let id = library.add_source("custom", "", &Settings::new()).unwrap();
    let count = || library.db().sources().unwrap()[0].track_count;

    let mut progress = Vec::new();
    library.sync(id, &mut |n| progress.push(n)).unwrap();
    assert_eq!((count(), progress), (450, vec![200, 400, 450]));
    assert!(sync(&library, id).is_err());
    assert_eq!(count(), 450);
    assert!(!sync(&library, id).unwrap().complete);
    assert_eq!(count(), 450);
    assert_eq!(sync(&library, id).unwrap().removed, 447);
    assert_eq!(count(), 3);
    assert_eq!(library.db().sources().unwrap()[0].error, None);

    let albums = library.db().groups(GroupBy::Album).unwrap();
    assert_eq!((albums[0].name.as_str(), albums[0].track_count), ("X", 3));
    // Search text is never read as query syntax.
    assert!(titles(&library, TrackQuery::Search("\"x* OR (".into())).is_empty());
}

#[test]
fn subsonic_fetches_albums_in_parallel() {
    let (url, _) = serve(|r| {
        let ok = |body: String| {
            let json = format!(r#"{{"subsonic-response":{{"status":"ok"{body}}}}}"#);
            (200, "application/json", json)
        };
        if r.line.contains("getAlbumList2") {
            let albums: Vec<_> = (0..18).map(|i| format!(r#"{{"id":"{i}","name":"A"}}"#)).collect();
            return ok(format!(r#","albumList2":{{"album":[{}]}}"#, albums.join(",")));
        }
        if r.line.contains("/getAlbum.view") {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let id = r.line.rsplit("id=").next().unwrap();
            // One album disappears during the scan.
            if id == "7" {
                let gone =
                    r#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"gone"}}}"#;
                return (200, "application/json", gone.into());
            }
            return ok(format!(r#","album":{{"song":[{{"id":"s{id}","title":"T","album":"A"}}]}}"#));
        }
        ok(String::new())
    });
    let (library, _) = library();
    let id = library
        .add_source("subsonic", "", &settings(&[("url", &url), ("username", "me"), ("password", "x")]))
        .unwrap();
    let begin = std::time::Instant::now();
    assert_eq!(sync(&library, id).unwrap().found, 17);
    // One at a time takes 1.8 s.
    assert!(begin.elapsed().as_millis() < 1200, "{:?}", begin.elapsed());
}

#[test]
fn removing_a_source_ends_its_sync() {
    let mut registry = ProviderRegistry::default();
    registry.register(ProviderDescriptor {
        kind: "custom",
        name: "Custom",
        description: "",
        note: "",
        playlists: PlaylistSync::Off,
        remote: true,
        fields: &[],
        build: Arc::new(|_| Ok(Arc::new(Custom(Mutex::new(vec![(900, Ok(Scan::Complete))]))))),
    });
    let library = Library::new(Db::in_memory().unwrap(), registry, Arc::new(MemorySecrets::default()));
    let id = library.add_source("custom", "", &Settings::new()).unwrap();
    let mut batches = 0;
    let result = library.sync(id, &mut |_| {
        batches += 1;
        assert!(matches!(library.edit_source(id, "", &Settings::new()), Err(Error::Busy)));
        library.remove_source(id).unwrap();
    });
    assert!(matches!(result, Err(Error::NotFound("source"))), "{result:?}");
    assert_eq!(batches, 1);
    assert!(titles(&library, TrackQuery::All).is_empty());
}

#[test]
fn a_favorite_set_during_a_sync_survives_it() {
    let (url, _) = serve(|r| subsonic_reply(&r.line));
    let (library, _) = library();
    let id = library
        .add_source("navidrome", "", &settings(&[("url", &url), ("username", "me"), ("password", "x")]))
        .unwrap();
    sync(&library, id).unwrap();
    let find = |title: &str| {
        library.db().tracks(&TrackQuery::All, None).unwrap().into_iter().find(|t| t.title == title).unwrap()
    };
    // The server's answer, from before these changes, has Tide as the only favorite.
    library
        .sync(id, &mut |_| {
            set_favorite(&library, &find("Rain"), true).unwrap();
            set_favorite(&library, &find("Tide"), false).unwrap();
        })
        .unwrap();
    assert_eq!(titles(&library, TrackQuery::Favorites), ["Rain"]);

    // A change from before a sync gives way to the server.
    sync(&library, id).unwrap();
    assert_eq!(titles(&library, TrackQuery::Favorites), ["Tide"]);
}

#[test]
fn playlist_covers_come_from_different_albums() {
    let (library, _) = library();
    let track = |id: &str, album: &str, art: Option<&str>| {
        ScanItem::Track(Box::new(Track {
            remote_id: id.into(),
            title: id.into(),
            album: album.into(),
            artwork_id: art.map(Into::into),
            ..Track::default()
        }))
    };
    let dir = tempfile::tempdir().unwrap();
    let source =
        library.add_source("local-folder", "", &settings(&[("path", dir.path().to_str().unwrap())])).unwrap();
    let items = [
        track("1", "A", Some("a1")),
        track("2", "A", Some("a2")),
        track("3", "B", None),
        track("4", "C", Some("c")),
        track("5", "", Some("c")),
        track("6", "", Some("d")),
        track("7", "E", Some("e")),
    ];
    library.db().store(source, 1, &items).unwrap();
    let mut ids: Vec<_> = library.db().tracks(&TrackQuery::All, None).unwrap().iter().map(|t| t.id).collect();
    ids.sort_unstable();
    let list = library.db().create_playlist("Mix", &ids).unwrap();
    let short = library.db().create_playlist("Short", &ids[1..3]).unwrap();
    let covers = |id| -> Vec<String> {
        library.db().playlist_covers(id, 3).unwrap().into_iter().map(|t| t.title).collect()
    };
    assert_eq!(covers(list), ["1", "4", "6"]);
    assert_eq!(covers(short), ["2"]);
}

/// Undoes versions 4 and 5, after `VERSION_5`.
const WITHOUT_ARTISTS: &str =
    "DROP TRIGGER stations_picture; DROP TRIGGER stations_delete; DROP TABLE pictures;
    ALTER TABLE playlists DROP COLUMN own_name; ALTER TABLE playlists DROP COLUMN hidden;
    ALTER TABLE playlists DROP COLUMN picture; ALTER TABLE stations DROP COLUMN picture;
    DROP TABLE track_artists; DROP TABLE artist_names; DROP TABLE artists;
    DROP TABLE artist_rules; ALTER TABLE tracks DROP COLUMN artist_list;
    ALTER TABLE tracks DROP COLUMN album_artist_list;";

#[test]
fn preferences_are_kept_and_older_libraries_get_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let db = Db::open(&path).unwrap();
    assert_eq!(db.preference("visualizer").unwrap(), None);
    db.set_preference("visualizer", "waves").unwrap();
    db.set_preference("visualizer", "bars").unwrap();
    drop(db);
    assert_eq!(Db::open(&path).unwrap().preference("visualizer").unwrap().as_deref(), Some("bars"));

    // As version 1 left it.
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(&format!(
        "{VERSION_5} {WITHOUT_ARTISTS} DROP TABLE preferences; DROP TABLE stations; PRAGMA user_version = 1;"
    ))
    .unwrap();
    old.execute("INSERT INTO sources (kind, name, settings) VALUES ('folder', 'Music', '{}')", []).unwrap();
    drop(old);
    let db = Db::open(&path).unwrap();
    assert_eq!(db.preference("visualizer").unwrap(), None);
    assert_eq!(db.sources().unwrap()[0].name, "Music");
    db.set_preference("visualizer", "bars").unwrap();
    drop(db);

    // As version 2 left it.
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(&format!(
        "{VERSION_5} {WITHOUT_ARTISTS} DROP TABLE stations; PRAGMA user_version = 2;"
    ))
    .unwrap();
    drop(old);
    let db = Db::open(&path).unwrap();
    assert_eq!(db.preference("visualizer").unwrap().as_deref(), Some("bars"));
    db.add_station("A", "http://a.test/").unwrap();
}

/// Everything a user would miss, from the first published version to today's.
#[test]
fn a_library_of_the_first_version_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(include_str!("data/version-1.sql")).unwrap();
    drop(old);
    // The second time there is nothing left to do.
    for _ in 0..2 {
        let db = Db::open(&path).unwrap();
        let titles = |query: TrackQuery| -> Vec<String> {
            db.tracks(&query, None).unwrap().into_iter().map(|t| t.title).collect()
        };
        assert_eq!(titles(TrackQuery::All), ["Four", "One", "Three", "Two"]);
        assert_eq!(titles(TrackQuery::Favorites), ["One", "Three"]);
        assert_eq!(titles(TrackQuery::MostPlayed), ["One", "Three"]);
        assert_eq!(titles(TrackQuery::RecentlyPlayed), ["Three", "One"]);
        assert_eq!(titles(TrackQuery::Search("cleo".into())), ["Three"]);
        assert_eq!(titles(TrackQuery::Playlist(1)), ["Three", "One"]);
        assert_eq!(titles(TrackQuery::Playlist(2)), ["Four", "Three"]);

        let one = db.track(1).unwrap();
        assert_eq!((one.source_id, one.remote_id.as_str(), one.play_count), (1, "a/one.flac", 7));
        assert_eq!(
            (one.year, one.duration_ms, one.artwork_id.as_deref()),
            (Some(1999), 61000, Some("a/cover.jpg"))
        );
        let playlists: Vec<_> = db.playlists().unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(playlists, ["Mine", "From the server"]);
        let sources = db.sources().unwrap();
        assert_eq!(sources.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Music", "Server"]);
        assert_eq!(
            (sources[0].settings["path"].as_str(), sources[0].synced_at),
            ("/music", Some(1700000000))
        );
        assert_eq!((sources[0].playlist_count, sources[1].playlist_count), (0, 1));
        let artists: Vec<_> = db.groups(GroupBy::Artist).unwrap().into_iter().map(|a| a.name).collect();
        assert_eq!(artists, ["Ann", "Bob", "Cleo"]);
        // When the earlier plays were isn't known.
        assert_eq!(db.history_len().unwrap(), 0);
    }
    // It was copied as it had been, once.
    let mut files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    files.retain(|name| !name.ends_with("-wal") && !name.ends_with("-shm"));
    files.sort();
    assert_eq!(files, ["library.db", "library.db.v1"]);
    let copy = rusqlite::Connection::open(dir.path().join("library.db.v1")).unwrap();
    let number = |sql: &str| copy.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!((number("PRAGMA user_version"), number("SELECT count(*) FROM tracks")), (1, 4));
}

#[test]
fn radio_stations() {
    let (url, _) = serve(|r| match r.line.split(' ').nth(1).unwrap() {
        "/live" => (200, "audio/mpeg", "sound".into()),
        "/named" => (200, "audio/mpeg\r\nicy-name: Coast FM", "sound".into()),
        "/hls.m3u8" => (200, "application/vnd.apple.mpegurl", "#EXTM3U\n#EXT-X-VERSION:3\n1.ts".into()),
        "/tune.pls" => (200, "audio/x-scpls", format!("[playlist]\nFile1=http://{}/named\n", r.host)),
        "/tune" => (200, "audio/x-mpegurl", format!("#EXTM3U\nhttp://{}/live\n", r.host)),
        "/loop.m3u" => (200, "audio/x-mpegurl", format!("http://{}/loop.m3u\n", r.host)),
        "/empty.m3u" => (200, "audio/x-mpegurl", "#EXTM3U\n".into()),
        "/page" => (200, "text/html; charset=utf-8", "<html>".into()),
        _ => (404, "text/plain", String::new()),
    });
    let (library, _) = library();
    for bad in ["/page", "/loop.m3u", "/empty.m3u", "/gone"] {
        assert!(library.add_station("X", &format!("{url}{bad}")).is_err(), "{bad}");
    }
    assert!(library.db().stations().unwrap().is_empty());

    library.add_station(" My radio ", &format!("{url}/live")).unwrap();
    library.add_station("", &format!("{url}/tune.pls")).unwrap();
    let hls = library.add_station("HLS", &format!("{url}/hls.m3u8")).unwrap();
    // This leads to the first one, which is there already.
    assert!(library.add_station("Again", &format!("{url}/tune")).is_err());

    let stations = library.db().stations().unwrap();
    let names: Vec<_> = stations.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Coast FM", "HLS", "My radio"]);
    // A playlist file is kept, and followed each time.
    assert!(stations[0].url.ends_with("/tune.pls"));
    let locations: Vec<_> =
        stations.iter().map(|s| library.stream(&s.track()).unwrap().location.replace(&url, "")).collect();
    assert_eq!(locations, ["/named", "/hls.m3u8", "/live"]);

    // The address is only checked, and has to be a new one, when it changes.
    let hls_url = format!("{url}/hls.m3u8");
    library.edit_station(hls, " Jazz ", &hls_url).unwrap();
    assert!(library.edit_station(hls, "Jazz", &format!("{url}/page")).is_err());
    assert!(library.edit_station(hls, "Jazz", &format!("{url}/live")).is_err());
    let station =
        |library: &Library| library.db().stations().unwrap().into_iter().find(|s| s.id == hls).unwrap();
    assert_eq!((station(&library).name.as_str(), station(&library).url == hls_url), ("Jazz", true));
    library.edit_station(hls, "", &format!("{url}/named")).unwrap();
    assert_eq!(station(&library).name, "Coast FM");

    // Its picture is its artwork.
    let shown = |library: &Library| library.artwork(&station(library).track(), 160).unwrap();
    assert_eq!(shown(&library), None);
    library.db().set_station_picture(hls, Some(b"one")).unwrap();
    let first = station(&library).track();
    library.db().set_station_picture(hls, Some(b"two")).unwrap();
    assert_eq!(shown(&library).as_deref(), Some(&b"two"[..]));
    assert_eq!(library.artwork(&first, 160).unwrap(), None);
    assert!(library.db().set_station_picture(999, Some(b"three")).is_err());

    library.db().remove_station(hls).unwrap();
    assert_eq!(library.db().stations().unwrap().len(), 2);
}

fn playlist_names(library: &Library) -> Vec<String> {
    library.db().playlists().unwrap().into_iter().map(|p| p.name).collect()
}

/// A server's playlists: id, name, owner and tracks.
type Lists = Arc<Mutex<Vec<(String, String, &'static str, Vec<String>)>>>;

/// A Subsonic server with the tracks a to f. The playlist "stubborn" never changes, e can't become a
/// favorite, and f doesn't although the server says so.
fn playlist_server(prefix: &'static str) -> (String, Lists, Arc<Mutex<Vec<String>>>) {
    let lists = Lists::default();
    let on_server = lists.clone();
    let starred = Mutex::new(Vec::<String>::new());
    let (url, log) = serve(move |r| {
        let ok = |body: String| {
            let reply = format!(r#"{{"subsonic-response":{{"status":"ok"{body}}}}}"#);
            (200, "application/json", reply)
        };
        let (path, query) = r.line.split_once('?').unwrap();
        let get = |key: &str| {
            let values = query.split('&').filter_map(|p| p.split_once('=')).filter(|p| p.0 == key);
            values.map(|p| p.1.replace("%20", " ")).collect::<Vec<_>>()
        };
        let one = |key: &str| get(key).into_iter().next();
        let mut lists = on_server.lock().unwrap();
        let songs = |ids: &[String]| {
            ids.iter().map(|t| format!(r#"{{"id":"{t}","title":"{t}"}}"#)).collect::<Vec<_>>().join(",")
        };
        if !query.contains("u=me&") && !query.contains("u=you&") {
            let refused =
                r#"{"subsonic-response":{"status":"failed","error":{"code":40,"message":"Wrong"}}}"#;
            return (200, "application/json", refused.into());
        } else if path.contains("getSong") && !one("id").unwrap().starts_with(prefix) {
            let missing = r#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"None"}}}"#;
            return (200, "application/json", missing.into());
        } else if path.contains("getStarred2") {
            return ok(format!(r#","starred2":{{"song":[{}]}}"#, songs(&starred.lock().unwrap())));
        } else if path.contains("star.") {
            for id in get("id") {
                let mut starred = starred.lock().unwrap();
                starred.retain(|s| *s != id);
                if id.ends_with('e') {
                    let failed =
                        r#"{"subsonic-response":{"status":"failed","error":{"code":0,"message":"No"}}}"#;
                    return (200, "application/json", failed.into());
                } else if path.contains("/star.") && !id.ends_with('f') {
                    starred.push(id);
                }
            }
        } else if path.contains("search3") {
            let ids: Vec<_> = "abcdef".chars().map(|c| format!("{prefix}{c}")).collect();
            let page = if one("songOffset").as_deref() == Some("0") { songs(&ids) } else { String::new() };
            return ok(format!(r#","searchResult3":{{"song":[{page}]}}"#));
        } else if path.contains("getPlaylists") {
            let all = lists
                .iter()
                .map(|(id, name, owner, _)| format!(r#"{{"id":"{id}","name":"{name}","owner":"{owner}"}}"#));
            return ok(format!(r#","playlists":{{"playlist":[{}]}}"#, all.collect::<Vec<_>>().join(",")));
        } else if path.contains("getPlaylist.") {
            let list = lists.iter().find(|l| Some(&l.0) == one("id").as_ref()).unwrap();
            let count = list.3.len();
            return ok(format!(r#","playlist":{{"songCount":{count},"entry":[{}]}}"#, songs(&list.3)));
        } else if path.contains("createPlaylist") {
            let id = format!("new{}", lists.len());
            lists.push((id.clone(), one("name").unwrap(), "me", Vec::new()));
            return ok(format!(r#","playlist":{{"id":"{id}"}}"#));
        } else if path.contains("updatePlaylist") {
            let id = one("playlistId").unwrap();
            if let Some(list) = lists.iter_mut().find(|l| l.0 == id && id != "stubborn") {
                list.1 = one("name").unwrap_or(list.1.clone());
                let gone: Vec<usize> = get("songIndexToRemove").iter().map(|i| i.parse().unwrap()).collect();
                let kept = list.3.iter().enumerate().filter(|(i, _)| !gone.contains(i));
                list.3 = kept.map(|(_, t)| t.clone()).chain(get("songIdToAdd")).collect();
            }
        } else if path.contains("deletePlaylist") {
            lists.retain(|l| Some(&l.0) != one("id").as_ref());
        }
        ok(String::new())
    });
    (url, lists, log)
}

fn list(
    id: &str,
    name: &str,
    owner: &'static str,
    tracks: &str,
) -> (String, String, &'static str, Vec<String>) {
    (id.into(), name.into(), owner, tracks.split_whitespace().map(Into::into).collect())
}

/// Name and tracks.
fn on_server(lists: &Lists) -> Vec<(String, String)> {
    lists.lock().unwrap().iter().map(|l| (l.1.clone(), l.3.join(" "))).collect()
}

fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
    all.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

/// The same in Kokum.
fn in_kokum(library: &Library) -> Vec<(String, String)> {
    let playlists = library.db().playlists().unwrap();
    playlists
        .into_iter()
        .map(|p| {
            let tracks = titles(library, TrackQuery::Playlist(p.id));
            assert_eq!(p.track_count as usize, tracks.len());
            (p.name, tracks.join(" "))
        })
        .collect()
}

fn add_server(library: &Library, url: &str) -> i64 {
    let login = settings(&[("url", url), ("username", "me"), ("password", "sesame")]);
    let id = library.add_source("navidrome", url, &login).unwrap();
    sync(library, id).unwrap();
    id
}

fn track_id(library: &Library, title: &str) -> i64 {
    let tracks = library.db().tracks(&TrackQuery::All, None).unwrap();
    tracks.iter().find(|t| t.title == title).unwrap().id
}

#[test]
fn a_playlist_has_tracks_of_every_source_and_servers_get_their_own() {
    let (url1, lists1, _) = playlist_server("1");
    let (url2, lists2, log2) = playlist_server("2");
    let dir = tempfile::tempdir().unwrap();
    write_wav(&dir.path().join("x.wav"), "file", "Ann");
    let (library, _) = library();
    let (one, two) = (add_server(&library, &url1), add_server(&library, &url2));
    let folder =
        library.add_source("local-folder", "", &settings(&[("path", dir.path().to_str().unwrap())])).unwrap();
    sync(&library, folder).unwrap();
    let t = |title: &str| track_id(&library, title);

    // An empty one is nobody's business but Kokum's.
    let mix = library.db().create_playlist("Mix", &[]).unwrap();
    library.sync_playlists(one).unwrap();
    assert!(on_server(&lists1).is_empty());

    let tracks = [t("1a"), t("2a"), t("file"), t("1b"), t("2b")];
    assert_eq!(library.db().add_to_playlist(mix, &tracks).unwrap(), 5);
    assert_eq!(library.db().add_to_playlist(mix, &tracks[..2]).unwrap(), 0);
    assert_eq!(library.db().playlist_sources(mix).unwrap(), [one, two, folder]);
    // Each source on its own.
    library.sync_playlists(one).unwrap();
    assert_eq!(on_server(&lists1), pairs(&[("Mix", "1a 1b")]));
    assert!(on_server(&lists2).is_empty());
    library.sync_playlists(two).unwrap();
    library.sync_playlists(folder).unwrap();
    assert_eq!(on_server(&lists2), pairs(&[("Mix", "2a 2b")]));

    // Nothing changed: nothing is written.
    log2.lock().unwrap().clear();
    library.sync_playlists(two).unwrap();
    assert!(log2.lock().unwrap().iter().all(|l| l.contains("getPlaylist")));

    // Changes on both sides, at the same time.
    lists1.lock().unwrap()[0].3 = ["1b", "1c"].map(String::from).to_vec();
    let (added, removed) = (t("1d"), t("2a"));
    library.db().add_to_playlist(mix, &[added]).unwrap();
    library.db().remove_from_playlist(mix, &[removed]).unwrap();
    library.db().rename_playlist(mix, "Road").unwrap();
    for id in [one, two] {
        library.sync_playlists(id).unwrap();
    }
    assert_eq!(on_server(&lists1), pairs(&[("Road", "1b 1c 1d")]));
    assert_eq!(on_server(&lists2), pairs(&[("Road", "2b")]));
    assert_eq!(in_kokum(&library), pairs(&[("Road", "file 1b 1c 2b 1d")]));

    // A new name on one server reaches the other.
    lists2.lock().unwrap()[0].1 = "Sea".into();
    library.sync_playlists(two).unwrap();
    library.sync_playlists(one).unwrap();
    assert_eq!(on_server(&lists1)[0].0, "Sea");

    // Deleted on one server: only its tracks go, and it isn't made again.
    lists1.lock().unwrap().clear();
    library.sync_playlists(one).unwrap();
    library.sync_playlists(one).unwrap();
    assert!(on_server(&lists1).is_empty());
    assert_eq!(in_kokum(&library), pairs(&[("Sea", "file 2b")]));

    // Removed in Kokum.
    let servers = library.playlist_servers(mix).unwrap();
    assert_eq!((servers.told, servers.others), (vec![url2], vec![]));
    library.remove_playlist(mix).unwrap();
    library.sync_playlists(two).unwrap();
    assert!(on_server(&lists2).is_empty() && playlist_names(&library).is_empty());
    assert_eq!(library.db().hidden_playlists().unwrap(), 0);
}

#[test]
fn a_source_chooses_how_its_playlists_sync() {
    let (url, lists, log) = playlist_server("");
    *lists.lock().unwrap() = vec![
        list("p1", "Mix", "me", "a b"),
        list("p2", "Theirs", "you", "c"),
        list("stubborn", "Smart", "me", "d"),
    ];
    let (library, _) = library();
    let id = add_server(&library, &url);
    assert_eq!(in_kokum(&library), pairs(&[("Mix", "a b"), ("Theirs", "c"), ("Smart", "d")]));
    let ids: Vec<_> = library.db().playlists().unwrap().iter().map(|p| p.id).collect();
    let e = track_id(&library, "e");
    let wrote = || {
        let mut log = log.lock().unwrap();
        let writes =
            log.iter().filter(|l| ["update", "create", "delete"].iter().any(|w| l.contains(w))).count();
        log.clear();
        writes
    };

    // Only from the server: what changes here stays here, and what changes there still arrives.
    library.db().set_playlist_sync(id, PlaylistSync::FromServer).unwrap();
    library.db().add_to_playlist(ids[0], &[e]).unwrap();
    library.db().create_playlist("Mine", &[e]).unwrap();
    lists.lock().unwrap()[0].3.push("f".into());
    library.sync_playlists(id).unwrap();
    library.sync_playlists(id).unwrap();
    assert_eq!(in_kokum(&library)[0].1, "a b f e");
    assert_eq!(wrote(), 0);
    // Removing hides it, also from later syncs, until it is brought back.
    library.remove_playlist(ids[1]).unwrap();
    library.sync_playlists(id).unwrap();
    assert_eq!((playlist_names(&library).len(), library.db().hidden_playlists().unwrap()), (3, 1));
    library.db().show_hidden_playlists().unwrap();
    assert_eq!(in_kokum(&library)[3], ("Theirs".into(), "c".into()));

    assert_eq!(wrote(), 0);
    library.db().set_playlist_sync(id, PlaylistSync::Off).unwrap();
    library.sync_playlists(id).unwrap();
    assert!(log.lock().unwrap().is_empty());

    // Both ways: somebody else's isn't touched, and one that can't change doesn't stop the others.
    library.db().set_playlist_sync(id, PlaylistSync::Both).unwrap();
    let theirs = library.db().playlists().unwrap()[3].id;
    for playlist in [theirs, ids[2]] {
        library.db().add_to_playlist(playlist, &[e]).unwrap();
    }
    let error = library.sync_playlists(id).unwrap_err().to_string();
    assert!(error.contains("Smart") && error.contains("keep"), "{error}");
    assert!(library.db().sources().unwrap()[0].playlists_error.as_ref().unwrap().contains("Smart"));
    let expected = [("Mix", "a b f e"), ("Theirs", "c"), ("Smart", "d"), ("Mine", "e")];
    assert_eq!(on_server(&lists), pairs(&expected));
    // The change isn't forgotten here.
    assert_eq!(in_kokum(&library)[1].1, "d e");

    // Tracks that the library misses for a while stay in the playlist and on the server.
    let scan = library.db().begin_scan(id).unwrap();
    library.db().remove_unseen(id, scan).unwrap();
    let _ = library.sync_playlists(id);
    assert_eq!(on_server(&lists), pairs(&expected));
    assert_eq!(in_kokum(&library)[0].1, "");
    sync(&library, id).unwrap();
    assert_eq!(in_kokum(&library)[0].1, "a b f e");

    // A playlist with nothing else goes with its source.
    library.db().create_playlist("Empty", &[]).unwrap();
    library.remove_source(id).unwrap();
    assert_eq!(playlist_names(&library), ["Empty"]);
}

#[test]
fn a_new_order_reaches_each_server() {
    let (url1, lists1, log1) = playlist_server("1");
    let (url2, lists2, _) = playlist_server("2");
    let (library, _) = library();
    let (one, two) = (add_server(&library, &url1), add_server(&library, &url2));
    let tracks = ["1a", "2a", "1b", "2b", "1c"].map(|title| track_id(&library, title));
    let mix = library.db().create_playlist("Mix", &tracks).unwrap();
    let move_row = |title: &str, from, to| {
        let track = track_id(&library, title);
        library.db().move_in_playlist(mix, &[Move { track, from, to }]).unwrap()
    };
    let sync_both = || [one, two].map(|id| library.sync_playlists(id).unwrap());
    sync_both();

    // The last one to the top.
    assert!(move_row("1c", 4, 0));
    assert_eq!(in_kokum(&library)[0].1, "1c 1a 2a 1b 2b");
    // Somebody took that row already, and rows that don't exist.
    assert!(!move_row("1c", 4, 0));
    assert!(!move_row("2b", 4, 5));
    sync_both();
    assert_eq!(on_server(&lists1), pairs(&[("Mix", "1c 1a 1b")]));
    assert_eq!(on_server(&lists2), pairs(&[("Mix", "2a 2b")]));

    // One server's order is the same when its track passes another's: nothing is written.
    log1.lock().unwrap().clear();
    assert!(move_row("1b", 3, 2));
    sync_both();
    assert_eq!(in_kokum(&library)[0].1, "1c 1a 1b 2a 2b");
    assert!(log1.lock().unwrap().iter().all(|l| l.contains("getPlaylist")));

    // Sorted here while a track was added there.
    lists1.lock().unwrap()[0].3.push("1d".into());
    assert!(move_row("1b", 2, 0));
    sync_both();
    assert_eq!(in_kokum(&library)[0].1, "1b 1c 1a 2a 2b 1d");
    assert_eq!(on_server(&lists1), pairs(&[("Mix", "1b 1c 1a 1d")]));

    // Removing leaves a gap in the places, and rows still are what is shown.
    let removed = track_id(&library, "1c");
    library.db().remove_from_playlist(mix, &[removed]).unwrap();
    assert!(move_row("2b", 3, 1));
    assert_eq!(in_kokum(&library)[0].1, "1b 2b 1a 2a 1d");

    // Several at once: all of them, or none.
    let rows = [("2b", 1), ("1d", 4)].map(|(title, row)| (row, track_id(&library, title)));
    let up = moves::moves(&rows, 0);
    assert!(library.db().move_in_playlist(mix, &up).unwrap());
    assert_eq!(in_kokum(&library)[0].1, "2b 1d 1b 1a 2a");
    let first_fits = [Move { track: rows[0].1, from: 0, to: 4 }, Move { track: rows[1].1, from: 3, to: 0 }];
    assert!(!library.db().move_in_playlist(mix, &first_fits).unwrap());
    assert_eq!(in_kokum(&library)[0].1, "2b 1d 1b 1a 2a");
    library.db().remove_from_playlist(mix, &rows.map(|(_, track)| track)).unwrap();
    assert_eq!(in_kokum(&library)[0].1, "1b 1a 2a");
}

#[test]
fn several_favorites_at_once() {
    let (url1, _, log1) = playlist_server("1");
    let (url2, _, log2) = playlist_server("2");
    let (library, _) = library();
    add_server(&library, &url1);
    add_server(&library, &url2);
    let tracks = |titles: &[&str]| {
        let ids = titles.iter().map(|title| track_id(&library, title)).collect::<Vec<_>>();
        ids.into_iter().map(|id| library.db().track(id).unwrap()).collect::<Vec<_>>()
    };
    let favorites = || {
        let mut titles = titles(&library, TrackQuery::Favorites);
        titles.sort();
        titles.join(" ")
    };
    for log in [&log1, &log2] {
        log.lock().unwrap().clear();
    }
    let change = library.set_favorites(&tracks(&["1a", "2a", "1b", "2b"]), true);
    assert!(change.error.is_none() && change.changed.len() == 4);
    assert_eq!(favorites(), "1a 1b 2a 2b");
    // Each server was told once, and looked at once.
    for log in [log1, log2] {
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    // One of them doesn't change, although the server says so.
    let change = library.set_favorites(&tracks(&["1c", "1f", "2c"]), true);
    assert!(matches!(change.error, Some(Error::Remote(_))) && change.changed.len() == 2);
    assert_eq!(favorites(), "1a 1b 1c 2a 2b 2c");

    // The server stops at the second one. The first was changed already, and that is shown.
    let change = library.set_favorites(&tracks(&["1b", "1e", "1a"]), false);
    // It isn't a favorite, which was all that was wanted.
    assert_eq!(change.changed.len(), 2);
    assert!(change.error.is_some());
    assert_eq!(favorites(), "1a 1c 2a 2b 2c");
}

#[test]
fn an_edited_server_keeps_its_library() {
    // The same server at two addresses, and another one.
    let (url, lists, log) = playlist_server("x");
    let (moved, moved_lists, moved_log) = playlist_server("x");
    let (other, ..) = playlist_server("y");
    for lists in [&lists, &moved_lists] {
        *lists.lock().unwrap() = vec![list("p", "Mix", "me", "xa xb"), list("q", "Theirs", "you", "xc")];
    }
    let (library, secrets) = library();
    let id = add_server(&library, &url);
    let key = format!("source-{id}-password");
    let edit = |name: &str, url: &str, user: &str, password: &str| {
        library.edit_source(id, name, &settings(&[("url", url), ("username", user), ("password", password)]))
    };
    let now = || {
        let source = library.db().sources().unwrap().remove(0);
        let password = secrets.get(&key).unwrap().unwrap();
        (source.name, source.settings["url"].clone(), source.settings["username"].clone(), password)
    };
    let state = |name: &str, url: &str, password: &str| {
        (name.to_string(), url.to_string(), "me".to_string(), password.to_string())
    };

    // Only a new name: the server isn't asked.
    log.lock().unwrap().clear();
    assert!(!edit(" Home ", &url, "me", "").unwrap());
    assert!(log.lock().unwrap().is_empty());
    assert_eq!(now(), state("Home", &url, "sesame"));

    // Nothing is saved when it doesn't work, or isn't this library.
    assert!(matches!(edit("A", &url, "nobody", "new"), Err(Error::Auth(_))));
    assert!(matches!(edit("A", "http://127.0.0.1:1", "me", "new"), Err(Error::Offline(_))));
    assert!(edit("A", &other, "me", "new").unwrap_err().to_string().contains("tracks"));
    // To another user, "Mix" is somebody else's playlist or none at all.
    lists.lock().unwrap().remove(0);
    assert!(edit("A", &url, "you", "new").unwrap_err().to_string().contains("playlists"));
    lists.lock().unwrap().insert(0, list("p", "Mix", "me", "xa xb"));
    assert!(matches!(edit("A", "", "me", ""), Err(Error::Settings(_))));
    assert!(matches!(library.edit_source(99, "A", &Settings::new()), Err(Error::NotFound(_))));
    assert_eq!(now(), state("Home", &url, "sesame"));

    // The new address, with the old password, then with a new one.
    assert!(edit("Home", &moved, "me", "").unwrap());
    assert_eq!(now(), state("Home", &moved, "sesame"));
    log.lock().unwrap().clear();
    sync(&library, id).unwrap();
    assert!(log.lock().unwrap().is_empty() && !moved_log.lock().unwrap().is_empty());
    assert_eq!(in_kokum(&library), pairs(&[("Mix", "xa xb"), ("Theirs", "xc")]));
    assert!(edit("Home", &moved, "me", "new").unwrap());
    assert_eq!(now(), state("Home", &moved, "new"));

    // Without its password, it has to be entered again. Everything else stays.
    assert_eq!(library.source_without_password().unwrap(), None);
    secrets.delete(&key).unwrap();
    assert_eq!(library.source_without_password().unwrap(), Some(id));
    assert!(edit("Home", &moved, "me", "").unwrap_err().to_string().contains("Password"));
    assert!(edit("Home", &moved, "me", "newer").unwrap());
    assert_eq!(library.source_without_password().unwrap(), None);
    assert_eq!(now(), state("Home", &moved, "newer"));
    assert_eq!(in_kokum(&library), pairs(&[("Mix", "xa xb"), ("Theirs", "xc")]));

    // Without playlist sync, no playlist is in danger.
    library.db().set_playlist_sync(id, PlaylistSync::Off).unwrap();
    moved_lists.lock().unwrap().clear();
    assert!(edit("Home", &moved, "you", "").unwrap());
}

/// With a bar between the lines.
fn lyrics(library: &Library, title: &str) -> Option<String> {
    let id = track_id(library, title);
    let track = library.db().track(id).unwrap();
    let line = |l: LyricsLine| l.ms.map_or(String::new(), |ms| format!("{ms} ")) + &l.text;
    library
        .lyrics(&track)
        .unwrap()
        .map(|lyrics| lyrics.lines.into_iter().map(line).collect::<Vec<_>>().join("|"))
}

#[test]
fn lyrics_offsets_belong_to_one_track() {
    let dir = tempfile::tempdir().unwrap();
    for title in ["One", "Two"] {
        write_wav(&dir.path().join(format!("{title}.wav")), title, "Ann");
    }
    let (library, _) = library();
    let folder = settings(&[("path", dir.path().to_str().unwrap())]);
    let source = library.add_source("local-folder", "Music", &folder).unwrap();
    library.sync(source, &mut |_| {}).unwrap();
    let (one, two) = (track_id(&library, "One"), track_id(&library, "Two"));
    let span = Span { first: 1000, last: 90_000 };
    let offsets = || [one, two].map(|id| library.db().lyrics_offset(id, span).unwrap());
    assert_eq!(offsets(), [0, 0]);
    library.db().set_lyrics_offset(one, 500, span).unwrap();
    library.db().set_lyrics_offset(one, -1500, span).unwrap();
    assert_eq!(offsets(), [-1500, 0]);
    // A sync leaves it alone.
    library.sync(source, &mut |_| {}).unwrap();
    assert_eq!(offsets(), [-1500, 0]);
    library.db().set_lyrics_offset(two, 500, span).unwrap();

    let file = dir.path().join("offsets.json");
    lyrics::export(&library.db().lyrics_offsets().unwrap(), &file).unwrap();
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!((&file["format"], &file["version"]), (&"kokum-lyrics-offsets".into(), &1.into()));
    let first = &file["offsets"][0];
    assert_eq!((&first["title"], &first["id"]), (&"One".into(), &"One.wav".into()));
    assert_eq!(first["path"].as_str().map(Path::new), Some(dir.path().join("One.wav").as_path()));
    assert_eq!(
        [&first["offset_ms"], &first["first_line_ms"], &first["last_line_ms"]],
        [-1500, 1000, 90_000].map(serde_json::Value::from).each_ref()
    );
    assert_eq!(file["offsets"].as_array().unwrap().len(), 2);

    library.db().set_lyrics_offset(one, 0, span).unwrap();
    assert_eq!(offsets(), [0, 500]);
    // The lyrics were corrected at their source: the offset is gone, also for the old ones.
    let corrected = Span { first: 1500, last: 90_500 };
    assert_eq!(library.db().lyrics_offset(two, corrected).unwrap(), 0);
    assert_eq!(offsets(), [0, 0]);
    assert!(library.db().lyrics_offsets().unwrap().is_empty());
}

/// Offsets from the days when only they were kept.
#[test]
fn lyrics_offsets_without_times_get_them() {
    let dir = tempfile::tempdir().unwrap();
    write_wav(&dir.path().join("One.wav"), "One", "Ann");
    let path = dir.path().join("library.db");
    let open = || {
        Library::new(
            Db::open(&path).unwrap(),
            ProviderRegistry::with_builtin(),
            Arc::new(MemorySecrets::default()),
        )
    };
    let library = open();
    let folder = settings(&[("path", dir.path().to_str().unwrap())]);
    let source = library.add_source("local-folder", "Music", &folder).unwrap();
    library.sync(source, &mut |_| {}).unwrap();
    let one = track_id(&library, "One");
    library.db().set_lyrics_offset(one, 2000, Span { first: 0, last: 0 }).unwrap();
    drop(library);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "ALTER TABLE lyrics_offsets DROP COLUMN first_ms; ALTER TABLE lyrics_offsets DROP COLUMN last_ms;
         PRAGMA user_version = 11;",
    )
    .unwrap();
    drop(old);
    let library = open();
    assert_eq!(library.db().lyrics_offsets().unwrap()[0].first_line_ms, None);
    // Whatever is shown first is what it was made for.
    let span = Span { first: 1000, last: 90_000 };
    assert_eq!(library.db().lyrics_offset(one, span).unwrap(), 2000);
    assert_eq!(library.db().lyrics_offsets().unwrap()[0].last_line_ms, Some(90_000));
    assert_eq!(library.db().lyrics_offset(one, Span { last: 1, ..span }).unwrap(), 0);
}

#[test]
fn lyrics_of_files_come_from_beside_them_or_from_their_tags() {
    use lofty::config::WriteOptions;
    use lofty::tag::{ItemKey, Tag, TagExt, TagType};
    let dir = tempfile::tempdir().unwrap();
    for title in ["Both", "Tag", "None"] {
        write_wav(&dir.path().join(format!("{title}.wav")), title, "Ann");
    }
    for title in ["Both", "Tag"] {
        let path = dir.path().join(format!("{title}.wav"));
        let mut tag = Tag::new(TagType::Id3v2);
        tag.insert_text(ItemKey::TrackTitle, title.into());
        tag.insert_text(ItemKey::UnsyncLyrics, "[00:01.00]From\n[00:02.00]the tag".into());
        tag.save_to_path(&path, WriteOptions::default()).unwrap();
    }
    // Not all of it is Unicode.
    std::fs::write(dir.path().join("Both.lrc"), b"[00:03.00]Beside\n[00:04.00]caf\xe9").unwrap();
    let (library, _) = library();
    let id =
        library.add_source("local-folder", "", &settings(&[("path", dir.path().to_str().unwrap())])).unwrap();
    sync(&library, id).unwrap();
    assert_eq!(lyrics(&library, "Both").unwrap(), "3000 Beside|4000 caf\u{fffd}");
    assert_eq!(lyrics(&library, "Tag").unwrap(), "1000 From|2000 the tag");
    assert_eq!(lyrics(&library, "None"), None);
}

#[test]
fn lyrics_of_servers() {
    // Newer Subsonic servers.
    let (url, log) = serve(|r| {
        let ok = |body: &str| {
            let reply = format!(r#"{{"subsonic-response":{{"status":"ok"{body}}}}}"#);
            (200, "application/json", reply)
        };
        match &r.line {
            l if l.contains("search3") => ok(
                r#","searchResult3":{"song":[{"id":"a","title":"A"},{"id":"b","title":"B"},{"id":"c","title":"C"}]}"#,
            ),
            l if l.contains("getLyricsBySongId") && l.contains("id=a") => ok(
                r#","lyricsList":{"structuredLyrics":[{"lang":"und","synced":false,"line":[{"value":"plain"}]},
                   {"lang":"eng","synced":true,"offset":-100,"line":[{"start":0,"value":"One"},{"start":2000,"value":"Two"}]}]}"#,
            ),
            l if l.contains("getLyricsBySongId") && l.contains("id=b") => ok(
                r#","lyricsList":{"structuredLyrics":[{"synced":false,"line":[{"value":"One"},{"value":"Two"}]}]}"#,
            ),
            l if l.contains("getLyricsBySongId") => ok(r#","lyricsList":{}"#),
            _ => ok(""),
        }
    });
    let (new, _) = library();
    let login = settings(&[("url", &url), ("username", "me"), ("password", "x")]);
    sync(&new, new.add_source("navidrome", "", &login).unwrap()).unwrap();
    assert_eq!(lyrics(&new, "A").unwrap(), "100 One|2100 Two");
    assert_eq!(lyrics(&new, "B").unwrap(), "One|Two");
    assert_eq!(lyrics(&new, "C"), None);
    assert!(!log.lock().unwrap().iter().any(|l| l.contains("getLyrics.")));

    // Older ones, which don't know the first question or answer it in their own way.
    for (status, body) in [
        (404, ""),
        (200, r#"{"subsonic-response":{"status":"failed","error":{"code":0,"message":"Unknown"}}}"#),
        (200, r#"{"subsonic-response":{"status":"ok"}}"#),
    ] {
        let (url, _) = serve(move |r| {
            let ok = |body: &str| {
                let reply = format!(r#"{{"subsonic-response":{{"status":"ok"{body}}}}}"#);
                (200, "application/json", reply)
            };
            match &r.line {
                l if l.contains("getLyricsBySongId") => (status, "application/json", body.into()),
                l if l.contains("getLyrics.") && l.contains("artist=Ann%20B&title=Old") => {
                    ok(r#","lyrics":{"artist":"Ann B","title":"Old","value":"One\nTwo"}"#)
                }
                l if l.contains("getLyrics.") => ok(r#","lyrics":{}"#),
                l if l.contains("search3") => ok(
                    r#","searchResult3":{"song":[{"id":"o","title":"Old","artist":"Ann B"},{"id":"n","title":"Nothing"}]}"#,
                ),
                _ => ok(""),
            }
        });
        let (library, _) = library();
        let login = settings(&[("url", &url), ("username", "me"), ("password", "x")]);
        sync(&library, library.add_source("navidrome", "", &login).unwrap()).unwrap();
        assert_eq!(lyrics(&library, "Old").unwrap(), "One|Two");
        assert_eq!(lyrics(&library, "Nothing"), None);
    }
}

#[test]
fn a_moved_folder_keeps_favorites_and_playlists() {
    let dir = tempfile::tempdir().unwrap();
    let (old, new) = (dir.path().join("old"), dir.path().join("new"));
    write_wav(&old.join("a/one.wav"), "One", "Ann");
    let (library, _) = library();
    let folder = |path: &Path| settings(&[("path", path.to_str().unwrap())]);
    let id = library.add_source("local-folder", "", &folder(&old)).unwrap();
    sync(&library, id).unwrap();
    let track = library.db().tracks(&TrackQuery::All, None).unwrap().remove(0);
    set_favorite(&library, &track, true).unwrap();
    library.db().create_playlist("Mix", &[track.id]).unwrap();

    std::fs::rename(&old, &new).unwrap();
    // The files are in there, but in other places.
    assert!(library.edit_source(id, "", &folder(&new.join("a"))).is_err());
    assert!(library.edit_source(id, "", &folder(dir.path())).is_err());
    assert!(library.edit_source(id, "", &folder(&new)).unwrap());
    assert_eq!(sync(&library, id).unwrap(), SyncReport { found: 1, changed: 0, removed: 0, complete: true });
    assert_eq!(titles(&library, TrackQuery::Favorites), ["One"]);
    assert_eq!(in_kokum(&library), pairs(&[("Mix", "One")]));
    assert!(Path::new(&library.stream(&track).unwrap().location).starts_with(&new));
}

/// A keychain that is locked from the nth change on, and lets one more through after a failure.
struct Failing(MemorySecrets, Mutex<Option<u32>>);

impl SecretStore for Failing {
    fn get(&self, key: &str) -> Result<Option<String>> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        let mut left = self.1.lock().unwrap();
        match *left {
            Some(0) => {
                *left = None;
                return Err(Error::Secrets("locked".into()));
            }
            Some(n) => *left = Some(n - 1),
            None => {}
        }
        self.0.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<()> {
        self.0.delete(key)
    }
}

#[test]
fn a_keychain_that_fails_halfway_changes_nothing() {
    const SECRET: Field =
        Field { key: "a", label: "A", placeholder: "", kind: FieldKind::Secret, required: false };
    const FIELDS: &[Field] = &[SECRET, Field { key: "b", ..SECRET }, Field { key: "c", ..SECRET }];
    let mut registry = ProviderRegistry::default();
    registry.register(ProviderDescriptor {
        kind: "custom",
        name: "Custom",
        description: "",
        note: "",
        playlists: PlaylistSync::Off,
        remote: true,
        fields: FIELDS,
        build: Arc::new(|_| Ok(Arc::new(Custom(Mutex::default())))),
    });
    let secrets = Arc::new(Failing(MemorySecrets::default(), Mutex::default()));
    let library = Library::new(Db::in_memory().unwrap(), registry, secrets.clone());
    let id = library.add_source("custom", "Old", &settings(&[("a", "1"), ("b", "2")])).unwrap();
    let saved = || ["a", "b", "c"].map(|k| secrets.get(&format!("source-{id}-{k}")).unwrap());
    let before = saved();

    let new = settings(&[("a", "5"), ("b", "6"), ("c", "7")]);
    for fails_at in 0..3 {
        *secrets.1.lock().unwrap() = Some(fails_at);
        assert!(matches!(library.edit_source(id, "New", &new), Err(Error::Secrets(_))));
        assert_eq!((saved(), library.db().sources().unwrap()[0].name.as_str()), (before.clone(), "Old"));
    }
    assert!(library.edit_source(id, "New", &new).unwrap());
    assert_eq!(saved(), ["5", "6", "7"].map(|v| Some(v.to_string())));
    // An empty one stays.
    assert!(library.edit_source(id, "New", &settings(&[("a", ""), ("b", "8")])).unwrap());
    assert_eq!(saved(), ["5", "8", "7"].map(|v| Some(v.to_string())));
}

#[test]
fn long_playlists_change_in_parts() {
    let (url, lists, _) = playlist_server("");
    let all: Vec<String> = (0..230).map(|i| format!("t{i}")).collect();
    *lists.lock().unwrap() = vec![("p".into(), "Long".into(), "me", all.clone())];
    let (library, _) = library();
    let id = add_server(&library, &url);
    let items: Vec<_> = all
        .iter()
        .map(|t| {
            ScanItem::Track(Box::new(Track { remote_id: t.clone(), title: t.clone(), ..Track::default() }))
        })
        .collect();
    library.db().store(id, 1, &items).unwrap();
    let playlist = library.db().playlists().unwrap()[0].id;
    for i in (0..230).filter(|i| i % 2 == 0) {
        let track = track_id(&library, &format!("t{i}"));
        library.db().remove_from_playlist(playlist, &[track]).unwrap();
    }
    let a = track_id(&library, "a");
    library.db().add_to_playlist(playlist, &[a]).unwrap();
    library.sync_playlists(id).unwrap();
    let odd = (0..230).filter(|i| i % 2 == 1).map(|i| format!("t{i}"));
    assert_eq!(lists.lock().unwrap()[0].3, odd.chain(["a".to_string()]).collect::<Vec<_>>());
}

/// Takes a library back to the tables of version 5.
const VERSION_5: &str = "DROP TABLE lyrics_offsets; DROP TABLE offline_wants; DROP TABLE offline_files; DROP TABLE smart_playlists;
    DROP TABLE plays;
    ALTER TABLE tracks DROP COLUMN genres; ALTER TABLE tracks DROP COLUMN moods;
    ALTER TABLE tracks DROP COLUMN language; ALTER TABLE tracks DROP COLUMN isrc;
    ALTER TABLE tracks DROP COLUMN tempo; ALTER TABLE tracks DROP COLUMN gain;
    ALTER TABLE tracks DROP COLUMN released;
    DROP TABLE playlist_versions; DROP TABLE playlist_entries; DROP TABLE playlists;
         ALTER TABLE sources DROP COLUMN playlist_sync;
         ALTER TABLE sources DROP COLUMN playlists_synced_at;
         ALTER TABLE sources DROP COLUMN playlists_error;
         CREATE TABLE playlists (id INTEGER PRIMARY KEY AUTOINCREMENT,
             source_id INTEGER REFERENCES sources(id) ON DELETE CASCADE, remote_id TEXT, name TEXT NOT NULL,
             own_name TEXT, hidden INTEGER NOT NULL DEFAULT 0, picture INTEGER, UNIQUE (source_id, remote_id));
         CREATE TABLE playlist_tracks (playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
             position INTEGER NOT NULL, track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
             PRIMARY KEY (playlist_id, position)) WITHOUT ROWID;";

#[test]
fn playlists_of_older_versions_become_masters() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    Db::open(&path).unwrap();
    // As version 5 left it.
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        &(VERSION_5.to_owned()
            + "INSERT INTO sources (id, kind, name, settings) VALUES (4, 'navidrome', 'S', '{}');
         INSERT INTO tracks (id, source_id, remote_id, title, artist, album, album_artist, genre, duration_ms,
             added_at, scan) VALUES (1, 4, 'r1', 'One', '', '', '', '', 1, 1, 1),
             (2, 4, 'r2', 'Two', '', '', '', '', 1, 1, 1);
         INSERT INTO pictures VALUES (7, x'70'), (8, x'71');
         INSERT INTO playlists VALUES (1, 4, 'a', 'Mix', 'Road', 0, 7), (2, 4, 'b', 'Gone', NULL, 1, 8),
             (3, NULL, NULL, 'Mine', NULL, 0, NULL);
         INSERT INTO playlist_tracks VALUES (1, 0, 2), (1, 1, 1), (2, 0, 1), (3, 0, 1);
         PRAGMA user_version = 5;"),
    )
    .unwrap();
    drop(old);
    let mut db = Db::open(&path).unwrap();
    let shown = |db: &Db, id| {
        let tracks = db.tracks(&TrackQuery::Playlist(id), None).unwrap();
        tracks.into_iter().map(|t| t.title).collect::<Vec<_>>()
    };
    let all = db.playlists().unwrap();
    assert_eq!(all.iter().map(|p| (p.id, p.name.as_str())).collect::<Vec<_>>(), [(1, "Road"), (3, "Mine")]);
    assert_eq!((shown(&db, 1), shown(&db, 3)), (vec!["Two".into(), "One".into()], vec!["One".into()]));
    assert_eq!(db.picture("7").unwrap().as_deref(), Some(&b"p"[..]));
    assert_eq!(db.picture("8").unwrap(), None);
    assert_eq!(db.playlist_versions(1).unwrap(), [(4, false)]);
    assert_eq!(db.hidden_playlists().unwrap(), 1);
    db.show_hidden_playlists().unwrap();
    assert_eq!(db.playlists().unwrap()[2].name, "Gone");
    // Pictures still go with what they belong to.
    db.remove_playlist(1, &[]).unwrap();
    assert_eq!(db.picture("7").unwrap(), None);
}

#[test]
fn recent_albums_come_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let (library, _) = library();
    write_wav(&dir.path().join("a.wav"), "One", "Ann");
    let id =
        library.add_source("local-folder", "", &settings(&[("path", dir.path().to_str().unwrap())])).unwrap();
    sync(&library, id).unwrap();
    let mut db = library.db();
    let track = |n: i64, album: &str, added_at| {
        ScanItem::Track(Box::new(Track {
            remote_id: n.to_string(),
            title: format!("T{n}"),
            album: album.into(),
            added_at,
            ..Track::default()
        }))
    };
    let items = [track(1, "Old", 5), track(2, "New", 1), track(3, "New", 9), track(4, "Older", 2)];
    let scan = db.begin_scan(id).unwrap();
    db.store(id, scan, &items).unwrap();
    db.remove_unseen(id, scan).unwrap();
    let albums = db.recent_albums(2).unwrap();
    let names: Vec<_> =
        albums.iter().map(|a| (a.name.as_str(), a.sample.title.as_str(), a.track_count)).collect();
    assert_eq!(names, [("New", "T3", 2), ("Old", "T1", 1)]);
    let all: Vec<_> = db.groups(GroupBy::Album).unwrap().into_iter().map(|a| a.name).collect();
    assert_eq!(all, ["New", "Old", "Older"]);
}

/// Name, tracks and albums.
fn artists(db: &Db) -> Vec<(String, u32, u32)> {
    let artists = db.groups(GroupBy::Artist).unwrap();
    artists.into_iter().map(|a| (a.name, a.track_count, a.album_count)).collect()
}

fn names(groups: Vec<Group>) -> Vec<String> {
    groups.into_iter().map(|g| g.name).collect()
}

#[test]
fn artists_are_single_and_spellings_merge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let mut db = Db::open(&path).unwrap();
    let id = db.add_source("folder", "Music", &Settings::new()).unwrap();
    let track = |n: usize, artist: &str, album: &str, album_artist: &str| {
        ScanItem::Track(Box::new(Track {
            remote_id: n.to_string(),
            title: format!("T{n}"),
            artist: artist.into(),
            album: album.into(),
            album_artist: album_artist.into(),
            version: Some("1".into()),
            ..Track::default()
        }))
    };
    let items = [
        track(0, "A. R. Rahman • Sonu Nigam", "Film", "A.R. Rahman • Other One"),
        track(1, "A.R. Rahman", "Film", "A.R. Rahman • Other One"),
        track(2, "A.R. Rahman • Shreya Ghosal", "Solo", "A.R. Rahman"),
        track(3, "Shreya Ghoshal", "Songs", "Shreya Ghoshal"),
    ];
    let scan = db.begin_scan(id).unwrap();
    db.store(id, scan, &items).unwrap();
    db.update_artists().unwrap();
    let list = |db: &Db| -> Vec<String> {
        artists(db).into_iter().map(|(name, tracks, albums)| format!("{name} {tracks}/{albums}")).collect()
    };
    let all =
        ["A.R. Rahman 3/2", "Other One 0/1", "Shreya Ghosal 1/1", "Shreya Ghoshal 1/1", "Sonu Nigam 1/1"];
    assert_eq!(list(&db), all);

    // Its tracks are those that credit it, its albums are whole.
    let key = |db: &Db, name: &str| db.artist_named(name).unwrap().unwrap().key;
    let tracks = |db: &Db, name: &str| {
        let tracks = db.tracks(&TrackQuery::Artist(key(db, name)), None).unwrap();
        tracks.into_iter().map(|t| t.title).collect::<Vec<_>>()
    };
    assert_eq!(tracks(&db, "A. R. Rahman"), ["T2", "T0", "T1"]);
    assert!(tracks(&db, "Other One").is_empty());
    let albums = db.artist_albums(&key(&db, "Sonu Nigam")).unwrap();
    assert_eq!((albums.len(), albums[0].name.as_str(), albums[0].track_count), (1, "Film", 2));
    assert_eq!(names(db.artist_albums(&key(&db, "Other One")).unwrap()), ["Film"]);
    // Each track knows its artists in the credit's order, and its album.
    let first = db.tracks(&TrackQuery::Search("T2".into()), None).unwrap().remove(0);
    assert_eq!(first.artists, ["A.R. Rahman", "Shreya Ghosal"]);
    assert_eq!(
        db.tracks(&TrackQuery::Search("T0".into()), None).unwrap()[0].artists,
        ["A.R. Rahman", "Sonu Nigam"]
    );
    let solo = TrackQuery::Album { name: "Solo".into(), artist: "A.R. Rahman".into() };
    assert_eq!(db.album_of(first.id).unwrap(), Some(solo));
    assert_eq!(db.album_of(-1).unwrap(), None);
    let similar =
        db.tracks(&TrackQuery::Similar(db.tracks(&TrackQuery::All, None).unwrap()[0].id), None).unwrap();
    assert_eq!(similar.len(), 2);

    // The user's own decisions.
    let ghosal = key(&db, "Shreya Ghosal");
    assert_eq!(names(db.artist_matches(&ghosal, "", 5).unwrap()), ["Shreya Ghoshal"]);
    assert_eq!(names(db.artist_matches(&ghosal, "nig", 5).unwrap()), ["Sonu Nigam"]);
    db.merge_artist(&ghosal, &key(&db, "Shreya Ghoshal")).unwrap();
    assert_eq!(tracks(&db, "Shreya Ghosal"), ["T2", "T3"]);
    assert_eq!(db.artist_names(&key(&db, "Shreya Ghosal")).unwrap(), ["Shreya Ghosal", "Shreya Ghoshal"]);
    assert_eq!(db.artist_named("Shreya Ghosal").unwrap().unwrap().name, "Shreya Ghoshal");
    db.separate_artist("A. R. Rahman").unwrap();
    assert_eq!(tracks(&db, "A. R. Rahman"), ["T0"]);
    assert_eq!(db.artist_rules().unwrap().len(), 2);

    // They survive another sync, a restart and the settings.
    let scan = db.begin_scan(id).unwrap();
    db.store(id, scan, &items).unwrap();
    db.set_preference(MERGE_ARTISTS, "no").unwrap();
    db.update_artists().unwrap();
    drop(db);
    let mut db = Db::open(&path).unwrap();
    assert_eq!(tracks(&db, "Shreya Ghosal"), ["T2", "T3"]);
    db.remove_artist_rule("Shreya Ghosal").unwrap();
    db.remove_artist_rule("A. R. Rahman").unwrap();
    assert_eq!(artists(&db).len(), 6);
    db.set_preference(SPLIT_ARTISTS, "no").unwrap();
    db.update_artists().unwrap();
    assert_eq!(tracks(&db, "A. R. Rahman • Sonu Nigam"), ["T0"]);
    assert_eq!(artists(&db).len(), 5);
    db.set_preference(MERGE_ARTISTS, "yes").unwrap();
    db.set_preference(SPLIT_ARTISTS, "yes").unwrap();
    db.update_artists().unwrap();
    assert_eq!(list(&db), all);
    drop(db);

    // As version 3 left it.
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(&format!("{VERSION_5} {WITHOUT_ARTISTS} PRAGMA user_version = 3;")).unwrap();
    drop(old);
    let mut db = Db::open(&path).unwrap();
    assert_eq!(list(&db), all);
    // Files are read again.
    assert!(db.known_tracks(id).unwrap().values().all(Option::is_none));

    db.remove_source(id).unwrap();
    db.update_artists().unwrap();
    assert!(artists(&db).is_empty());
}

#[test]
fn credits_keep_their_order() {
    let mut db = Db::in_memory().unwrap();
    let id = db.add_source("folder", "Music", &Settings::new()).unwrap();
    let track = |n: &str, artist: &str| {
        let track = Track { remote_id: n.into(), title: n.into(), artist: artist.into(), ..Track::default() };
        ScanItem::Track(Box::new(track))
    };
    let scan = db.begin_scan(id).unwrap();
    db.store(id, scan, &[track("1", "Arijit Singh"), track("2", "Pritam • Arijit Singh")]).unwrap();
    // Not known before the library was looked through.
    assert!(db.tracks(&TrackQuery::All, None).unwrap()[1].artists.is_empty());
    db.update_artists().unwrap();
    let second = db.tracks(&TrackQuery::All, None).unwrap().remove(1);
    assert_eq!(second.artists, ["Pritam", "Arijit Singh"]);
    assert_eq!(db.album_of(second.id).unwrap(), None);
}

#[test]
fn tracks_are_sorted_both_ways() {
    let (library, _) = library();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let id = library.add_source("local-folder", "", &settings(&[("path", path)])).unwrap();
    let mut db = library.db();
    let track = |title: &str, artist: &str, album: &str, no, year, plays, added_at| {
        ScanItem::Track(Box::new(Track {
            remote_id: title.into(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            track_no: Some(no),
            year,
            play_count: Some(plays),
            added_at,
            ..Track::default()
        }))
    };
    let scan = db.begin_scan(id).unwrap();
    let items = [
        track("a", "Zed", "Low", 2, Some(1977), 5, 30),
        track("B", "zed", "Low", 1, Some(1977), 0, 20),
        track("c", "Abe", "high", 1, None, 5, 10),
        track("D", "", "", 1, Some(2001), 1, 40),
    ];
    db.store(id, scan, &items).unwrap();
    let sorted = |by, descending| {
        let mut tracks = db.tracks(&TrackQuery::All, None).unwrap();
        db.sort_tracks(&mut tracks, by, descending).unwrap();
        tracks.into_iter().map(|t| t.title).collect::<String>()
    };
    let both = |by| (sorted(by, false), sorted(by, true));
    let expect = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(both(TrackSort::Title), expect("aBcD", "DcBa"));
    // An album keeps its own order, and what is unknown stays last.
    assert_eq!(both(TrackSort::Artist), expect("cBaD", "BacD"));
    assert_eq!(both(TrackSort::Album), expect("cBaD", "BacD"));
    assert_eq!(both(TrackSort::Year), expect("BaDc", "DBac"));
    // Equal ones by title.
    assert_eq!(both(TrackSort::Plays), expect("BDac", "acDB"));
    assert_eq!(both(TrackSort::Added), expect("cBaD", "DaBc"));
    // Only some of them.
    let mut found = db.tracks(&TrackQuery::Search("zed".into()), None).unwrap();
    db.sort_tracks(&mut found, TrackSort::Album, false).unwrap();
    assert_eq!(found.iter().map(|t| t.title.as_str()).collect::<String>(), "Ba");

    // A saved queue finds its tracks and stations again.
    let station = db.add_station("FM", "https://fm.example/live").unwrap();
    let again = db.tracks_by_id(&[found[1].id, -station, 999, found[0].id, -999, found[1].id]).unwrap();
    let again: Vec<_> = again.iter().map(|t| t.as_ref().map(|t| t.title.as_str())).collect();
    assert_eq!(again, [Some("a"), Some("FM"), None, Some("B"), None, Some("a")]);
}

#[test]
fn one_search_finds_every_kind() {
    let (library, _) = library();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let id = library.add_source("local-folder", "", &settings(&[("path", path)])).unwrap();
    let mut db = library.db();
    let track = |title: &str, artist: &str, album: &str, plays| {
        ScanItem::Track(Box::new(Track {
            remote_id: title.into(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            play_count: Some(plays),
            ..Track::default()
        }))
    };
    let mut items = vec![
        track("Night Call", "A.R. Rahman", "Road", 1),
        track("Midnight", "A. R. Rahman", "Night Songs", 9),
        track("Last Night", "Nightwish", "Road", 0),
        track("Night Bus", "Ann", "Road", 5),
        track("Sun", "Nightwish", "Day", 3),
    ];
    items.extend((0..12).map(|n| track(&format!("Rain {n:02}"), "Bob", "Weather", 0)));
    let scan = db.begin_scan(id).unwrap();
    db.store(id, scan, &items).unwrap();
    db.update_artists().unwrap();
    db.create_playlist("Good night", &[]).unwrap();
    db.add_station("Tonight FM", "https://fm.example/live").unwrap();
    let find = |typed: &str| -> Vec<String> {
        let line = |found: &Found| match found {
            Found::Artists(found) => format!("artists {:?}", names(found.clone())),
            Found::Albums(found) => format!("albums {:?}", names(found.clone())),
            Found::Playlists(found) => {
                format!("playlists {:?}", found.iter().map(|(p, _)| p.name.as_str()).collect::<Vec<_>>())
            }
            Found::Smart(found) => format!("smart {:?}", found.iter().map(|p| &p.name).collect::<Vec<_>>()),
            Found::Stations(found) => {
                format!("stations {:?}", found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>())
            }
            Found::Tracks(found) => {
                format!("tracks {:?}", found.iter().map(|t| t.title.as_str()).collect::<Vec<_>>())
            }
        };
        db.find(typed).unwrap().iter().map(line).collect()
    };
    // By how well they fit, then by plays; "Sun" is there because of its artist.
    assert_eq!(
        find("night"),
        [
            r#"artists ["Nightwish"]"#,
            r#"albums ["Night Songs"]"#,
            r#"tracks ["Night Bus", "Night Call", "Last Night", "Midnight", "Sun"]"#,
            r#"playlists ["Good night"]"#,
            r#"stations ["Tonight FM"]"#,
        ]
    );
    // The kind with the best one comes first, and other spellings count.
    assert_eq!(find("good"), [r#"playlists ["Good night"]"#]);
    assert!(find("ar rahman")[0].starts_with("artists [\"A"));
    assert_eq!(find("bus")[0], r#"tracks ["Night Bus"]"#);
    // Words of the title and of the artist together.
    assert_eq!(find("wish sun"), Vec::<String>::new());
    assert_eq!(find("nightwish sun"), [r#"tracks ["Sun"]"#]);
    let Found::Tracks(rain) = &db.find("rain").unwrap()[0] else { panic!() };
    assert_eq!((rain.len(), rain[0].title.as_str()), (10, "Rain 00"));
    for nothing in ["", "  ", "xyz", "\"", "%"] {
        assert_eq!(find(nothing), Vec::<String>::new(), "{nothing}");
    }
}

#[test]
fn smart_playlists_are_always_up_to_date() {
    const NOW: i64 = 2_000_000_000;
    let (library, _) = library();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let source = library.add_source("local-folder", "", &settings(&[("path", path)])).unwrap();
    let mut db = library.db();
    let track = |title: &str, genre: &str, year, plays| {
        ScanItem::Track(Box::new(Track {
            remote_id: title.into(),
            title: title.into(),
            artist: if genre == "Jazz" { "Bob" } else { "Ann" }.into(),
            album: format!("{genre} {year}"),
            genre: genre.into(),
            year: Some(year),
            play_count: Some(plays),
            artwork_id: Some(title.into()),
            added_at: NOW,
            ..Track::default()
        }))
    };
    let items = [
        track("a", "Hindi Pop", 1995, 0),
        track("B", "Hindi Pop", 1995, 5),
        track("c", "Hindi Film", 1999, 2),
        track("d", "Jazz", 1997, 9),
    ];
    let scan = db.begin_scan(source).unwrap();
    db.store(source, scan, &items).unwrap();
    db.update_artists().unwrap();
    assert_eq!(db.languages().unwrap(), [("hi".to_owned(), "Hindi".to_owned())]);
    assert!(db.smart_entries(NOW).unwrap().is_empty());

    let nineties = Condition::Number { field: NumberField::Year, from: Some(1990), to: Some(1999) };
    let hindi = Condition::Language { code: "hi".into(), is: true };
    let mut rules = Rules {
        conditions: vec![nineties, hindi],
        sort: SmartSort::Plays,
        descending: true,
        limit: Some(2),
        ..Rules::default()
    };
    let id = db.save_smart_playlist(None, "Old songs", &rules).unwrap();
    let query = TrackQuery::Smart(id);
    let now_in =
        |db: &Db| -> String { db.tracks(&query, None).unwrap().into_iter().map(|t| t.title).collect() };
    // The limit counts after sorting.
    assert_eq!(now_in(&db), "Bc");
    assert_eq!(db.tracks(&query, Some(1)).unwrap().len(), 1);
    let entry = &db.smart_entries(NOW).unwrap()[0];
    assert_eq!((entry.playlist.name.as_str(), entry.track_count, entry.covers.len()), ("Old songs", 2, 2));

    // A play and another rule change it at once.
    let a = db.tracks(&TrackQuery::Search("a".into()), None).unwrap().into_iter().find(|t| t.title == "a");
    for n in 0..7 {
        db.record_play(a.as_ref().unwrap().id, NOW + n).unwrap();
    }
    assert_eq!(now_in(&db), "aB");
    rules.conditions.push(Condition::NeverPlayed);
    rules.limit = None;
    assert_eq!(db.save_smart_playlist(Some(id), "Never", &rules).unwrap(), id);
    assert_eq!((now_in(&db), db.count_smart(&rules, NOW).unwrap()), (String::new(), 0));
    rules = Rules { sort: SmartSort::Played, descending: true, ..Rules::default() };
    assert_eq!(db.smart_tracks(&rules, NOW).unwrap()[0].title, "a");
    rules.sort = SmartSort::Random;
    assert_eq!(db.smart_tracks(&rules, NOW).unwrap().len(), 4);

    db.set_smart_picture(id, Some(b"picture".as_slice())).unwrap();
    let picture = db.smart_playlists().unwrap()[0].picture.unwrap();
    assert_eq!(db.smart_entries(NOW).unwrap()[0].covers.len(), 1);
    assert!(matches!(&db.find("never").unwrap()[0], Found::Smart(found) if found[0].id == id));
    db.remove_smart_playlist(id).unwrap();
    assert!(db.smart_playlists().unwrap().is_empty());
    assert_eq!(db.picture(&picture.to_string()).unwrap(), None);
    assert!(matches!(db.save_smart_playlist(Some(id), "x", &rules), Err(Error::NotFound(_))));
    assert!(matches!(db.tracks(&query, None), Err(Error::NotFound(_))));
}

#[test]
fn rules_of_a_newer_version_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    drop(Db::open(&path).unwrap());
    let other = rusqlite::Connection::open(&path).unwrap();
    let rules = r#"{"version":7,"moon":"full"}"#;
    other.execute("INSERT INTO smart_playlists (name, rules) VALUES ('Later', ?)", [rules]).unwrap();
    let db = Db::open(&path).unwrap();
    let entry = &db.smart_entries(0).unwrap()[0];
    assert_eq!((entry.playlist.rules.as_ref(), entry.track_count), (None, 0));
    assert!(db.tracks(&TrackQuery::Smart(entry.playlist.id), None).unwrap().is_empty());
    let kept: String = other.query_row("SELECT rules FROM smart_playlists", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, rules);
}
