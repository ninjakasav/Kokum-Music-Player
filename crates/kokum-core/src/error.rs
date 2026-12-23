pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Messages are shown to the user, so they must never contain credentials or signed URLs.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Settings(String),
    #[error("sign-in failed: {0}")]
    Auth(String),
    #[error("offline: {0}")]
    Offline(String),
    #[error("server error: {0}")]
    Remote(String),
    #[error("this source doesn't support {0}")]
    Unsupported(&'static str),
    #[error("{0} not found")]
    NotFound(&'static str),
    #[error("the playlist “{name}” wasn’t updated: {reason}")]
    Playlist { name: String, reason: String },
    #[error("a sync is already running for this source")]
    Busy,
    #[error("keychain: {0}")]
    Secrets(String),
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected data: {0}")]
    Json(#[from] serde_json::Error),
}
