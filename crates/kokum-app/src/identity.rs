//! What Kokum is called by the system. In a Flatpak that is its full id: the sandbox only allows that
//! one, and the two may be installed side by side, each with its own library.

/// The name of the menu entry, the window, the media controls and the keychain entries.
pub fn app_id() -> &'static str {
    if sandboxed() { FLATPAK } else { "kokum" }
}

const FLATPAK: &str = "io.github.ninjakasav.Kokum";

#[cfg(target_os = "linux")]
pub fn sandboxed() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
}

#[cfg(not(target_os = "linux"))]
pub fn sandboxed() -> bool {
    false
}
