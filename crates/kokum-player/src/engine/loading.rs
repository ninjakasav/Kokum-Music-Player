//! How far ahead of the music mpv loads a stream, and seeking in streams that only go forward.

use std::time::{Duration, Instant};

use libmpv2::Mpv;
use serde_json::Value;

use super::try_mpv;

/// Seconds ahead at first, where data is dear: many tracks are left early.
const FIRST: u32 = 20;
/// And once the user listens. It bridges a tunnel.
const LATER: u32 = 90;
const LISTENS: Duration = Duration::from_secs(15);
/// As much as mpv may keep.
const ALL: u32 = 36_000;
/// Bytes to ask a server for at a time. Otherwise it sends megabytes more than mpv has asked for, and
/// they are lost when mpv goes elsewhere in the file, or to another.
const PIECE: u32 = 512 * 1024;
/// It takes longer to have the server start elsewhere than to load this much more music, in ms.
const NEAR: u64 = 10_000;
/// While mpv finds out what the file is.
const FIRST_PIECE: u32 = 128 * 1024;

#[derive(Default)]
pub struct Loading {
    /// Data is dear.
    pub sparing: bool,
    /// Since when the current track is open, while only its first seconds are loaded.
    first: Option<Instant>,
    /// Where the music goes on once it is loaded up to there, in ms.
    target: Option<u64>,
    /// Where in the track the open stream begins, in ms, if the server has left out what is before.
    begins: u64,
    /// The same for the stream that is being opened to go elsewhere in the current track.
    opening: Option<u64>,
}

impl Loading {
    /// For mpv's `loadfile`, each with a comma in front.
    pub fn options(&self) -> String {
        if !self.sparing {
            return String::new();
        }
        let pieces = format!("request_size={PIECE},initial_request_size={FIRST_PIECE}");
        format!(",cache-secs={FIRST},stream-lavf-o=%{}%{pieces}", pieces.len())
    }

    /// The current track is opened again, from there on.
    pub fn open_at(&mut self, ms: u64) {
        self.closed();
        self.opening = Some(ms);
    }

    /// A stream is open. Returns whether it is another track.
    pub fn opened(&mut self) -> bool {
        let opening = self.opening.take();
        self.closed();
        self.first = self.sparing.then(Instant::now);
        self.begins = opening.unwrap_or(0);
        opening.is_none()
    }

    pub fn closed(&mut self) {
        *self = Self { sparing: self.sparing, ..Self::default() };
    }

    pub fn begins(&self) -> u64 {
        self.begins
    }

    /// Call it now and then while music plays.
    pub fn listening(&mut self, mpv: &Mpv) {
        if self.first.take_if(|since| since.elapsed() >= LISTENS).is_some() {
            ahead(mpv, LATER);
        }
    }

    /// Returns whether it is for the current track, too.
    pub fn spare(&mut self, mpv: &Mpv, on: bool) -> bool {
        let changed = on != self.sparing;
        self.sparing = on;
        if changed {
            self.first = None;
            ahead(mpv, if on { LATER } else { ALL });
        }
        changed
    }

    /// Where the music goes on, while it can't yet.
    pub fn target(&self) -> Option<u64> {
        self.target.or(self.opening)
    }

    /// The music is silent until more of it is loaded.
    pub fn waits(&self) -> bool {
        self.target.is_some()
    }

    /// How to get there. In music that is made smaller while it is sent, nobody can seek. If the server
    /// can't start in the middle, everything up to there is loaded first.
    pub fn way(&mut self, mpv: &Mpv, ms: u64, has_parts: bool) -> Way {
        self.target = None;
        if ms < self.begins {
            return Way::OpenAgain;
        }
        if !mpv.get_property("partially-seekable").unwrap_or(false) {
            return Way::Now;
        }
        let loaded = self.loaded(mpv);
        if has_parts && !loaded.all && ms > loaded.end + NEAR {
            return Way::OpenAgain;
        }
        let way = loaded.way(ms);
        if way == Way::Wait {
            self.target = Some(ms);
            self.first = None;
            ahead(mpv, ALL);
        }
        way
    }

    /// Where to go now on the way to the target: there, or as far as there is music. mpv has stopped
    /// loading then: it has no room for more, or it had enough and doesn't look again while it is paused.
    pub fn next_step(&mut self, mpv: &Mpv) -> Option<u64> {
        let target = self.target?;
        let loaded = self.loaded(mpv);
        if loaded.way(target) == Way::Wait {
            return loaded.idle.then_some(loaded.end);
        }
        self.target = None;
        if self.sparing {
            ahead(mpv, LATER);
        }
        Some(target)
    }

    fn loaded(&self, mpv: &Mpv) -> Loaded {
        let loaded = Loaded::read(mpv);
        Loaded { start: loaded.start + self.begins, end: loaded.end + self.begins, ..loaded }
    }
}

#[derive(Debug, PartialEq)]
pub enum Way {
    Now,
    /// [`Loading::next_step`] says when.
    Wait,
    /// It isn't kept any more, or the server had better start there.
    OpenAgain,
}

/// What mpv has of a stream, in ms.
#[derive(Debug, Default)]
struct Loaded {
    start: u64,
    end: u64,
    /// The stream ends there.
    all: bool,
    /// Nothing more is loaded for now.
    idle: bool,
}

impl Loaded {
    fn read(mpv: &Mpv) -> Self {
        let state: String = mpv.get_property("demuxer-cache-state").unwrap_or_default();
        Self::parse(&state).unwrap_or_default()
    }

    fn parse(state: &str) -> Option<Self> {
        let state: Value = serde_json::from_str(state).ok()?;
        let ms = |v: &Value| v.as_f64().map(|seconds| (seconds.max(0.0) * 1000.0) as u64);
        // The last one is where it plays, unless somebody has gone elsewhere; Kokum's streams have one.
        let range = state["seekable-ranges"].as_array()?.last()?;
        Some(Self {
            start: ms(&range["start"])?,
            end: ms(&range["end"])?,
            all: state["eof"].as_bool().unwrap_or(false),
            idle: state["idle"].as_bool().unwrap_or(false),
        })
    }

    fn way(&self, ms: u64) -> Way {
        if ms < self.start {
            Way::OpenAgain
        } else if ms <= self.end || self.all {
            Way::Now
        } else {
            Way::Wait
        }
    }
}

/// Holds for the current track only, if it was opened with a limit.
fn ahead(mpv: &Mpv, seconds: u32) {
    try_mpv("cache-secs", mpv.set_property("cache-secs", i64::from(seconds)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seek_waits_only_for_what_can_still_come() {
        let state =
            |eof| format!(r#"{{"eof":{eof},"idle":true,"seekable-ranges":[{{"start":30.0,"end":60.5}}]}}"#);
        let loaded = Loaded::parse(&state(false)).unwrap();
        assert_eq!((loaded.start, loaded.end, loaded.idle), (30_000, 60_500, true));
        assert_eq!(loaded.way(10_000), Way::OpenAgain);
        assert_eq!(loaded.way(45_000), Way::Now);
        assert_eq!(loaded.way(90_000), Way::Wait);
        assert_eq!(Loaded::parse(&state(true)).unwrap().way(90_000), Way::Now);
        // Nothing is there yet.
        assert_eq!(Loaded::default().way(5000), Way::Wait);
    }
}
