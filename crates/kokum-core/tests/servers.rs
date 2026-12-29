//! Kokum with real servers. They are only run by hand, because they change play counts and playlists:
//! never with a server that is in use. `KOKUM_JELLYFIN` and `KOKUM_NAVIDROME` have their addresses,
//! `KOKUM_USER` and `KOKUM_PASSWORD` the account. Both have an album "Test Tones" of 40-second tracks:
//! "Long Flac" with lyrics that have times, "Loud Mp3" of 320 kbit/s, and "Small Mp3" of 96 kbit/s.

// The helpers count as tests, too.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use kokum_core::db::{Db, OFFLINE_QUALITY};
use kokum_core::secrets::MemorySecrets;
use kokum_core::*;

struct Test {
    library: Library,
    source: i64,
    _copies: tempfile::TempDir,
}

impl Test {
    fn new(kind: &str) -> Self {
        let get = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} isn't set"));
        let copies = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let library = Library::new(Db::in_memory().unwrap(), ProviderRegistry::with_builtin(), secrets)
            .with_copies(copies.path().into());
        let settings = [
            ("url", get(&format!("KOKUM_{}", kind.to_uppercase()))),
            ("username", get("KOKUM_USER")),
            ("password", get("KOKUM_PASSWORD")),
        ];
        let settings = settings.map(|(key, value)| (key.to_owned(), value)).into_iter().collect();
        let source = library.add_source(kind, "", &settings).unwrap();
        let test = Self { library, source, _copies: copies };
        test.sync();
        test
    }

    fn sync(&self) {
        self.library.sync(self.source, &mut |_| {}).unwrap();
    }

    fn all(&self) -> Vec<LibraryTrack> {
        self.library.db().tracks(&TrackQuery::All, None).unwrap()
    }

    fn track(&self, title: &str) -> LibraryTrack {
        self.all().into_iter().find(|t| t.title == title).unwrap()
    }

    /// Plays arrive with their time and all of them count.
    fn plays(&self) {
        let before = self.track("Long Flac").play_count;
        let now = now();
        for at in [now - 86_400, now - 3_600, now - 60] {
            let track = self.track("Long Flac");
            self.library.report_playback(&track, PlaybackReport::Started).unwrap();
            self.library.report_playback(&track, PlaybackReport::Played { at }).unwrap();
        }
        self.sync();
        let track = self.track("Long Flac");
        assert_eq!(track.play_count, before + 3);
    }

    /// The bytes of each copy, by title.
    fn copies(&self, quality: &str) -> Vec<(String, u64)> {
        let tracks = ["Long Flac", "Loud Mp3", "Small Mp3"].map(|title| self.track(title));
        let wants = tracks.each_ref().map(|t| Want::Track(t.id));
        self.library.db().set_preference(OFFLINE_QUALITY, quality).unwrap();
        self.library.keep_offline(&wants, true).unwrap();
        let end = self.library.copy_offline(&mut |_| {}).unwrap();
        assert!(matches!(end, CopyEnd::Done), "{end:?}");
        let size = |t: LibraryTrack| {
            let copy = self.library.stream(&t).unwrap().location;
            (t.title, std::fs::metadata(copy).unwrap().len())
        };
        let sizes = tracks.map(size).into();
        self.library.keep_offline(&wants, false).unwrap();
        self.library.copy_offline(&mut |_| {}).unwrap();
        sizes
    }

    fn smaller_copies(&self) {
        let original = self.copies("original");
        println!("original: {original:?}");
        for kbps in [320, 192, 128] {
            let smaller = self.copies(&kbps.to_string());
            println!("{kbps}: {smaller:?}");
            for ((title, size), (_, full)) in smaller.iter().zip(&original) {
                // 40 seconds, and some room for tags.
                let most = (kbps * 1000 / 8 * 40 * 11 / 10).min(*full);
                assert!(*size <= most && *size > most / 3, "{title} at {kbps}: {size} bytes");
            }
            assert_eq!(smaller[2], original[2], "it is small enough as it is");
            assert_eq!(smaller[1] == original[1], kbps == 320, "it has 320 kbit/s");
        }
    }

    fn lyrics(&self) {
        let lyrics = self.library.lyrics(&self.track("Long Flac")).unwrap().unwrap();
        let lines: Vec<_> = lyrics.lines.iter().map(|l| (l.ms, l.text.as_str())).collect();
        assert_eq!(lines, [(Some(1500), "First line"), (Some(10_000), "Second line")]);
        assert_eq!(self.library.lyrics(&self.track("Small Mp3")).unwrap(), None);
        for track in self.all() {
            let found = self.library.lyrics(&track).unwrap();
            let lines = found.as_ref().map_or(0, |l| l.lines.len());
            println!("{lines:4} {:5} {}", found.is_some_and(|l| l.has_times()), track.title);
        }
    }
}

#[test]
#[ignore = "needs a server"]
fn jellyfin_plays() {
    Test::new("jellyfin").plays();
}

#[test]
#[ignore = "needs a server"]
fn jellyfin_copies() {
    Test::new("jellyfin").smaller_copies();
}

#[test]
#[ignore = "needs a server"]
fn jellyfin_lyrics() {
    Test::new("jellyfin").lyrics();
}

#[test]
#[ignore = "needs a server"]
fn navidrome_plays() {
    Test::new("navidrome").plays();
}

#[test]
#[ignore = "needs a server"]
fn navidrome_copies() {
    Test::new("navidrome").smaller_copies();
}

#[test]
#[ignore = "needs a server"]
fn navidrome_lyrics() {
    Test::new("navidrome").lyrics();
}

#[test]
#[ignore = "needs a server"]
fn navidrome_playlists() {
    let test = Test::new("navidrome");
    let id = |title: &str| test.track(title).id;
    let (one, two, three) = (id("Long Flac"), id("Loud Mp3"), id("Small Mp3"));
    let name = format!("Kokum {}", now());
    let list = test.library.db().create_playlist(&name, &[one, two]).unwrap();
    let sync = || test.library.sync_playlists(test.source).unwrap();
    // Another Kokum sees what the server kept.
    let on_server = |name: &str| -> Option<Vec<String>> {
        let other = Test::new("navidrome");
        other.library.sync_playlists(other.source).unwrap();
        let list = other.library.db().playlists().unwrap().into_iter().find(|p| p.name == name)?;
        let tracks = other.library.db().tracks(&TrackQuery::Playlist(list.id), None).unwrap();
        Some(tracks.into_iter().map(|t| t.title).collect())
    };
    sync();
    assert_eq!(on_server(&name).unwrap(), ["Long Flac", "Loud Mp3"]);
    // Another order, one more and one less.
    test.library.db().remove_from_playlist(list, &[one]).unwrap();
    test.library.db().add_to_playlist(list, &[three, one]).unwrap();
    sync();
    assert_eq!(on_server(&name).unwrap(), ["Loud Mp3", "Small Mp3", "Long Flac"]);
    let renamed = format!("{name} b");
    test.library.db().rename_playlist(list, &renamed).unwrap();
    sync();
    assert_eq!(on_server(&renamed).unwrap().len(), 3);
    assert_eq!(on_server(&name), None);
    test.library.remove_playlist(list).unwrap();
    sync();
    assert_eq!(on_server(&renamed), None);
}
