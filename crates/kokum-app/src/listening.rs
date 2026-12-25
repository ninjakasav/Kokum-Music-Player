//! How much of the current track was heard, and whether that counts as playing or as skipping it.

use kokum_core::LibraryTrack;

/// A play counts after half the track or four minutes, as scrobblers do.
const PLAYED_MS: u64 = 4 * 60 * 1000;
/// Who leaves a track earlier than this doesn't want more like it; Autoplay learns from that.
const SKIPPED_MS: u64 = 20 * 1000;
/// Positions come a few times per second. A larger step is a jump, and wasn't heard.
const STEP_MS: u64 = 2000;

/// The current track, and what was heard of it. Empty while there is none.
#[derive(Default)]
pub struct Listening {
    track: Option<LibraryTrack>,
    position_ms: u64,
    heard_ms: u64,
    counted: bool,
    /// The queue is over, and would begin its last track again.
    ended: bool,
}

impl Listening {
    /// The track begins, or waits to go on from `ms`.
    pub fn to(track: LibraryTrack, ms: u64) -> Self {
        Self { track: Some(track), position_ms: ms, ..Self::default() }
    }

    pub fn track(&self) -> Option<&LibraryTrack> {
        self.track.as_ref()
    }

    pub fn id(&self) -> Option<i64> {
        self.track.as_ref().map(|t| t.id)
    }

    /// The station, if it is one.
    pub fn station(&self) -> Option<&LibraryTrack> {
        self.track().filter(|t| t.is_radio())
    }

    /// The track, unless it is a radio station.
    pub fn song(&self) -> Option<&LibraryTrack> {
        self.track().filter(|t| !t.is_radio())
    }

    /// The same track with newer details.
    pub fn update(&mut self, track: LibraryTrack) {
        self.track = Some(track);
    }

    /// Returns whether it is about the current track.
    pub fn set_favorite(&mut self, id: i64, favorite: bool) -> bool {
        let track = self.track.as_mut().filter(|t| t.id == id);
        track.map(|t| t.favorite = favorite).is_some()
    }

    pub fn position_ms(&self) -> u64 {
        self.position_ms
    }

    /// Where to go on after a restart of Kokum.
    pub fn resume_ms(&self) -> u64 {
        if self.ended { 0 } else { self.position_ms }
    }

    /// The queue ended with this track.
    pub fn end(&mut self) {
        self.ended = true;
    }

    /// Notes the new position. Returns the track once, when it counts as played.
    pub fn moved(&mut self, ms: u64, duration_ms: u64) -> Option<LibraryTrack> {
        let step = ms.saturating_sub(self.position_ms);
        self.position_ms = ms;
        if step < STEP_MS {
            self.heard_ms += step;
        }
        // Without a duration it is live.
        if self.counted || duration_ms == 0 || self.heard_ms < PLAYED_MS.min(duration_ms / 2) {
            return None;
        }
        self.counted = true;
        self.track.clone()
    }

    /// The track, if leaving it now means that the user didn't want it.
    pub fn skipped(&self) -> Option<i64> {
        self.id().filter(|_| !self.counted && self.heard_ms < SKIPPED_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1000;

    fn listening(id: i64) -> Listening {
        Listening::to(LibraryTrack { id, ..LibraryTrack::default() }, 0)
    }

    /// Plays from one second to another, and returns when the track counted as played.
    fn play(listening: &mut Listening, seconds: std::ops::RangeInclusive<u64>, duration: u64) -> Vec<u64> {
        seconds.filter(|s| listening.moved(s * SECOND, duration * SECOND).is_some()).collect()
    }

    #[test]
    fn a_play_counts_once_after_half_the_track_or_four_minutes() {
        assert_eq!(play(&mut listening(1), 0..=200, 200), [100]);
        assert_eq!(play(&mut listening(1), 0..=1200, 1200), [240]);
    }

    #[test]
    fn jumping_ahead_is_not_listening() {
        let mut track = listening(1);
        assert!(play(&mut track, 0..=10, 200).is_empty());
        assert!(play(&mut track, 150..=200, 200).is_empty());
        // Going back and hearing it does count: 10, 50 and 40 seconds.
        assert_eq!(play(&mut track, 20..=100, 200), [60]);
    }

    #[test]
    fn a_restored_track_begins_to_count_where_it_goes_on() {
        let mut track = Listening::to(LibraryTrack::default(), 90 * SECOND);
        assert_eq!(play(&mut track, 90..=200, 200), [190]);
    }

    #[test]
    fn live_streams_never_count() {
        assert!(play(&mut listening(-1), 0..=1000, 0).is_empty());
    }

    #[test]
    fn a_track_is_skipped_only_when_left_early() {
        assert_eq!(Listening::default().skipped(), None);
        let mut track = listening(7);
        assert_eq!(track.skipped(), Some(7));
        play(&mut track, 0..=19, 200);
        assert_eq!(track.skipped(), Some(7));
        play(&mut track, 20..=20, 200);
        assert_eq!(track.skipped(), None);
        // A short one was heard, though not for long.
        let mut short = listening(8);
        assert_eq!(play(&mut short, 0..=10, 20), [10]);
        assert_eq!(short.skipped(), None);
    }

    #[test]
    fn a_queue_that_ended_begins_its_last_track_again() {
        let mut track = listening(1);
        play(&mut track, 0..=30, 200);
        assert_eq!((track.position_ms(), track.resume_ms()), (30 * SECOND, 30 * SECOND));
        track.end();
        assert_eq!((track.position_ms(), track.resume_ms()), (30 * SECOND, 0));
    }

    #[test]
    fn a_favorite_changes_only_the_current_track() {
        let mut track = listening(1);
        assert!(!track.set_favorite(2, true));
        assert!(!track.track().unwrap().favorite);
        assert!(track.set_favorite(1, true));
        assert!(track.track().unwrap().favorite);
    }
}
