//! Syncs a local folder by itself when something changes there.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use kokum_core::{FolderNews, FolderWatch, Library, Timing};

use super::{Controller, post};

pub(super) struct Folders {
    watch: FolderWatch,
    /// Why a source's folder can't be watched.
    problems: RefCell<HashMap<i64, String>>,
    /// They have changed while they were being synced.
    again: RefCell<HashSet<i64>>,
}

impl Default for Folders {
    fn default() -> Self {
        let watch = FolderWatch::new(Timing::default(), |news| post(move |c| c.folder_news(news)));
        Self { watch, problems: RefCell::default(), again: RefCell::default() }
    }
}

impl Folders {
    pub(super) fn problem(&self, source: i64) -> Option<String> {
        self.problems.borrow().get(&source).cloned()
    }

    /// Whether the source must be synced once more.
    pub(super) fn take_again(&self, source: i64) -> bool {
        self.again.borrow_mut().remove(&source)
    }
}

impl Controller {
    /// The sources, or their settings, are others now.
    pub(super) fn watch_folders(&self) {
        self.query(Library::watched_folders, |c, folders| c.folders.watch.set(folders));
    }

    fn folder_news(&self, news: FolderNews) {
        match news {
            FolderNews::Changed(source) if self.syncing.borrow().contains(&source) => {
                self.folders.again.borrow_mut().insert(source);
            }
            FolderNews::Changed(source) => self.sync_changes(source),
            FolderNews::Watching(source, problem) => {
                let before = match problem {
                    Some(problem) => self.folders.problems.borrow_mut().insert(source, problem),
                    None => self.folders.problems.borrow_mut().remove(&source),
                };
                if before != self.folders.problem(source) {
                    self.refresh_sources();
                }
            }
        }
    }
}
