//! Windows needs the window's handle for its media controls; that isn't done yet.

use kokum_core::LibraryTrack;

pub struct Media;

impl Media {
    pub fn new() -> Option<Self> {
        None
    }
    pub fn track(&mut self, _: &LibraryTrack) {}
    pub fn state(&mut self, _: Option<bool>, _: u64) {}
}
