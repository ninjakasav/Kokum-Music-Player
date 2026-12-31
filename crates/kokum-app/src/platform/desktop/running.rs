//! A second start of Kokum shows the window of the first: two would work on the same library.

#[cfg(windows)]
mod event;

#[cfg(windows)]
use crate::controller::{Controller, post};

/// Asks a Kokum that is already running to show its window. Returns whether there is one.
#[cfg(target_os = "linux")]
pub fn show() -> bool {
    let ask = || -> Result<(), dbus::Error> {
        // The name comes from the media controls.
        let name = format!("org.mpris.MediaPlayer2.{}", super::identity::app_id());
        dbus::blocking::Connection::new_session()?
            .with_proxy(name, "/org/mpris/MediaPlayer2", std::time::Duration::from_millis(500))
            .method_call("org.mpris.MediaPlayer2", "Raise", ())
    };
    match ask() {
        Ok(()) => true,
        // Busy, perhaps, but there.
        Err(e) => e.name() == Some("org.freedesktop.DBus.Error.NoReply"),
    }
}

#[cfg(windows)]
static EVENT: std::sync::OnceLock<event::Event> = std::sync::OnceLock::new();

/// Asks a Kokum that is already running to show its window. Returns whether there is one; if not, this
/// is the one from now on.
#[cfg(windows)]
pub fn show() -> bool {
    match event::Event::first(super::identity::app_id()) {
        Ok(Some(event)) => {
            let _ = EVENT.set(event);
            false
        }
        Ok(None) => true,
        Err(e) => {
            log::warn!("another Kokum may be running: {e}");
            false
        }
    }
}

/// The system does this itself.
#[cfg(target_os = "macos")]
pub fn show() -> bool {
    false
}

/// Shows the window whenever Kokum is started again, also if that was a moment ago. Elsewhere the media
/// controls do this.
#[cfg(windows)]
pub fn listen() {
    if let Some(event) = EVENT.get() {
        std::thread::spawn(|| {
            while event.wait() {
                log::info!("started again: showing the window");
                post(Controller::show_window);
            }
        });
    }
}
