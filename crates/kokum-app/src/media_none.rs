//! Windows needs the window's handle for its media controls; that isn't done yet.
#![expect(clippy::unused_self, reason = "the same functions as the real one")]

use kokum_core::LibraryTrack;

pub struct Media;

impl Media {
    pub fn new() -> Option<Self> {
        None
    }
    pub fn track(&mut self, _: &LibraryTrack) {}
    pub fn state(&mut self, _: Option<bool>, _: u64) {}
}
