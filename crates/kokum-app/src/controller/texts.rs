//! Sentences that the interface shows.

use std::time::{SystemTime, UNIX_EPOCH};

use kokum_core::db::Source;
use kokum_core::{Error, LibraryTrack, PlaylistServers, PlaylistSync};

use crate::model::count;

/// The title of a track, or how many there are; and whether it is one.
fn subject(tracks: &[LibraryTrack]) -> (String, bool) {
    match tracks {
        [one] => (format!("\u{201c}{}\u{201d}", one.title), true),
        more => (count(more.len()), false),
    }
}

pub(super) fn queued_note(tracks: &[LibraryTrack], next: bool) -> String {
    let (what, one) = subject(tracks);
    let place = match (next, one) {
        (true, true) => "plays next",
        (true, false) => "play next",
        (false, true) => "is at the end of the queue",
        (false, false) => "are at the end of the queue",
    };
    format!("{what} {place}")
}

/// After adding tracks to a playlist, which had some of them already.
pub(super) fn added_note(tracks: &[LibraryTrack], added: usize, playlist: &str) -> String {
    let (what, one) = subject(tracks);
    let all = tracks.len();
    let playlist = format!("\u{201c}{playlist}\u{201d}");
    match added {
        0 if one => format!("{what} is already in {playlist}"),
        0 => format!("{what} are already in {playlist}"),
        _ if one => format!("{what} was added to {playlist}"),
        _ if added >= all => format!("{what} were added to {playlist}"),
        _ => format!("{added} of {what} were added to {playlist}, the others are in it already"),
    }
}

/// What removing a playlist does, and where.
pub(super) fn removal_note(name: &str, servers: &PlaylistServers) -> String {
    let mut note = format!("\u{201c}{name}\u{201d} will be deleted for good");
    if !servers.told.is_empty() {
        let told = servers.told.join(" and ");
        note += &format!(", also from {told}, for everyone who uses it there");
    }
    note += ". Its tracks stay in the library.";
    if !servers.others.is_empty() {
        let others = servers.others.join(" and ");
        note += &format!(
            " {others} keeps its version. You can bring that back in Settings, under Library sources."
        );
    }
    note
}

pub(super) fn rename_note(servers: &PlaylistServers) -> String {
    let mut parts = Vec::new();
    if !servers.told.is_empty() {
        parts.push(format!("It is also renamed on {}.", servers.told.join(" and ")));
    }
    if !servers.others.is_empty() {
        parts.push(format!("{} keeps the old name.", servers.others.join(" and ")));
    }
    parts.join(" ")
}

/// What deleting the history of plays does.
pub(super) fn history_note(plays: i32) -> String {
    let what = if plays == 1 { "this play was".into() } else { format!("these {plays} plays were") };
    format!(
        "Kokum forgets when {what}. Play counts, Recently Played and Autoplay stay as they are. \
         This can\u{2019}t be undone."
    )
}

pub(super) fn playlist_status(mode: PlaylistSync, source: &Source) -> String {
    let count = match source.playlist_count {
        1 => "1 playlist".to_owned(),
        count => format!("{count} playlists"),
    };
    match (mode, &source.playlists_error, source.playlists_synced_at) {
        (PlaylistSync::Off, ..) => format!("{count}, not synced"),
        (_, Some(error), _) => format!("{count}. {error}"),
        (_, None, Some(at)) => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
            format!("{count}, synced {}", ago(now - at))
        }
        (_, None, None) => count,
    }
}

fn ago(seconds: i64) -> String {
    let (count, unit) = match seconds {
        ..60 => return "just now".into(),
        60..3600 => (seconds / 60, "minute"),
        3600..86_400 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

pub(super) fn sentence(error: &Error) -> String {
    let text = error.to_string();
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_about_tracks() {
        let track = LibraryTrack { title: "Tide".into(), ..Default::default() };
        let (one, three) = (vec![track.clone()], vec![track; 3]);
        assert_eq!(queued_note(&one, true), "\u{201c}Tide\u{201d} plays next");
        assert_eq!(queued_note(&three, false), "3 tracks are at the end of the queue");
        let mix = |tracks: &[LibraryTrack], added| {
            added_note(tracks, added, "Mix").replace(['\u{201c}', '\u{201d}'], "'")
        };
        assert_eq!(mix(&one, 1), "'Tide' was added to 'Mix'");
        assert_eq!(mix(&one, 0), "'Tide' is already in 'Mix'");
        assert_eq!(mix(&three, 3), "3 tracks were added to 'Mix'");
        assert_eq!(mix(&three, 2), "2 of 3 tracks were added to 'Mix', the others are in it already");
        assert_eq!(mix(&three, 0), "3 tracks are already in 'Mix'");
    }

    #[test]
    fn playlist_texts() {
        let servers = |told: &[&str], others: &[&str]| PlaylistServers {
            told: told.iter().map(ToString::to_string).collect(),
            others: others.iter().map(ToString::to_string).collect(),
        };
        assert_eq!(
            removal_note("Mix", &servers(&[], &[])),
            "\u{201c}Mix\u{201d} will be deleted for good. Its tracks stay in the library."
        );
        let both = servers(&["Home"], &["Jelly"]);
        assert!(removal_note("Mix", &both).contains("also from Home, for everyone"));
        assert_eq!(rename_note(&both), "It is also renamed on Home. Jelly keeps the old name.");
        assert_eq!(
            [-5, 59, 60, 7300, 90_000].map(ago),
            ["just now", "just now", "1 minute ago", "2 hours ago", "1 day ago"]
        );
    }
}
