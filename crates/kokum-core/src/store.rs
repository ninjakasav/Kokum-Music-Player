//! Files that belong to sources: scaled covers, and copies of music. Each source has a folder, named by
//! its id.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// What a file is called until it is complete.
const PARTIAL: &str = "part";
/// Nobody has written to a partial file for so long: it was left behind.
const ABANDONED: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Nothing is made in the folder before the first file.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn folder(&self, source: i64) -> PathBuf {
        self.root.join(source.to_string())
    }

    /// `name` is part of a path, so it must be one that Kokum made up.
    pub fn path(&self, source: i64, name: &str) -> PathBuf {
        self.folder(source).join(name)
    }

    /// Has `fill` write a file, which gets its name once it is complete. Until then an older one stays, and
    /// nobody reads half a file.
    pub fn write<T, E: From<io::Error>>(
        &self,
        source: i64,
        name: &str,
        fill: impl FnOnce(&mut File) -> Result<T, E>,
    ) -> Result<T, E> {
        fs::create_dir_all(self.folder(source))?;
        let path = self.path(source, name);
        // The same file may be written twice at a time.
        let partial = path.with_extension(format!("{:?}.{PARTIAL}", std::thread::current().id()));
        let written = File::create(&partial).map_err(E::from).and_then(|mut file| fill(&mut file));
        let done = written.and_then(|value| Ok(fs::rename(&partial, &path).map(|()| value)?));
        if done.is_err() {
            let _ = fs::remove_file(&partial);
        }
        done
    }

    /// One that is gone already is no error.
    pub fn remove(&self, source: i64, name: &str) -> io::Result<()> {
        match fs::remove_file(self.path(source, name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Deletes the files of all other sources, and what was left behind half written.
    pub fn keep_sources(&self, sources: &[i64]) {
        for (source, folder) in self.folders() {
            if !sources.contains(&source) {
                let _ = fs::remove_dir_all(folder);
                continue;
            }
            for file in list(&folder).filter(|f| f.path().extension().is_some_and(|e| e == PARTIAL)) {
                let written = file.metadata().and_then(|m| m.modified());
                if written.is_ok_and(|w| w.elapsed().is_ok_and(|age| age > ABANDONED)) {
                    let _ = fs::remove_file(file.path());
                }
            }
        }
    }

    /// Deletes the files for which `keep` says no, by source and name.
    pub fn retain(&self, keep: impl Fn(i64, &str) -> bool) {
        for (source, folder) in self.folders() {
            for file in list(&folder) {
                let name = file.file_name();
                let partial = Path::new(&name).extension().is_some_and(|e| e == PARTIAL);
                if !partial && !name.to_str().is_some_and(|name| keep(source, name)) {
                    let _ = fs::remove_file(file.path());
                }
            }
        }
    }

    /// Deletes the oldest files until the others take no more bytes than this.
    pub fn shrink(&self, limit: u64) {
        let mut files: Vec<_> = self
            .folders()
            .flat_map(|(_, folder)| list(&folder))
            .filter_map(|file| {
                let data = file.metadata().ok()?;
                Some((data.modified().unwrap_or(SystemTime::UNIX_EPOCH), data.len(), file.path()))
            })
            .collect();
        files.sort_unstable();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        for (_, size, path) in files {
            if total <= limit {
                break;
            }
            let _ = fs::remove_file(path);
            total -= size;
        }
    }

    /// Only folders that are named like a source are ours.
    fn folders(&self) -> impl Iterator<Item = (i64, PathBuf)> + use<> {
        list(&self.root).filter_map(|f| Some((f.file_name().to_str()?.parse().ok()?, f.path())))
    }
}

/// Empty for a folder that isn't there.
fn list(folder: &Path) -> impl Iterator<Item = fs::DirEntry> + use<> {
    fs::read_dir(folder).into_iter().flatten().flatten()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn put(store: &Store, source: i64, name: &str, text: &str) {
        store.write::<_, io::Error>(source, name, |file| file.write_all(text.as_bytes())).unwrap();
    }

    fn files(store: &Store, source: i64) -> Vec<String> {
        let names = list(&store.folder(source)).map(|f| f.file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    #[test]
    fn half_a_file_never_counts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("made/when/needed"));
        put(&store, 1, "a", "old");
        let failed = store.write(1, "a", |file| {
            file.write_all(b"ne")?;
            Err::<(), _>(io::Error::other("the connection broke"))
        });
        assert_eq!(failed.unwrap_err().to_string(), "the connection broke");
        assert_eq!(fs::read_to_string(store.path(1, "a")).unwrap(), "old");
        put(&store, 1, "a", "new");
        assert_eq!(fs::read_to_string(store.path(1, "a")).unwrap(), "new");
        assert_eq!(files(&store, 1), ["a"]);
        store.remove(1, "a").unwrap();
        store.remove(1, "a").unwrap();
        assert!(files(&store, 1).is_empty());
    }

    #[test]
    fn only_what_is_ours_and_not_wanted_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().into());
        put(&store, 1, "a", "1");
        put(&store, 2, "a", "2");
        put(&store, 2, "b", "2");
        fs::create_dir(dir.path().join("notes")).unwrap();
        fs::write(dir.path().join("2/x.part"), "just begun").unwrap();
        fs::write(dir.path().join("2/y.part"), "left behind").unwrap();
        let long_ago = SystemTime::now() - 2 * ABANDONED;
        File::options()
            .write(true)
            .open(dir.path().join("2/y.part"))
            .and_then(|f| f.set_modified(long_ago))
            .unwrap();
        store.keep_sources(&[2]);
        assert!(!dir.path().join("1").exists() && dir.path().join("notes").exists());
        assert_eq!(files(&store, 2), ["a", "b", "x.part"]);
        store.retain(|source, name| (source, name) == (2, "b"));
        assert_eq!(files(&store, 2), ["b", "x.part"]);
    }

    #[test]
    fn the_oldest_files_make_room() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().into());
        for (age, name) in [(3, "a"), (1, "b"), (2, "c")] {
            put(&store, age, name, "1234");
            let file = File::options().write(true).open(store.path(age, name)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age as u64 * 60)).unwrap();
        }
        store.shrink(9);
        assert_eq!([1, 2, 3].map(|s| files(&store, s).len()), [1, 1, 0]);
        store.shrink(0);
        assert_eq!([1, 2, 3].map(|s| files(&store, s).len()), [0, 0, 0]);
    }
}
