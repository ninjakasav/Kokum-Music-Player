//! The system tray, and a second start of the app.

/// Whether something shows tray icons. Without it, a hidden window couldn't be brought back.
#[cfg(target_os = "linux")]
pub fn available() -> bool {
    use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
    let ask = || -> Result<bool, dbus::Error> {
        let name = "org.kde.StatusNotifierWatcher";
        dbus::blocking::Connection::new_session()?
            .with_proxy(name, "/StatusNotifierWatcher", LIMIT)
            .get(name, "IsStatusNotifierHostRegistered")
    };
    ask().unwrap_or_else(|e| {
        log::info!("there is no system tray: {e}");
        false
    })
}

/// macOS and Windows always have one.
#[cfg(not(target_os = "linux"))]
pub fn available() -> bool {
    true
}

#[cfg(target_os = "linux")]
const LIMIT: std::time::Duration = std::time::Duration::from_millis(500);

/// Asks a Kokum that is already running to show its window. Returns whether there is one.
#[cfg(target_os = "linux")]
pub fn show_running() -> bool {
    let ask = || -> Result<(), dbus::Error> {
        // The name comes from the media controls.
        let name = format!("org.mpris.MediaPlayer2.{}", crate::identity::app_id());
        dbus::blocking::Connection::new_session()?
            .with_proxy(name, "/org/mpris/MediaPlayer2", LIMIT)
            .method_call("org.mpris.MediaPlayer2", "Raise", ())
    };
    match ask() {
        Ok(()) => true,
        // Busy, perhaps, but there: a second one would work on the same library.
        Err(e) => e.name() == Some("org.freedesktop.DBus.Error.NoReply"),
    }
}

/// On macOS the system does this; on Windows a second Kokum starts.
#[cfg(not(target_os = "linux"))]
pub fn show_running() -> bool {
    false
}
