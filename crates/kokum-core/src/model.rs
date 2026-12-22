/// A track as a provider reports it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    /// The provider's own id; unique and stable within one source.
    pub remote_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: Option<i32>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub duration_ms: u64,
    /// Unix seconds.
    pub added_at: i64,
    pub artwork_id: Option<String>,
    /// `None` when the provider has no favorites: the local value is then kept.
    pub favorite: Option<bool>,
    /// `None` when the provider doesn't count plays: Kokum's own count is then kept.
    pub play_count: Option<u32>,
    /// Unix seconds.
    pub played_at: Option<i64>,
    /// Changes when the track changes, so that a rescan can skip it.
    pub version: Option<String>,
}

/// A track in the index.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibraryTrack {
    pub id: i64,
    pub source_id: i64,
    pub remote_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: Option<i32>,
    pub duration_ms: u64,
    pub artwork_id: Option<String>,
    pub favorite: bool,
    pub play_count: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemotePlaylist {
    pub remote_id: String,
    pub name: String,
    pub track_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub track_count: u32,
}

/// An internet radio station.
#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    pub id: i64,
    pub name: String,
    /// The stream, or a playlist file that leads to it.
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Album,
    Artist,
    Genre,
}

/// An album, artist or genre.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    /// The album artist; empty for artists and genres.
    pub artist: String,
    pub track_count: u32,
    /// A track to take the artwork from.
    pub sample: LibraryTrack,
}

/// What a list of tracks shows.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackQuery {
    All,
    Favorites,
    RecentlyPlayed,
    MostPlayed,
    RecentlyAdded,
    /// Same artist or genre as this track.
    Similar(i64),
    Random,
    Search(String),
    Album {
        name: String,
        artist: String,
    },
    Artist(String),
    Genre(String),
    Playlist(i64),
}
