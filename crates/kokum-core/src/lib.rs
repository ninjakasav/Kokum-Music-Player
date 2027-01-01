//! Kokum's music library: pluggable providers feeding one local index.

pub mod artists;
pub mod autoplay;
pub mod db;
mod download;
pub mod error;
pub mod facts;
pub mod find;
pub mod library;
pub mod lyrics;
pub mod model;
pub mod moves;
pub mod offline;
pub mod provider;
pub mod providers;
pub mod radio;
pub mod secrets;
pub mod smart;
pub mod stats;
pub mod store;
pub mod update;
mod watch;

use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

pub use error::{Error, Result};
pub use find::{Finder, Found};
pub use library::{CopyEnd, CopyNews, FavoriteChange, Library, PlaylistServers, SyncReport};
pub use lyrics::{Lyrics, LyricsLine, Span};
pub use model::*;
pub use moves::Move;
pub use offline::Want;
pub use provider::*;
pub use providers::http::encode;
pub use providers::names::in_local_network;
pub use watch::{FolderNews, FolderWatch, Timing};

/// In Unix seconds.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

/// Locks a mutex. It only fails after a thread has panicked while holding it: what it guards may then be
/// half changed, so this one panics, too.
pub fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("no thread has panicked with this lock")
}
