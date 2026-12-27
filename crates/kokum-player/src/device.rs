//! Which output the music goes to.
//!
//! If the chosen one isn't there, the system's default takes its place until it is back. Some of mpv's
//! drivers do so by themselves, others would go silent.

use libmpv2::Mpv;

/// mpv's name for whatever the system has chosen.
const DEFAULT: &str = "auto";
pub const LIST: &str = "audio-device-list";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// mpv's name for it.
    pub name: String,
    /// The system's name for it.
    pub label: String,
}

impl Device {
    /// This device in the list. Some, such as Bluetooth headphones, can come back under another name.
    #[must_use]
    pub fn find<'a>(&self, among: &'a [Self]) -> Option<&'a Self> {
        among.iter().find(|d| d.name == self.name).or_else(|| {
            let mut same = among.iter().filter(|d| d.label == self.label);
            same.next().filter(|_| same.next().is_none())
        })
    }
}

/// The devices in mpv's list. It repeats them for each of the system's interfaces; the first one with
/// any is the one that mpv uses.
fn devices(list: &str) -> Vec<Device> {
    let entries: Vec<serde_json::Value> = serde_json::from_str(list).unwrap_or_default();
    let mut driver = None;
    let mut found = Vec::new();
    for entry in &entries {
        let Some(name) = entry["name"].as_str() else { continue };
        let Some((of, _)) = name.split_once('/') else { continue };
        if *driver.get_or_insert(of) == of {
            let label = entry["description"].as_str().filter(|d| !d.is_empty()).unwrap_or(name);
            found.push(Device { name: name.into(), label: label.into() });
        }
    }
    found
}

pub struct Output {
    /// `None` is the system's default.
    chosen: Option<Device>,
    devices: Vec<Device>,
    /// What mpv was told last.
    used: String,
    /// Playback goes nowhere, so there is nothing to choose.
    silent: bool,
}

impl Output {
    pub fn new(silent: bool) -> Self {
        Self { chosen: None, devices: Vec::new(), used: DEFAULT.into(), silent }
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    /// The device in use, by name and label; `None` is the system's default.
    pub fn used(&self) -> Option<(&str, &str)> {
        let device = self.devices.iter().find(|d| d.name == self.used)?;
        Some((&device.name, &device.label))
    }

    /// Returns whether the devices have changed.
    pub fn choose(&mut self, mpv: &Mpv, device: Option<Device>) -> bool {
        self.chosen = device;
        // The first choice comes before mpv has reported its devices.
        let changed = self.refresh(mpv);
        self.apply(mpv);
        changed
    }

    /// Looks at the devices again. Returns whether they have changed.
    pub fn refresh(&mut self, mpv: &Mpv) -> bool {
        if self.silent {
            return false;
        }
        let devices = match mpv.get_property::<String>(LIST) {
            Ok(list) => devices(&list),
            Err(e) => {
                log::warn!("mpv {LIST}: {e}");
                return false;
            }
        };
        let changed = devices != self.devices;
        self.devices = devices;
        self.apply(mpv);
        changed
    }

    fn apply(&mut self, mpv: &Mpv) {
        let name = target(self.chosen.as_ref(), &self.devices);
        if self.silent || name == self.used {
            return;
        }
        match mpv.set_property("audio-device", name) {
            Ok(()) => self.used = name.into(),
            Err(e) => log::warn!("mpv audio-device: {e}"),
        }
    }
}

fn target<'a>(chosen: Option<&Device>, devices: &'a [Device]) -> &'a str {
    chosen.and_then(|c| c.find(devices)).map_or(DEFAULT, |d| &d.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, label: &str) -> Device {
        Device { name: name.into(), label: label.into() }
    }

    #[test]
    fn devices_are_listed_once() {
        let list = r#"[{"name":"auto","description":"Autoselect device"},
            {"name":"pipewire","description":"Default (pipewire)"},
            {"name":"pulse/a","description":"Speakers"},{"name":"pulse/b","description":""},
            {"name":"alsa","description":"Default (alsa)"},{"name":"alsa/a","description":"Speakers"}]"#;
        assert_eq!(devices(list), [device("pulse/a", "Speakers"), device("pulse/b", "pulse/b")]);
        assert_eq!(devices("[]"), []);
        assert_eq!(devices("something else"), []);
    }

    #[test]
    fn the_default_takes_the_place_of_a_missing_device() {
        let there = [device("p/usb", "USB"), device("p/head.2", "Headphones")];
        assert_eq!(target(None, &there), DEFAULT);
        assert_eq!(target(Some(&there[0]), &there), "p/usb");
        assert_eq!(target(Some(&device("p/hdmi", "Receiver")), &there), DEFAULT);
        assert_eq!(target(Some(&there[0]), &[]), DEFAULT);
        // It came back under another name.
        assert_eq!(target(Some(&device("p/head.1", "Headphones")), &there), "p/head.2");
        // It could be either of these.
        let twins = [device("p/1", "USB"), device("p/2", "USB")];
        assert_eq!(target(Some(&device("p/3", "USB")), &twins), DEFAULT);
        assert_eq!(target(Some(&device("p/2", "USB")), &twins), "p/2");
    }
}
