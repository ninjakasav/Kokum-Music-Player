//! The providers that ship with Kokum. To add one: implement
//! [`LibraryProvider`](crate::LibraryProvider) and list its descriptor here.

mod folder;
pub(crate) mod http;
mod jellyfin;
mod names;
mod subsonic;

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
