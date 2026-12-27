//! Kokum's music library: pluggable providers feeding one local index.

pub mod artists;
pub mod autoplay;
pub mod db;
pub mod error;
pub mod find;
pub mod library;
pub mod lyrics;
pub mod model;
pub mod moves;
pub mod provider;
pub mod providers;
pub mod radio;
pub mod secrets;
pub mod update;

use std::sync::{Mutex, MutexGuard};

pub use error::{Error, Result};
pub use find::{Finder, Found};
pub use library::{FavoriteChange, Library, PlaylistServers, SyncReport};
pub use lyrics::{Lyrics, LyricsLine};
pub use model::*;
pub use moves::Move;
pub use provider::*;

/// Locks a mutex. It only fails after a thread has panicked while holding it: what it guards may then be
/// half changed, so this one panics, too.
pub fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("no thread has panicked with this lock")
}
