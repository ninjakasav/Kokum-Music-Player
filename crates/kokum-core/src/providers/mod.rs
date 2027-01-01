//! The providers that ship with Kokum. To add one: implement
//! [`LibraryProvider`](crate::LibraryProvider) and list its descriptor here.

mod folder;
pub(crate) mod http;
mod jellyfin;
pub(crate) mod names;
mod relay;
mod subsonic;
mod tls;

pub(crate) use folder::is_music;

use crate::ProviderDescriptor;

pub fn builtin() -> Vec<ProviderDescriptor> {
    vec![
        folder::local(),
        folder::network(),
        jellyfin::descriptor(),
        subsonic::navidrome(),
        subsonic::subsonic(),
    ]
}

/// The first with times, else the first.
fn best(mut found: Vec<crate::Lyrics>) -> Option<crate::Lyrics> {
    let with_times = found.iter().position(crate::Lyrics::has_times).unwrap_or(0);
    (!found.is_empty()).then(|| found.swap_remove(with_times))
}
