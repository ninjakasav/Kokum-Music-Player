/// A track as a provider reports it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    /// The provider's own id; unique and stable within one source.
    pub remote_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    /// The artists one by one, if the provider knows them.
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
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
    pub traits: Traits,
}

/// Tags that few tracks have, for finding tracks that go together. As the provider gives them:
/// Autoplay makes sense of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Traits {
    /// All of them; may be empty when there is only [`Track::genre`].
    pub genres: Vec<String>,
    pub moods: Vec<String>,
    /// A code or a name.
    pub language: String,
    /// The recording's code, which starts with a country.
    pub isrc: String,
    /// In beats per minute.
    pub tempo: Option<f32>,
    /// What ReplayGain would add, in decibels: the less, the louder the track.
    pub gain: Option<f32>,
    /// The year of the first release, if it isn't the year of this one.
    pub released: Option<i32>,
}

/// A track in the index.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibraryTrack {
    pub id: i64,
    pub source_id: i64,
    pub remote_id: String,
    pub title: String,
    pub artist: String,
    /// The credited artists one by one, by the names they have in the library.
    pub artists: Vec<String>,
    pub album: String,
    pub genre: String,
    pub year: Option<i32>,
    pub duration_ms: u64,
    pub artwork_id: Option<String>,
    pub favorite: bool,
    pub play_count: u32,
    /// A copy is on this computer.
    pub copied: bool,
    /// The user has marked the track itself for that, not only its album.
    pub kept: bool,
}

/// A playlist as a provider reports it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemotePlaylist {
    pub remote_id: String,
    pub name: String,
    pub track_ids: Vec<String>,
    /// Somebody else's, or one that the server fills by itself.
    pub read_only: bool,
}

/// How a source's playlists follow Kokum's, and the other way around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlaylistSync {
    Off,
    /// Kokum takes over what changes on the server, and never writes there.
    FromServer,
    Both,
}

impl PlaylistSync {
    /// Stored with each source: never change them.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::FromServer => "server",
            Self::Both => "both",
        }
    }

    /// Something unknown writes nothing.
    pub fn named(name: &str) -> Self {
        match name {
            "both" => Self::Both,
            "server" => Self::FromServer,
            _ => Self::Off,
        }
    }
}

/// A master playlist: it may have tracks of every source.
#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub track_count: u32,
    /// The artwork that the user chose.
    pub picture: Option<i64>,
    /// The user keeps it offline.
    pub kept: bool,
}

/// An internet radio station.
#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    pub id: i64,
    pub name: String,
    /// The stream, or a playlist file that leads to it.
    pub url: String,
    /// The artwork that the user chose.
    pub picture: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Album,
    Artist,
    Genre,
}

/// What tracks can be sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSort {
    Title,
    Artist,
    Album,
    Year,
    Plays,
    Added,
    Played,
}

/// An album, artist or genre.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    /// The album artist; empty for artists and genres.
    pub artist: String,
    pub track_count: u32,
    /// Only for artists: the albums they are credited or play on.
    pub album_count: u32,
    /// Only for artists: what [`TrackQuery::Artist`] finds them by.
    pub key: String,
    /// Whether the user keeps it offline; only albums can be.
    pub kept: Option<bool>,
    /// A track to take the artwork from.
    pub sample: LibraryTrack,
}

/// A decision of the user about an artist's name.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistRule {
    pub name: String,
    /// The artist it belongs to. The name itself: it stays an artist of its own.
    pub artist: String,
}

/// What a list of tracks shows.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackQuery {
    All,
    Favorites,
    /// Those with a copy on this computer.
    Offline,
    RecentlyPlayed,
    MostPlayed,
    RecentlyAdded,
    /// Shares an artist or the genre with this track.
    Similar(i64),
    Random,
    Search(String),
    Album {
        name: String,
        artist: String,
    },
    /// The tracks that credit the artist with this [`Group::key`].
    Artist(String),
    Genre(String),
    Playlist(i64),
    /// What its rules ask for at this moment.
    Smart(i64),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playlist_sync_survives_saving_and_reading() {
        for sync in [PlaylistSync::Off, PlaylistSync::FromServer, PlaylistSync::Both] {
            assert_eq!(PlaylistSync::named(sync.name()), sync);
        }
        assert_eq!(PlaylistSync::named("from the future"), PlaylistSync::Off);
    }
}
