//! Sentences that the interface shows.

use kokum_core::db::Source;
use kokum_core::{CopyEnd, Error, LibraryTrack, PlaylistServers, PlaylistSync, now};

use crate::model::count;
use crate::platform::DEVICE;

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
        "Kokum forgets when {what}, and Statistics begins anew. Play counts, Recently Played and Autoplay stay as they are. \
         This can\u{2019}t be undone."
    )
}

/// After a click on a grey track.
pub(super) fn unreachable_note(track: &LibraryTrack) -> String {
    format!("\u{201c}{}\u{201d} can\u{2019}t be played: its source can\u{2019}t be reached", track.title)
}

pub(super) fn away_note(sources: &[String]) -> String {
    let its = if sources.len() == 1 { "its" } else { "their" };
    format!("{} can\u{2019}t be reached, so {its} tracks are grey for now", sources.join(" and "))
}

/// After marking tracks to be kept offline, or taking the marks away.
pub(super) fn keep_note(tracks: &[LibraryTrack], keep: bool) -> String {
    let (what, one) = subject(tracks);
    match (keep, one) {
        (true, _) => format!("{what} will be kept offline"),
        (false, true) => format!("{what} isn\u{2019}t kept offline any more"),
        (false, false) => format!("{what} aren\u{2019}t kept offline any more"),
    }
}

/// The same for an album or a playlist.
pub(super) fn keep_whole_note(album: &str, keep: bool) -> String {
    keep_note(&[LibraryTrack { title: album.into(), ..Default::default() }], keep)
}

pub(super) fn size(bytes: u64) -> String {
    let (number, unit) = match bytes {
        ..1_000_000 => (bytes as f64 / 1e3, "kB"),
        1_000_000..1_000_000_000 => (bytes as f64 / 1e6, "MB"),
        _ => (bytes as f64 / 1e9, "GB"),
    };
    if number < 9.95 && number.fract() > 0.05 {
        format!("{number:.1} {unit}")
    } else {
        format!("{number:.0} {unit}")
    }
}

pub(super) fn copies_note(copies: u32, bytes: u64) -> String {
    match copies {
        0 => "There are no copies yet.".into(),
        copies => format!("{} with {} on this {DEVICE}.", count(copies as usize), size(bytes)),
    }
}

/// While a track is copied; `left` counts it, too.
/// `more` tracks come after this one.
pub(super) fn copying_status(title: &str, more: usize) -> String {
    let more = if more > 0 { format!(", then {}", count(more)) } else { String::new() };
    format!("Copying \u{201c}{title}\u{201d}{more}.")
}

pub(super) fn copy_status(end: &CopyEnd) -> String {
    match end {
        CopyEnd::Done => String::new(),
        CopyEnd::NoRoom => "The space for copies is full. Some tracks have to wait.".into(),
        CopyEnd::DiskFull => "The disk is full. Some tracks have to wait.".into(),
        CopyEnd::Stopped(left) => format!("Copying is stopped, {} still missing.", count(*left)),
        CopyEnd::Later(left, reason) => {
            let verb = if *left == 1 { "is" } else { "are" };
            format!("{} {verb} still missing: {reason}. Kokum tries again by itself.", count(*left))
        }
    }
}

/// What removing all copies does.
pub(super) fn remove_copies_note(copies: i32) -> String {
    let what = if copies == 1 { "The copy".into() } else { format!("All {copies} copies") };
    let verb = if copies == 1 { "is" } else { "are" };
    format!(
        "{what} on this {DEVICE} {verb} deleted, and nothing is kept offline any more. The music itself stays where it is."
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
        (_, None, Some(at)) => format!("{count}, synced {}", ago(now() - at)),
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
    capitalized(&error.to_string())
}

pub(super) fn capitalized(text: &str) -> String {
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
    fn texts_about_copies() {
        assert_eq!(
            [900, 1_500_000, 48_300_000, 1_000_000_000, 1_240_000_000, 20_000_000_000].map(size),
            ["0.9 kB", "1.5 MB", "48 MB", "1 GB", "1.2 GB", "20 GB"]
        );
        assert_eq!(copies_note(1, 5_000_000), format!("1 track with 5 MB on this {DEVICE}."));
        let copying = [0, 2].map(|more| copying_status("Tide", more).replace(['\u{201c}', '\u{201d}'], "'"));
        assert_eq!(copying, ["Copying 'Tide'.", "Copying 'Tide', then 2 tracks."]);
        assert!(
            copy_status(&CopyEnd::Later(1, "no answer".into())).starts_with("1 track is still missing: no")
        );
        assert_eq!(copy_status(&CopyEnd::Done), "");
        assert_eq!(copy_status(&CopyEnd::Stopped(2)), "Copying is stopped, 2 tracks still missing.");
        let track = LibraryTrack::default();
        assert_eq!(keep_note(&[track.clone(), track], false), "2 tracks aren\u{2019}t kept offline any more");
        assert!(keep_whole_note("Low", true).contains("Low"));
        assert!(remove_copies_note(1).starts_with(&format!("The copy on this {DEVICE} is deleted")));
        let away = |names: &[&str]| away_note(&names.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert!(away(&["Home"]).contains("its tracks") && away(&["A", "B"]).starts_with("A and B can"));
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
