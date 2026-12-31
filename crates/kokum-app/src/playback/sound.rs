//! How the user wants it to sound, as far as that has to be right without a window.

use kokum_player::ReplayGain;

use super::Playback;
use crate::GainMode;
use crate::choice::Choice;
use crate::equalizer::Equalizer;

/// The preferences' names.
pub const GAIN: &str = "replay-gain";
pub const EQUALIZER: &str = "equalizer";

pub fn replay_gain(mode: GainMode) -> ReplayGain {
    match mode {
        GainMode::Track => ReplayGain::Track,
        GainMode::Album => ReplayGain::Album,
        GainMode::Off => ReplayGain::Off,
    }
}

impl Playback {
    /// As it was before the restart.
    pub(super) fn restore_sound(&self) {
        let mode = GainMode::named(self.saved(GAIN).as_deref());
        self.player().set_replay_gain(replay_gain(mode));
        self.player().set_equalizer(Equalizer::read(self.saved(EQUALIZER).as_deref()).gains());
    }
}
