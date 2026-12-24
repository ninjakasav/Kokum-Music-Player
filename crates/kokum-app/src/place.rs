//! Resizes the window with its top right corner fixed, so that the button which switches to the mini
//! player and back stays under the pointer.

use slint::{LogicalSize, PhysicalPosition, Window};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Anchor {
    /// On Wayland only the window manager can move windows. KDE's does it for a script.
    Kwin,
    /// The app moves its own window.
    Position,
    /// Other Wayland desktops keep the top left corner in place.
    Unsupported,
}

impl Anchor {
    pub fn detect() -> Self {
        let set = |name| std::env::var(name).unwrap_or_default();
        // A sandbox may not run scripts in the window manager.
        let desktop = if crate::identity::sandboxed() { String::new() } else { set("XDG_CURRENT_DESKTOP") };
        Self::of(cfg!(target_os = "linux"), &set("WAYLAND_DISPLAY"), &desktop)
    }

    fn of(linux: bool, wayland: &str, desktop: &str) -> Self {
        if !linux || wayland.is_empty() {
            Self::Position
        } else if desktop.split(':').any(|d| d == "KDE") {
            Self::Kwin
        } else {
            Self::Unsupported
        }
    }
}

pub fn top_right(window: &Window) -> PhysicalPosition {
    let position = window.position();
    PhysicalPosition::new(position.x + window.size().width as i32, position.y)
}

pub fn move_to(window: &Window, corner: PhysicalPosition, size: LogicalSize) {
    let width = size.to_physical(window.scale_factor()).width as i32;
    window.set_position(PhysicalPosition::new(corner.x - width, corner.y));
}

/// Takes the window off the screen, the taskbar and the window switcher, or brings it back in front.
/// Unlike hiding it, which destroys a Wayland window, this keeps its place. Tells `done` whether it
/// worked, on another thread.
#[cfg(target_os = "linux")]
pub fn show_with_kwin(shown: bool, done: impl FnOnce(bool) + Send + 'static) {
    std::thread::spawn(move || {
        let result = kwin::run(&kwin::visibility(std::process::id(), shown));
        if let Err(e) = &result {
            log::warn!("KWin didn't show or hide the window: {e:#}");
        }
        done(result.is_ok());
    });
}

#[cfg(not(target_os = "linux"))]
pub fn show_with_kwin(_: bool, _: impl FnOnce(bool) + Send + 'static) {}

/// Only touches this process's window. Returns at once; the new size arrives a little later.
#[cfg(target_os = "linux")]
pub fn with_kwin(size: LogicalSize, maximized: bool) {
    std::thread::spawn(move || {
        if let Err(e) = kwin::run(&kwin::script(std::process::id(), size, maximized)) {
            log::warn!("KWin didn't resize the window: {e:#}");
        }
    });
}

#[cfg(not(target_os = "linux"))]
pub fn with_kwin(_: LogicalSize, _: bool) {}

#[cfg(target_os = "linux")]
mod kwin {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use std::time::Duration;

    use anyhow::Context;
    use dbus::blocking::Connection;
    use slint::LogicalSize;

    pub fn script(pid: u32, size: LogicalSize, maximized: bool) -> String {
        let LogicalSize { width, height, .. } = size;
        format!(
            "for (const w of workspace.windowList()) {{
    if (w.pid !== {pid} || !w.normalWindow) continue;
    const old = w.frameGeometry;
    // Rounded, or the window would creep with fractional scaling.
    const right = Math.round(old.x + old.width), top = old.y;
    if (w.tile) w.tile = null;
    w.setMaximize(false, false);
    w.frameGeometry = {{ x: right - {width}, y: top, width: {width}, height: {height} }};
    if ({maximized}) w.setMaximize(true, true);
}}
"
        )
    }

    pub fn visibility(pid: u32, shown: bool) -> String {
        format!(
            "for (const w of workspace.windowList()) {{
    if (w.pid !== {pid} || !w.normalWindow) continue;
    w.skipTaskbar = w.skipSwitcher = w.skipPager = {hidden};
    w.minimized = {hidden};
    if ({shown}) workspace.activeWindow = w;
}}
",
            hidden = !shown
        )
    }

    pub fn run(script: &str) -> anyhow::Result<()> {
        const LIMIT: Duration = Duration::from_secs(2);
        // Each has its own name: removing the last one must not stop the next.
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("kokum-{}-{}", std::process::id(), COUNT.fetch_add(1, Relaxed));
        let dir = std::env::var_os("XDG_RUNTIME_DIR").context("there is no runtime folder")?;
        let path = std::path::Path::new(&dir).join(format!("{name}.js"));
        std::fs::write(&path, script)?;
        let connection = Connection::new_session()?;
        let scripting = connection.with_proxy("org.kde.KWin", "/Scripting", LIMIT);
        let interface = "org.kde.kwin.Scripting";
        let (id,): (i32,) = scripting.method_call(
            interface,
            "loadScript",
            (path.to_str().context("the path is not text")?, &name),
        )?;
        let object = connection.with_proxy("org.kde.KWin", format!("/Scripting/Script{id}"), LIMIT);
        let result: Result<(), _> = object.method_call("org.kde.kwin.Script", "run", ());
        // It runs in the background; unloading it too early would stop it.
        std::thread::sleep(Duration::from_millis(300));
        let _: (bool,) = scripting.method_call(interface, "unloadScript", (&name,))?;
        let _ = std::fs::remove_file(&path);
        Ok(result?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_decides_how_the_window_is_anchored() {
        assert_eq!(Anchor::of(true, "wayland-0", "KDE"), Anchor::Kwin);
        assert_eq!(Anchor::of(true, "wayland-0", "ubuntu:GNOME"), Anchor::Unsupported);
        assert_eq!(Anchor::of(true, "", "KDE"), Anchor::Position);
        assert_eq!(Anchor::of(false, "", ""), Anchor::Position);
    }
}
