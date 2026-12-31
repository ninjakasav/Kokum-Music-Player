//! A computer with Linux, Windows or macOS.

mod files;
mod identity;
mod media;
pub mod place;
pub mod pointer;
mod running;
mod secrets;
mod session;
mod storage;
pub mod tray;

pub use files::{choose_file, new_file};
pub use identity::sandboxed;
pub use media::Media;
pub use running::show as show_running;
pub use session::is_ending;
pub use storage::open_library;

/// Before the first window.
pub fn begin() {
    #[cfg(windows)]
    identity::register();
}

/// Once there is a window: the desktop finds its icon through the menu entry of this name.
pub fn name_window() -> Result<(), slint::PlatformError> {
    slint::set_xdg_app_id(identity::app_id())
}

/// The event loop, until something quits it. The last window that closes doesn't: it may only be hidden in
/// the tray.
pub fn run_until_quit() -> Result<(), slint::PlatformError> {
    #[cfg(windows)]
    running::listen();
    if let Err(e) = session::quit_on_signals() {
        log::warn!("signals end Kokum at once: {e}");
    }
    let result = slint::run_event_loop_until_quit();
    session::exit_soon();
    result
}
