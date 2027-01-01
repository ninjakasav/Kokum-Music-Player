//! A phone. Android's own parts are in `android/`; without them this runs on a computer, too, to try the
//! interface.

use std::future::{Ready, ready};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use anyhow::bail;
use kokum_core::{Library, LibraryTrack, locked, now};
use slint::Window;

use crate::Page;

/// What Kokum runs on, in sentences.
pub const DEVICE: &str = "phone";
pub const FIRST_PAGE: Page = Page::Home;
/// The phone has its own volume, and no page has another.
pub const FIRST_VOLUME: f32 = 1.0;
/// No page has the visualizer, and it would cost power.
pub const DRAWS_LEVELS: bool = false;
/// Whether Kokum tries by itself to make copies that failed. Android does it better, as it knows when there
/// is a network.
pub const RETRIES_COPIES: bool = false;
/// Screens come and go, and each would sync. In seconds.
const SYNC_EVERY: i64 = 60 * 60;

/// What only Android can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    /// Let the user allow the local network, or change that in Android's settings.
    LocalNetwork { in_settings: bool },
    /// Show the licenses of everything in Kokum.
    Licenses,
    /// Open Kokum's page in a browser.
    Website,
}

type Ask = Arc<dyn Fn(Wish) + Send + Sync>;

static ASK: Mutex<Option<Ask>> = Mutex::new(None);
/// Android hasn't allowed the local network.
static MISSING: AtomicBool = AtomicBool::new(false);

/// Whether to sync a source with a new screen that was last synced then.
pub fn is_due(synced_at: Option<i64>) -> bool {
    synced_at.is_none_or(|at| !(0..SYNC_EVERY).contains(&(now() - at)))
}

/// Whether the system lets Kokum reach servers in the local network.
pub fn may_use_local_network() -> bool {
    !MISSING.load(Relaxed)
}

pub fn set_local_network(allowed: bool) {
    MISSING.store(!allowed, Relaxed);
}

/// Lets the system ask the user, or opens its settings if it doesn't ask any more.
pub fn ask_for_local_network(in_settings: bool) {
    ask(Wish::LocalNetwork { in_settings });
}

pub fn ask(wish: Wish) {
    let ask = locked(&ASK).clone();
    if let Some(ask) = ask {
        ask(wish);
    }
}

/// `ask` does what Kokum wishes.
pub fn on_wish(ask: impl Fn(Wish) + Send + Sync + 'static) {
    *locked(&ASK) = Some(Arc::new(ask));
}

pub fn has_tray() -> bool {
    false
}

pub fn sandboxed() -> bool {
    false
}

/// No page asks for files yet.
pub fn choose_file(_: &Window, _: &str, _: (&str, &[&str])) -> Ready<Option<PathBuf>> {
    ready(None)
}

pub fn new_file(_: &Window, _: &str, _: &str, _: (&str, &[&str])) -> Ready<Option<PathBuf>> {
    ready(None)
}

/// The controls on the lock screen belong to what plays without a screen, not to the window.
pub enum Media {}

impl Media {
    pub fn new() -> Option<Self> {
        None
    }

    pub fn track(&mut self, _: &LibraryTrack, _: Option<PathBuf>) {
        match *self {}
    }

    pub fn cover(&mut self, _: Option<PathBuf>) {
        match *self {}
    }

    pub fn state(&mut self, _: Option<bool>, _: u64) {
        match *self {}
    }

    pub fn moved(&mut self, _: u64) {
        match *self {}
    }

    pub fn leave(self) {
        match self {}
    }
}

// The rest is for trying it on a computer.

pub fn show_running() -> bool {
    false
}

pub fn begin() {}

pub fn name_window() -> Result<(), slint::PlatformError> {
    Ok(())
}

pub fn open_library() -> anyhow::Result<(Library, PathBuf)> {
    bail!("on a computer, the phone's interface only shows the demo: add --demo")
}

pub fn run_until_quit() -> Result<(), slint::PlatformError> {
    slint::run_event_loop()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_screen_does_not_sync_again_at_once() {
        assert!(is_due(None));
        assert!(!is_due(Some(now() - 60)));
        assert!(is_due(Some(now() - SYNC_EVERY)));
        // The clock was wrong.
        assert!(is_due(Some(now() + SYNC_EVERY)));
    }
}
