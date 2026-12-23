//! The library and every built-in provider, end to end. Servers are small local mocks.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kokum_core::db::{Db, MERGE_ARTISTS, SPLIT_ARTISTS};
use kokum_core::secrets::{MemorySecrets, SecretStore};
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
    assert_eq!(sync(&library, id).unwrap(), SyncReport { found: 2, removed: 0, complete: true });
    assert_eq!(library.db().sources().unwrap()[0].name, "Local folder");

    let track = library.db().tracks(&TrackQuery::Search("ann on".into()), None).unwrap().remove(0);
    assert_eq!((track.title.as_str(), track.duration_ms), ("One", 1000));
    assert_eq!(library.artwork(&track, 100).unwrap().unwrap(), b"jpeg");
    assert!(library.stream(&track).unwrap().location.ends_with("a/one.wav"));

    // The favorite is local, and a rescan that re-reads the file keeps it.
    library.set_favorite(&track, true).unwrap();
    write_wav(&dir.path().join("a/one.wav"), "One again", "Ann");
    std::fs::remove_file(dir.path().join("a/two.wav")).unwrap();
    assert_eq!(sync(&library, id).unwrap(), SyncReport { found: 1, removed: 1, complete: true });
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
        "duration":245,"created":"2024-02-29T12:30:15Z","coverArt":"c1","starred":"2024-03-01T00:00:00Z","playCount":7,"played":"2024-03-02T00:00:00Z"},
        {"id":2,"title":"Rain","artist":"KODA with Maren","artists":[{"id":"k","name":"KODA"},{"id":"m","name":"Maren"}],"album":"Low","duration":10,"isVideo":false}]"#;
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
        let stream = library.stream(&tide).unwrap().location;
        assert!(
            stream.contains("/rest/stream.view?")
                && stream.contains("id=s1")
                && stream.contains("format=raw")
        );

        assert_eq!(artists(&library.db()), [("KODA".into(), 1, 1), ("Maren".into(), 2, 2)]);

        let playlist = library.db().playlists().unwrap().remove(0);
        assert_eq!((playlist.name.as_str(), playlist.track_count), ("Mix", 2));
        assert_eq!(titles(&library, TrackQuery::Playlist(playlist.id)), ["Rain", "Tide"]);

        // The server's plays count here too.
        assert_eq!(tide.play_count, 7);
        assert_eq!(titles(&library, TrackQuery::MostPlayed), ["Tide"]);

        assert_eq!(library.refresh_favorites(id).unwrap().len(), 2);
        assert_eq!(titles(&library, TrackQuery::Favorites), ["Rain"]);
        assert!(library.refresh_favorites(id).unwrap().is_empty());

        // This server ignores changes, which must not go unnoticed.
        assert!(matches!(library.set_favorite(&tide, true), Err(Error::Remote(_))));
        assert_eq!(titles(&library, TrackQuery::Favorites), ["Rain"]);
        library.set_favorite(&tide, false).unwrap();
        library.report_playback(&tide, PlaybackReport::Played).unwrap();
        // The mock server still says 7: the new play isn't lost.
        sync(&library, id).unwrap();
        assert_eq!(library.db().track(tide.id).unwrap().play_count, 8);
        let log = log.lock().unwrap();
        assert!(log.iter().any(|l| l.contains("/rest/unstar.view")));
        assert!(log.iter().any(|l| l.contains("/rest/scrobble.view") && l.contains("submission=true")));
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
    library.db().set_favorite(track.id, false).unwrap();
    assert_eq!(library.refresh_favorites(id).unwrap(), [track.id]);
    let stream = library.stream(&track).unwrap();
    assert_eq!(stream.location, format!("{url}/Audio/j1/stream?static=true"));
    assert_eq!(stream.headers[0].1, "MediaBrowser Token=\"t2\"");
    library.set_favorite(&track, false).unwrap();
    library.report_playback(&track, PlaybackReport::Started).unwrap();
    library.report_playback(&track, PlaybackReport::Played).unwrap();
    let log = log.lock().unwrap();
    assert!(log.iter().any(|l| l.starts_with("DELETE /UserFavoriteItems/j1?userId=u1")));
    assert!(log.iter().any(|l| l.contains("filters=IsFavorite")));
    assert!(log.iter().any(|l| l == "POST /Sessions/Playing"));
    assert!(log.iter().any(|l| l.starts_with("POST /UserPlayedItems/j1?userId=u1")));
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
        fields: &[],
        build: Arc::new(|_| Ok(Arc::new(Custom(Mutex::new(vec![(900, Ok(Scan::Complete))]))))),
    });
    let library = Library::new(Db::in_memory().unwrap(), registry, Arc::new(MemorySecrets::default()));
    let id = library.add_source("custom", "", &Settings::new()).unwrap();
    let mut batches = 0;
    let result = library.sync(id, &mut |_| {
        batches += 1;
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
            library.set_favorite(&find("Rain"), true).unwrap();
            library.set_favorite(&find("Tide"), false).unwrap();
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

/// Undoes versions 4 and 5.
const WITHOUT_ARTISTS: &str = "DROP TRIGGER playlists_picture; DROP TRIGGER playlists_delete;
    DROP TRIGGER stations_picture; DROP TRIGGER stations_delete; DROP TABLE pictures;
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
        "{WITHOUT_ARTISTS} DROP TABLE preferences; DROP TABLE stations; PRAGMA user_version = 1;"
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
    old.execute_batch(&format!("{WITHOUT_ARTISTS} DROP TABLE stations; PRAGMA user_version = 2;")).unwrap();
    drop(old);
    let db = Db::open(&path).unwrap();
    assert_eq!(db.preference("visualizer").unwrap().as_deref(), Some("bars"));
    db.add_station("A", "http://a.test/").unwrap();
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

#[test]
fn playlists_keep_what_the_user_changed() {
    let mut db = Db::in_memory().unwrap();
    let source = db.add_source("navidrome", "Server", &Settings::new()).unwrap();
    let remote = |id: &str, name: &str| RemotePlaylist {
        remote_id: id.into(),
        name: name.into(),
        track_ids: Vec::new(),
    };
    let names = |db: &Db| db.playlists().unwrap().into_iter().map(|p| p.name).collect::<Vec<_>>();
    db.store_playlists(source, &[remote("1", "Mix"), remote("2", "Old")]).unwrap();
    let own = db.create_playlist("Mine", &[]).unwrap();
    let [mix, old, _] = db.playlists().unwrap().try_into().unwrap();
    assert_eq!(db.remote_playlist(old.id).unwrap(), Some((source, "2".into())));
    assert_eq!(db.remote_playlist(own).unwrap(), None);

    db.rename_playlist(mix.id, "Road").unwrap();
    db.rename_playlist(own, "Ours").unwrap();
    db.set_playlist_picture(mix.id, Some(b"picture")).unwrap();
    db.set_playlist_picture(own, Some(b"other")).unwrap();
    db.remove_playlist(old.id).unwrap();
    // The server knows nothing about it.
    db.store_playlists(source, &[remote("1", "Mix 2"), remote("2", "Old")]).unwrap();
    assert_eq!(names(&db), ["Road", "Ours"]);
    let picture = db.playlists().unwrap()[0].picture.unwrap().to_string();
    assert_eq!(db.picture(&picture).unwrap().as_deref(), Some(&b"picture"[..]));

    assert_eq!(db.hidden_playlists().unwrap(), 1);
    db.show_hidden_playlists().unwrap();
    db.rename_playlist(mix.id, "Mix 2").unwrap();
    db.store_playlists(source, &[remote("1", "Mix 3"), remote("2", "Old")]).unwrap();
    assert_eq!(names(&db), ["Mix 3", "Old", "Ours"]);

    // Pictures go with what they belong to.
    let own_picture = db.playlists().unwrap()[2].picture.unwrap().to_string();
    db.remove_playlist(own).unwrap();
    db.remove_source(source).unwrap();
    assert!(names(&db).is_empty());
    assert_eq!((db.picture(&picture).unwrap(), db.picture(&own_picture).unwrap()), (None, None));
}

#[test]
fn playlists_change_on_the_server_first() {
    // Id and name; "shared" belongs to somebody else, and "stubborn" never changes.
    let lists = Arc::new(Mutex::new(vec![("p1", "Mix"), ("p2", "Old"), ("shared", "S"), ("stubborn", "T")]));
    let on_server = lists.clone();
    let (url, _) = serve(move |r| {
        let ok = |body: &str| {
            let reply = format!(r#"{{"subsonic-response":{{"status":"ok"{body}}}}}"#);
            (200, "application/json", reply)
        };
        let mut lists = on_server.lock().unwrap();
        let has = |text: &str| r.line.contains(text);
        if (has("updatePlaylist") || has("deletePlaylist")) && has("=shared") {
            let failed = r#"{"subsonic-response":{"status":"failed","error":{"code":50,"message":"no"}}}"#;
            return (200, "application/json", failed.into());
        }
        if has("updatePlaylist") && has("playlistId=p1") && has("name=Road%20%26%20Sea") {
            lists[0].1 = "Road & Sea";
        } else if has("deletePlaylist") && has("id=p2") {
            lists.retain(|l| l.0 != "p2");
        } else if has("getPlaylists") {
            let all: Vec<_> =
                lists.iter().map(|(id, name)| format!(r#"{{"id":"{id}","name":"{name}"}}"#)).collect();
            return ok(&format!(r#","playlists":{{"playlist":[{}]}}"#, all.join(",")));
        } else if has("getPlaylist.") {
            return ok(r#","playlist":{"entry":[]}"#);
        }
        ok("")
    });
    let (library, _) = library();
    let login = settings(&[("url", &url), ("username", "me"), ("password", "sesame")]);
    let source = library.add_source("navidrome", "", &login).unwrap();
    sync(&library, source).unwrap();
    let names =
        |library: &Library| library.db().playlists().unwrap().into_iter().map(|p| p.name).collect::<Vec<_>>();
    let ids: Vec<_> = library.db().playlists().unwrap().into_iter().map(|p| p.id).collect();
    assert_eq!(library.playlist_home(ids[0]).unwrap(), PlaylistHome::Server);

    library.rename_playlist(ids[0], "Road & Sea").unwrap();
    library.remove_playlist(ids[1]).unwrap();
    for id in &ids[2..] {
        assert!(matches!(library.rename_playlist(*id, "X"), Err(Error::Remote(_))));
        assert!(matches!(library.remove_playlist(*id), Err(Error::Remote(_))));
    }
    assert_eq!(names(&library), ["Road & Sea", "S", "T"]);
    assert_eq!(library.db().hidden_playlists().unwrap(), 0);
    assert_eq!(lists.lock().unwrap().len(), 3);
    sync(&library, source).unwrap();
    assert_eq!(names(&library), ["Road & Sea", "S", "T"]);

    // Kokum's own are none of the server's business.
    let own = library.db().create_playlist("Mine", &[]).unwrap();
    assert_eq!(library.playlist_home(own).unwrap(), PlaylistHome::Kokum);
    library.rename_playlist(own, "Ours").unwrap();
    assert_eq!(names(&library)[3], "Ours");
    library.remove_playlist(own).unwrap();
    assert_eq!(names(&library).len(), 3);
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
    old.execute_batch(&format!("{WITHOUT_ARTISTS} PRAGMA user_version = 3;")).unwrap();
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
