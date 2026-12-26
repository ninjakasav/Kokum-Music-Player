//! Kokum's music library: pluggable providers feeding one local index.

pub mod artists;
pub mod autoplay;
pub mod db;
pub mod error;
pub mod library;
pub mod model;
pub mod provider;
pub mod providers;
pub mod radio;
pub mod secrets;
pub mod update;

pub use error::{Error, Result};
pub use library::{Library, PlaylistServers, SyncReport};
pub use model::*;
pub use provider::*;
