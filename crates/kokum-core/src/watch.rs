//! Notices when files change in folders.
//!
//! One thread waits until nothing more happens in a folder, and then says that it has changed. What has
//! changed is for the next scan to find out: it knows, whatever the system has reported.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use notify::event::{CreateKind, RemoveKind};
use notify::{ErrorKind, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::providers::is_music;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderNews {
    /// Something is different in this source's folder, and has been quiet since.
    Changed(i64),
    /// The source's folder is watched from now on, or why it can't be.
    Watching(i64, Option<String>),
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// This long nothing may happen, such as while an album is being copied.
    pub quiet: Duration,
    /// But nobody waits longer than this.
    pub at_most: Duration,
    /// How often to look whether a folder has come or gone, as with its drive. The system doesn't report
    /// that.
    pub look: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            quiet: Duration::from_secs(5),
            at_most: Duration::from_secs(60),
            look: Duration::from_secs(30),
        }
    }
}

enum Message {
    Folders(Vec<(i64, PathBuf)>),
    Changed(i64),
    /// Something in this source's folder can't be watched, such as a new folder.
    Failed(i64, notify::Error),
    Quit,
}

/// Watches until it is dropped.
pub struct FolderWatch {
    messages: Sender<Message>,
}

impl FolderWatch {
    /// `on_news` runs on a thread of its own.
    pub fn new(timing: Timing, on_news: impl FnMut(FolderNews) + Send + 'static) -> Self {
        let (messages, receiver) = channel();
        let work = Watching {
            timing,
            folders: Vec::new(),
            waiting: Waiting::default(),
            messages: messages.clone(),
            on_news: Box::new(on_news),
        };
        std::thread::spawn(move || work.run(&receiver));
        Self { messages }
    }

    /// Watches these sources' folders, and no others.
    pub fn set(&self, folders: Vec<(i64, PathBuf)>) {
        let _ = self.messages.send(Message::Folders(folders));
    }
}

impl Drop for FolderWatch {
    fn drop(&mut self) {
        let _ = self.messages.send(Message::Quit);
    }
}

struct Folder {
    source: i64,
    root: PathBuf,
    /// `None` while it isn't there.
    identity: Option<Identity>,
    /// Watches for as long as it exists.
    _watcher: Option<RecommendedWatcher>,
}

struct Watching {
    timing: Timing,
    folders: Vec<Folder>,
    waiting: Waiting,
    messages: Sender<Message>,
    on_news: Box<dyn FnMut(FolderNews) + Send>,
}

impl Watching {
    fn run(mut self, receiver: &Receiver<Message>) {
        let mut looked = Instant::now();
        loop {
            let message = if self.folders.is_empty() {
                receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                let now = Instant::now();
                let look = (looked + self.timing.look).saturating_duration_since(now);
                let due = self.waiting.next(self.timing).map(|at| at.saturating_duration_since(now));
                receiver.recv_timeout(due.map_or(look, |due| due.min(look)))
            };
            match message {
                Ok(Message::Folders(folders)) => self.set(folders),
                Ok(Message::Changed(source)) => self.waiting.changed(source, Instant::now()),
                Ok(Message::Failed(source, e)) => self.failed(source, &e),
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Message::Quit) | Err(RecvTimeoutError::Disconnected) => return,
            }
            if looked.elapsed() >= self.timing.look {
                self.look();
                looked = Instant::now();
            }
            for source in self.waiting.due(Instant::now(), self.timing) {
                (self.on_news)(FolderNews::Changed(source));
            }
        }
    }

    fn failed(&mut self, source: i64, error: &notify::Error) {
        log::warn!("source {source}: {error}");
        // Others are about a file that is gone already.
        if matches!(error.kind, ErrorKind::MaxFilesWatch) {
            (self.on_news)(FolderNews::Watching(source, Some(problem(error))));
        }
        self.waiting.changed(source, Instant::now());
    }

    fn set(&mut self, wanted: Vec<(i64, PathBuf)>) {
        self.folders.retain(|f| wanted.iter().any(|(source, root)| *source == f.source && *root == f.root));
        self.waiting.0.retain(|c| wanted.iter().any(|(source, _)| *source == c.source));
        for (source, root) in wanted {
            if !self.folders.iter().any(|f| f.source == source) {
                let folder = self.watch(source, root);
                self.folders.push(folder);
            }
        }
    }

    /// Another drive may be in a folder's place, or none.
    fn look(&mut self) {
        for i in 0..self.folders.len() {
            let folder = &self.folders[i];
            if identity(&folder.root) != folder.identity {
                let (source, root) = (folder.source, folder.root.clone());
                self.folders[i] = self.watch(source, root);
                self.waiting.changed(source, Instant::now());
            }
        }
    }

    fn watch(&mut self, source: i64, root: PathBuf) -> Folder {
        let identity = identity(&root);
        let messages = self.messages.clone();
        let handler = move |event: notify::Result<notify::Event>| {
            let message = match event {
                Ok(event) if matters(&event) => Message::Changed(source),
                Ok(_) => return,
                Err(e) => Message::Failed(source, e),
            };
            let _ = messages.send(message);
        };
        let begin = || {
            let mut watcher = notify::recommended_watcher(handler)?;
            watcher.watch(&root, RecursiveMode::Recursive)?;
            Ok::<_, notify::Error>(watcher)
        };
        let (watcher, problem) = match begin() {
            Ok(watcher) => (Some(watcher), None),
            // A sync says that it isn't there.
            Err(_) if identity.is_none() => (None, None),
            Err(e) => {
                log::warn!("source {source} isn't watched: {e}");
                (None, Some(problem(&e)))
            }
        };
        (self.on_news)(FolderNews::Watching(source, problem));
        Folder { source, root, identity, _watcher: watcher }
    }
}

fn problem(error: &notify::Error) -> String {
    let reason = match error.kind {
        ErrorKind::MaxFilesWatch => "it has more folders than this system can watch",
        _ => "this system can\u{2019}t watch it",
    };
    format!("Changes only show up with a sync: {reason}")
}

/// What tells a folder from another one at the same place.
type Identity = (u64, u64);

fn identity(root: &Path) -> Option<Identity> {
    let meta = std::fs::metadata(root).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        // When it was made; without that, every folder there looks the same.
        let made = meta.created().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
        let made = made.unwrap_or_default();
        Some((made.as_secs(), made.subsec_nanos().into()))
    }
}

/// Whether music may have come, gone or changed. Reading a file is an event, too: a scan must not be
/// the reason for the next one.
fn matters(event: &notify::Event) -> bool {
    let sure_of_file =
        matches!(event.kind, EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File));
    // What isn't there any more may have been a folder.
    let relevant = |path: &PathBuf| is_music(path) || !(sure_of_file || path.is_file());
    let read = matches!(event.kind, EventKind::Access(_));
    event.need_rescan() || (!read && event.paths.iter().any(relevant))
}

struct Change {
    source: i64,
    first: Instant,
    last: Instant,
}

/// The sources where something has happened, until it is over.
#[derive(Default)]
struct Waiting(Vec<Change>);

impl Change {
    fn due(&self, timing: Timing) -> Instant {
        (self.last + timing.quiet).min(self.first + timing.at_most)
    }
}

impl Waiting {
    fn changed(&mut self, source: i64, now: Instant) {
        match self.0.iter_mut().find(|c| c.source == source) {
            Some(change) => change.last = now,
            None => self.0.push(Change { source, first: now, last: now }),
        }
    }

    /// When the first of them is over.
    fn next(&self, timing: Timing) -> Option<Instant> {
        self.0.iter().map(|c| c.due(timing)).min()
    }

    fn due(&mut self, now: Instant, timing: Timing) -> Vec<i64> {
        self.0.extract_if(.., |c| c.due(timing) <= now).map(|c| c.source).collect()
    }
}

#[cfg(test)]
mod tests {
    use notify::event::{AccessKind, AccessMode, ModifyKind};

    use super::*;

    #[test]
    fn waits_until_it_is_quiet() {
        let timing = Timing::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut waiting = Waiting::default();
        assert_eq!(waiting.next(timing), None);
        waiting.changed(1, at(0));
        waiting.changed(1, at(4));
        waiting.changed(2, at(5));
        assert_eq!(waiting.next(timing), Some(at(9)));
        assert!(waiting.due(at(8), timing).is_empty());
        assert_eq!(waiting.due(at(9), timing), [1]);
        assert_eq!(waiting.due(at(10), timing), [2]);
        assert_eq!(waiting.next(timing), None);
        // Something that never ends is looked at once a minute.
        (0..60).for_each(|s| waiting.changed(3, at(s)));
        assert!(waiting.due(at(59), timing).is_empty());
        assert_eq!(waiting.due(at(60), timing), [3]);
    }

    #[test]
    fn only_music_and_folders_matter() {
        let dir = tempfile::tempdir().unwrap();
        let there = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, "").unwrap();
            path
        };
        let event = |kind, path: PathBuf| matters(&notify::Event::new(kind).add_path(path));
        let written = EventKind::Modify(ModifyKind::Any);
        assert!(event(written, there("a.FLAC")));
        assert!(!event(written, there("cover.jpg")));
        assert!(event(written, dir.path().to_owned()));
        assert!(event(EventKind::Remove(RemoveKind::File), dir.path().join("gone.mp3")));
        assert!(!event(EventKind::Remove(RemoveKind::File), dir.path().join("gone.jpg")));
        assert!(event(EventKind::Remove(RemoveKind::Folder), dir.path().join("Vol. 1")));
        let read = EventKind::Access(AccessKind::Open(AccessMode::Any));
        assert!(!event(read, there("b.mp3")));
    }
}
