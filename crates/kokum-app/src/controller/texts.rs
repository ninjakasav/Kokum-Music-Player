//! Sentences that the interface shows.

use std::time::{SystemTime, UNIX_EPOCH};

use kokum_core::db::Source;
use kokum_core::{Error, PlaylistServers, PlaylistSync};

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
