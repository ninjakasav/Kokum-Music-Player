//! The system tray.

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
