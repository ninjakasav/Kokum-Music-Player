//! Which output the music really comes from, and what speakers it has.
//!
//! mpv only knows the name of an output, so this comes from the system's sound server.

use crate::fill::Layout;

/// An output's speakers, as far as they are known. The system's settings decide, not the cables: a
/// surround set that is set up as stereo counts as stereo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Speakers {
    /// Stays the same, so that settings can be kept under it.
    pub name: String,
    pub label: String,
    /// `None` if nobody says.
    pub channels: Option<usize>,
    pub subwoofer: bool,
    /// What surround fill can use; `None` for stereo, too.
    pub layout: Option<Layout>,
    /// Made by a program. It may pass the sound on to anything.
    pub is_virtual: bool,
}

/// The kinds of speakers that an output has.
#[cfg_attr(not(any(target_os = "linux", test)), expect(dead_code, reason = "only Linux detects them"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pairs {
    pub front: bool,
    pub center: bool,
    pub rear: bool,
    pub side: bool,
}

#[cfg_attr(not(any(target_os = "linux", test)), expect(dead_code, reason = "only Linux detects them"))]
impl Pairs {
    pub fn layout(self) -> Option<Layout> {
        // Some call the rear pair of a 5.1 set the side pair.
        match (self.rear, self.side, self.center) {
            _ if !self.front => None,
            (false, false, _) => None,
            (true, true, true) => Some(Layout::Surround71),
            (_, _, true) => Some(Layout::Surround51),
            (_, _, false) => Some(Layout::Quad),
        }
    }
}

/// What the sound server says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detected {
    pub outputs: Vec<Speakers>,
    /// The name of the system's default.
    pub default: Option<String>,
    /// The name of the one that Kokum plays to, while it plays.
    pub playing: Option<String>,
}

/// Follows the music from one output to the next.
#[derive(Default)]
pub struct Follower {
    detected: Option<Detected>,
    /// Where the music was expected, and where it went.
    seen: Option<(String, String)>,
}

impl Follower {
    pub fn update(&mut self, detected: Option<Detected>) {
        self.detected = detected;
    }

    /// The music has just been sent elsewhere: what is known about its place is out of date.
    pub fn moved(&mut self) {
        self.seen = None;
        if let Some(detected) = &mut self.detected {
            detected.playing = None;
        }
    }

    /// `device` is the one that mpv was told to use, by name and label; `None` is the system's default.
    pub fn speakers(&mut self, device: Option<(&str, &str)>) -> Option<Speakers> {
        // mpv puts its driver's name first.
        let own = |name: &str| name.split_once('/').map_or(name, |(_, name)| name).to_owned();
        let Some(detected) = &self.detected else {
            // Without a sound server that tells, at least the device's own name is known.
            let (name, label) = device?;
            return Some(Speakers { name: own(name), label: label.into(), ..Speakers::default() });
        };
        let expected = match device {
            Some((name, _)) => own(name),
            None => detected.default.clone()?,
        };
        if let Some(playing) = &detected.playing {
            self.seen = Some((expected.clone(), playing.clone()));
        }
        // The stream is gone for a moment whenever the filters change, and the system may send it to
        // another place than expected. It will do so again.
        let name = match &self.seen {
            Some((before, went)) if *before == expected => went,
            _ => &expected,
        };
        detected.outputs.iter().find(|o| o.name == *name).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_come_from_the_pairs() {
        let stereo = Pairs { front: true, ..Pairs::default() };
        assert_eq!(Pairs::default().layout(), None);
        assert_eq!(stereo.layout(), None);
        assert_eq!(Pairs { center: true, ..stereo }.layout(), None);
        assert_eq!(Pairs { rear: true, ..stereo }.layout(), Some(Layout::Quad));
        assert_eq!(Pairs { rear: true, center: true, ..stereo }.layout(), Some(Layout::Surround51));
        assert_eq!(Pairs { side: true, center: true, ..stereo }.layout(), Some(Layout::Surround51));
        let all = Pairs { front: true, center: true, rear: true, side: true };
        assert_eq!(all.layout(), Some(Layout::Surround71));
    }

    fn detected(default: &str, playing: Option<&str>) -> Detected {
        let output = |name: &str| Speakers { name: name.into(), ..Speakers::default() };
        Detected {
            outputs: ["hdmi", "head"].map(output).into(),
            default: Some(default.into()),
            playing: playing.map(Into::into),
        }
    }

    #[test]
    fn the_music_is_followed() {
        let mut follower = Follower::default();
        let name = |f: &mut Follower, device| f.speakers(device).map(|s| s.name);
        // Nothing is detected.
        assert_eq!(name(&mut follower, None), None);
        assert_eq!(name(&mut follower, Some(("wasapi/{1}", "USB"))), Some("{1}".into()));

        follower.update(Some(detected("hdmi", None)));
        assert_eq!(name(&mut follower, None), Some("hdmi".into()));
        assert_eq!(name(&mut follower, Some(("pulse/head", ""))), Some("head".into()));
        assert_eq!(name(&mut follower, Some(("pulse/gone", ""))), None);

        // The system sent it elsewhere, and still does after the stream was made anew.
        follower.update(Some(detected("hdmi", Some("head"))));
        assert_eq!(name(&mut follower, None), Some("head".into()));
        follower.update(Some(detected("hdmi", None)));
        assert_eq!(name(&mut follower, None), Some("head".into()));
        // Another device was chosen since.
        follower.moved();
        assert_eq!(name(&mut follower, Some(("pulse/hdmi", ""))), Some("hdmi".into()));

        // The default changes while the stream is away.
        follower.update(Some(detected("head", Some("head"))));
        assert_eq!(name(&mut follower, None), Some("head".into()));
        follower.update(Some(detected("hdmi", None)));
        assert_eq!(name(&mut follower, None), Some("hdmi".into()));
    }
}
