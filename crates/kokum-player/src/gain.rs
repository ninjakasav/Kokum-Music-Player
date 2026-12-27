//! ReplayGain: makes tracks equally loud, by values that were measured before.

/// Which of the values counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReplayGain {
    Off,
    /// Every track is as loud as the others.
    #[default]
    Track,
    /// Quiet tracks of an album stay quieter than its loud ones.
    Album,
}

impl ReplayGain {
    /// mpv's name for it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Off => "no",
            Self::Track => "track",
            Self::Album => "album",
        }
    }

    /// For mpv's `replaygain-fallback`, which it uses when the stream itself has no value; `known` is
    /// the library's.
    pub(crate) fn fallback(self, known: Option<f32>) -> f32 {
        match (self, known) {
            // mpv would use it even if ReplayGain is off.
            (Self::Off, _) | (_, None) => 0.0,
            // The peak isn't known, so that a louder track might be distorted.
            (_, Some(gain)) => gain.clamp(-60.0, 0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_helps_out_only_when_it_may() {
        assert_eq!(ReplayGain::Track.fallback(Some(-6.5)), -6.5);
        assert_eq!(ReplayGain::Album.fallback(Some(-6.5)), -6.5);
        assert_eq!(ReplayGain::Off.fallback(Some(-6.5)), 0.0);
        assert_eq!(ReplayGain::Track.fallback(None), 0.0);
        assert_eq!(ReplayGain::Track.fallback(Some(4.0)), 0.0);
        assert_eq!(ReplayGain::Track.fallback(Some(-900.0)), -60.0);
    }
}
