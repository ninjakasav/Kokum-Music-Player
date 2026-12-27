//! Watches real folders.

// The helpers count as tests, too.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use kokum_core::db::Db;
use kokum_core::secrets::MemorySecrets;
use kokum_core::{FolderNews, FolderWatch, Library, ProviderRegistry, Settings, Timing, TrackQuery};

const SOON: Duration = Duration::from_millis(1200);

fn watch() -> (FolderWatch, Receiver<FolderNews>) {
    let ms = Duration::from_millis;
    let timing = Timing { quiet: ms(200), at_most: ms(5000), look: ms(300) };
    let (sender, news) = channel();
    (FolderWatch::new(timing, move |n| drop(sender.send(n))), news)
}

/// All that comes until nothing has come for a while.
fn all(news: &Receiver<FolderNews>) -> Vec<FolderNews> {
    std::iter::from_fn(|| news.recv_timeout(SOON).ok()).collect()
}

fn write(path: &Path) {
    // Without tags, its title is the file's name.
    std::fs::write(path, "no music").unwrap();
}

#[test]
fn files_that_come_change_or_go_are_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Music");
    std::fs::create_dir(&root).unwrap();
    write(&root.join("a.mp3"));
    let secrets = Arc::new(MemorySecrets::default());
    let library = Library::new(Db::in_memory().unwrap(), ProviderRegistry::with_builtin(), secrets);
    let settings: Settings = [("path".to_owned(), root.to_str().unwrap().to_owned())].into();
    let id = library.add_source("local-folder", "", &settings).unwrap();
    // Others don't report what changes.
    library.add_source("network-folder", "", &settings).unwrap();
    let folders = library.watched_folders().unwrap();
    assert_eq!(folders, [(id, root.clone())]);

    let (watch, news) = watch();
    watch.set(folders);
    assert_eq!(all(&news), [FolderNews::Watching(id, None)]);
    let titles = || {
        library.sync(id, &mut |_| {}).unwrap();
        let tracks = library.db().tracks(&TrackQuery::All, None).unwrap();
        let mut titles: Vec<_> = tracks.into_iter().map(|t| t.title).collect();
        titles.sort();
        titles
    };
    let changed = [FolderNews::Changed(id)];
    assert_eq!(titles(), ["a"]);
    assert_eq!(all(&news), [], "a sync reads the files, which is no change");

    // An album in folders of its own is one change.
    let album = root.join("Ann/First");
    std::fs::create_dir_all(&album).unwrap();
    for name in ["b.flac", "c.flac", "d.flac"] {
        write(&album.join(name));
        std::thread::sleep(Duration::from_millis(80));
    }
    assert_eq!(all(&news), changed);
    assert_eq!(titles(), ["a", "b", "c", "d"]);
    // The new folder is watched, too.
    std::fs::rename(album.join("b.flac"), album.join("e.flac")).unwrap();
    assert_eq!(all(&news), changed);
    assert_eq!(titles(), ["a", "c", "d", "e"]);
    std::fs::remove_dir_all(root.join("Ann")).unwrap();
    assert_eq!(all(&news), changed);
    assert_eq!(titles(), ["a"]);
    std::fs::write(root.join("cover.jpg"), "").unwrap();
    assert_eq!(all(&news), []);

    // Emptied, as without its drive: what was there stays.
    std::fs::remove_file(root.join("a.mp3")).unwrap();
    assert_eq!(all(&news), changed);
    library.sync(id, &mut |_| {}).unwrap_err();
    assert_eq!(library.db().tracks(&TrackQuery::All, None).unwrap().len(), 1);

    watch.set(Vec::new());
    write(&root.join("a.mp3"));
    assert_eq!(all(&news), []);
}

#[test]
fn a_folder_that_comes_back_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let (root, away) = (dir.path().join("Drive"), dir.path().join("Away"));
    let (watch, news) = watch();
    let (watched, changed) = (FolderNews::Watching(7, None), FolderNews::Changed(7));
    watch.set(vec![(7, root.clone())]);
    assert_eq!(all(&news), std::slice::from_ref(&watched));
    // It wasn't there from the start.
    std::fs::create_dir(&root).unwrap();
    write(&root.join("a.mp3"));
    assert_eq!(all(&news), [watched.clone(), changed.clone()]);
    std::fs::rename(&root, &away).unwrap();
    assert!(all(&news).contains(&changed));
    std::fs::rename(&away, &root).unwrap();
    assert!(all(&news).contains(&watched));
    write(&root.join("b.mp3"));
    assert_eq!(all(&news), [changed]);
}
