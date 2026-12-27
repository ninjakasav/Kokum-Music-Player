//! The equalizer's presets, and how its settings are saved.

use kokum_player::{EQ_BANDS, EQ_RANGE, Gains, frequency};
use serde::{Deserialize, Serialize};

/// What the preferences and the user call them. A name that was released never changes.
#[rustfmt::skip]
pub const PRESETS: [(&str, &str, Gains); 11] = [
    ("flat",       "Flat",           [0.0; EQ_BANDS]),
    ("bass",       "More Bass",      [6.0, 5.5, 4.5, 2.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("less-bass",  "Less Bass",      [-6.0, -5.5, -4.5, -2.5, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("treble",     "More Treble",    [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 4.0, 5.0, 5.5]),
    ("less-treble", "Less Treble",   [0.0, 0.0, 0.0, 0.0, 0.0, -0.5, -2.0, -4.0, -5.0, -5.5]),
    ("voices",     "Voices",         [-4.0, -3.0, -1.5, 0.0, 1.5, 3.0, 3.5, 2.5, 0.5, -1.0]),
    ("rock",       "Rock",           [4.0, 3.5, 2.0, 0.0, -1.0, -0.5, 1.0, 2.5, 3.5, 3.5]),
    ("electronic", "Electronic",     [5.0, 4.5, 2.0, 0.0, -1.5, 0.0, 0.5, 1.5, 3.5, 4.0]),
    ("jazz",       "Jazz",           [2.5, 2.0, 1.0, 1.5, -1.0, -1.0, 0.0, 1.0, 2.0, 2.5]),
    ("classical",  "Classical",      [2.5, 2.0, 1.0, 0.5, 0.0, 0.0, -0.5, 0.5, 1.5, 2.0]),
    ("quiet",      "Quiet Listening", [6.0, 4.5, 2.5, 0.5, 0.0, 0.0, 0.5, 1.5, 3.0, 4.0]),
];
const OWN: &str = "own";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Equalizer {
    pub on: bool,
    /// Its place in [`PRESETS`]; `None` for the user's own setting.
    preset: Option<usize>,
    own: Gains,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    on: bool,
    preset: String,
    own: Vec<f32>,
}

impl Default for Saved {
    fn default() -> Self {
        Self { on: false, preset: PRESETS[0].0.into(), own: Vec::new() }
    }
}

fn tidy(gain: f32) -> f32 {
    // In halves.
    (gain.clamp(-EQ_RANGE, EQ_RANGE) * 2.0).round() / 2.0
}

impl Equalizer {
    pub fn read(text: Option<&str>) -> Self {
        let saved: Saved = text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
        let mut own = [0.0; EQ_BANDS];
        for (band, gain) in own.iter_mut().zip(saved.own) {
            *band = tidy(gain);
        }
        let place = PRESETS.iter().position(|(name, ..)| *name == saved.preset);
        // A preset of a newer version is flat here.
        let preset = if saved.preset == OWN { None } else { place.or(Some(0)) };
        Self { on: saved.on, preset, own }
    }

    pub fn write(&self) -> String {
        let preset = self.preset.map_or(OWN, |p| PRESETS[p].0).into();
        serde_json::to_string(&Saved { on: self.on, preset, own: self.own.to_vec() }).unwrap_or_default()
    }

    /// The presets' titles, then the one of the user's own setting.
    pub fn titles() -> impl Iterator<Item = &'static str> {
        PRESETS.iter().map(|(_, title, _)| *title).chain(["Custom"])
    }

    /// The chosen one of [`Self::titles`].
    pub fn row(&self) -> usize {
        self.preset.unwrap_or(PRESETS.len())
    }

    pub fn choose(&mut self, row: usize) {
        self.preset = Some(row).filter(|row| *row < PRESETS.len());
    }

    /// The sliders' places, also while it is off.
    pub fn shown(&self) -> Gains {
        self.preset.map_or(self.own, |p| PRESETS[p].2)
    }

    /// What the player gets.
    pub fn gains(&self) -> Gains {
        if self.on { self.shown() } else { [0.0; EQ_BANDS] }
    }

    /// Goes on from the preset, and makes it the user's own. Returns whether anything has changed.
    pub fn set_band(&mut self, band: usize, gain: f32) -> bool {
        let mut gains = self.shown();
        let gain = tidy(gain);
        let Some(place) = gains.get_mut(band).filter(|place| **place != gain) else { return false };
        *place = gain;
        self.own = gains;
        self.preset = None;
        true
    }
}

/// Such as "250" and "4k", in Hz.
pub fn band_name(band: usize) -> String {
    let hz = frequency(band);
    if hz >= 1000.0 { format!("{}k", (hz / 1000.0).round()) } else { hz.floor().to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_within_reach() {
        for (name, _, gains) in PRESETS {
            assert!(gains.iter().all(|g| *g == tidy(*g)), "{name}");
            assert!(name != OWN && PRESETS.iter().filter(|p| p.0 == name).count() == 1, "{name}");
        }
    }

    #[test]
    fn moving_a_band_goes_on_from_the_preset() {
        let mut equalizer = Equalizer::read(None);
        assert_eq!((equalizer.row(), equalizer.gains()), (0, [0.0; EQ_BANDS]));
        equalizer.choose(1);
        // It is still off.
        assert_eq!(equalizer.gains(), [0.0; EQ_BANDS]);
        equalizer.on = true;
        assert_eq!(equalizer.gains(), PRESETS[1].2);
        assert!(!equalizer.set_band(0, 6.1));
        assert_eq!(equalizer.row(), 1);
        assert!(equalizer.set_band(9, -99.0));
        assert_eq!(equalizer.row(), PRESETS.len());
        assert_eq!((equalizer.gains()[0], equalizer.gains()[9]), (6.0, -12.0));
        // A preset in between doesn't lose it.
        let own = equalizer.gains();
        equalizer.choose(3);
        equalizer.choose(PRESETS.len());
        assert_eq!(equalizer.gains(), own);
        assert!(!equalizer.set_band(10, 1.0));
    }

    #[test]
    fn settings_survive_saving_and_reading() {
        let mut equalizer = Equalizer::read(None);
        for row in 0..Equalizer::titles().count() {
            equalizer.choose(row);
            equalizer.on = !equalizer.on;
            assert_eq!(Equalizer::read(Some(&equalizer.write())), equalizer);
        }
        equalizer.set_band(4, 3.5);
        assert_eq!(Equalizer::read(Some(&equalizer.write())), equalizer);
        assert_eq!(Equalizer::read(Some("nonsense")), Equalizer::read(None));
        let newer = Equalizer::read(Some(r#"{"on": true, "preset": "cave", "own": [99, 1]}"#));
        assert_eq!((newer.row(), newer.own[0], newer.own[1]), (0, 12.0, 1.0));
    }

    #[test]
    fn bands_have_short_names() {
        let names: Vec<_> = (0..EQ_BANDS).map(band_name).collect();
        assert_eq!(names, ["31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"]);
    }
}
