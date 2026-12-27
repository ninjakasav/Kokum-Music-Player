//! When the sleep timer ends the music.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kokum_core::LibraryTrack;

/// How long the music fades out for, in ms.
const FADE_MS: u64 = 10_000;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum SleepTimer {
    #[default]
    Off,
    /// In ms since 1970. By the clock on the wall, which goes on while the computer sleeps.
    At(u64),
    AfterTrack,
    AfterAlbum,
}

/// What a timer with a time does now.
#[derive(Debug, PartialEq)]
pub enum Step {
    Wait,
    /// How loud the music still is, from 1 to 0.
    Fade(f32),
    End,
}

impl Step {
    /// When to look again.
    pub fn pause(&self) -> Duration {
        Duration::from_millis(if matches!(self, Step::Fade(_)) { 50 } else { 1000 })
    }
}

/// In ms since 1970.
pub fn clock() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

impl SleepTimer {
    pub fn after_minutes(minutes: u64, now: u64) -> Self {
        Self::At(now + minutes * 60_000)
    }

    /// `None` if it doesn't go by time.
    pub fn step(self, now: u64) -> Option<Step> {
        let Self::At(end) = self else { return None };
        Some(match end.saturating_sub(now) {
            0 => Step::End,
            left if left < FADE_MS => Step::Fade(left as f32 / FADE_MS as f32),
            _ => Step::Wait,
        })
    }

    /// Whether the music ends with the current track, which is the first one in the queue. An album is over
    /// when another one follows, whatever comes later.
    pub fn stops_after(self, queue: &[LibraryTrack], repeats_one: bool) -> bool {
        match self {
            Self::Off | Self::At(_) => false,
            Self::AfterTrack => true,
            Self::AfterAlbum => repeats_one || !matches!(queue, [now, next, ..] if same_album(now, next)),
        }
    }

    /// For the button; empty if it is off.
    pub fn text(self, now: u64) -> String {
        match self {
            Self::Off => String::new(),
            Self::At(end) => match end.saturating_sub(now).div_ceil(1000) {
                seconds if seconds < 60 => format!("{seconds} s"),
                seconds => format!("{} min", seconds.div_ceil(60)),
            },
            Self::AfterTrack => "Track".into(),
            Self::AfterAlbum => "Album".into(),
        }
    }
}

fn same_album(a: &LibraryTrack, b: &LibraryTrack) -> bool {
    !a.album.is_empty() && a.source_id == b.source_id && a.album == b.album
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    #[test]
    fn fades_out_and_ends_on_time() {
        let timer = SleepTimer::after_minutes(15, NOW);
        let left = |ms| timer.step(NOW + 15 * 60_000 - ms).unwrap();
        assert_eq!(timer.step(NOW), Some(Step::Wait));
        assert_eq!(left(10_000), Step::Wait);
        assert_eq!(left(5_000), Step::Fade(0.5));
        assert_eq!(left(0), Step::End);
        // The computer slept for an hour.
        assert_eq!(timer.step(NOW + 75 * 60_000), Some(Step::End));
        assert_eq!(SleepTimer::AfterTrack.step(NOW), None);
    }

    #[test]
    fn shows_what_is_left() {
        let timer = SleepTimer::after_minutes(30, NOW);
        let left = |ms| timer.text(NOW + 30 * 60_000 - ms);
        assert_eq!(timer.text(NOW), "30 min");
        assert_eq!(left(29 * 60_000 + 1), "30 min");
        assert_eq!(left(60_000), "1 min");
        assert_eq!(left(59_000), "59 s");
        assert_eq!(left(0), "0 s");
        assert_eq!(SleepTimer::Off.text(NOW), "");
    }

    #[test]
    fn an_album_is_over_when_another_follows() {
        let track = |source_id, album: &str| LibraryTrack {
            source_id,
            album: album.into(),
            ..LibraryTrack::default()
        };
        let stops = |queue: &[LibraryTrack]| SleepTimer::AfterAlbum.stops_after(queue, false);
        // Shuffled or not, its tracks follow each other.
        assert!(!stops(&[track(1, "A"), track(1, "A"), track(1, "B")]));
        assert!(stops(&[track(1, "A"), track(1, "B"), track(1, "A")]));
        assert!(stops(&[track(1, "A"), track(2, "A")]));
        assert!(stops(&[track(1, ""), track(1, "")]));
        assert!(stops(&[track(1, "A")]));
        // It would never end.
        assert!(SleepTimer::AfterAlbum.stops_after(&[track(1, "A"), track(1, "A")], true));
        assert!(SleepTimer::AfterTrack.stops_after(&[track(1, "A"), track(1, "A")], false));
        assert!(!SleepTimer::At(NOW).stops_after(&[track(1, "A")], false));
    }
}
