//! An equalizer with ten bands, an octave each.

use std::f32::consts::{LN_2, PI, TAU};

pub const EQ_BANDS: usize = 10;
/// In dB, from the lowest band to the highest. All of them zero is no equalizer at all.
pub type Gains = [f32; EQ_BANDS];
/// How far a band goes up and down, in dB.
pub const EQ_RANGE: f32 = 12.0;

/// What mpv's commands call the filter.
pub const LABEL: &str = "eq";
/// Below these, the highest bands would lie beyond what the sound can hold. Radio stations go there.
const RATES: &str = "44100|48000|88200|96000|176400|192000";

/// The middle of a band, in Hz.
#[must_use]
pub fn frequency(band: usize) -> f32 {
    31.25 * 2f32.powi(band as i32)
}

pub fn is_flat(gains: &Gains) -> bool {
    gains.iter().all(|g| g.abs() < 0.05)
}

/// For mpv's `af`.
pub fn filter(gains: &Gains) -> Option<String> {
    if is_flat(gains) {
        return None;
    }
    let mut text = format!("@{LABEL}:lavfi=[aformat=sample_rates={RATES},volume@pre={:.2}dB", preamp(gains));
    for (band, gain) in gains.iter().enumerate() {
        text += &format!(",equalizer@b{band}=f={}:t=o:w=1:g={gain:.2}", frequency(band));
    }
    Some(text + "]")
}

/// Turns the running filter from one setting into another: command, value and target of each step.
pub fn changes(from: &Gains, to: &Gains) -> Vec<(&'static str, String, String)> {
    let bands = (0..EQ_BANDS).filter(|&b| (from[b] - to[b]).abs() > f32::EPSILON);
    let mut steps: Vec<_> =
        bands.map(|b| ("g", format!("{:.2}", to[b]), format!("equalizer@b{b}"))).collect();
    let (before, after) = (preamp(from), preamp(to));
    if (before - after).abs() > f32::EPSILON {
        let step = ("volume", format!("{after:.2}dB"), "volume@pre".to_owned());
        // Quieter first and louder last, so that nothing is too loud in between.
        let place = if after < before { 0 } else { steps.len() };
        steps.insert(place, step);
    }
    steps
}

/// How much quieter everything must be, in dB, so that the loudest part of a full recording still fits.
/// Neighboring bands add up.
fn preamp(gains: &Gains) -> f32 {
    // From 20 Hz to 20 kHz, in twelfths of an octave.
    let steps = (0..120).map(|step| 20.0 * 2f32.powf(step as f32 / 12.0));
    let loudest = steps.map(|f| (0..EQ_BANDS).map(|b| response(b, gains[b], f)).sum::<f32>());
    -loudest.fold(0.0, f32::max)
}

/// What one band does at a frequency, in dB; the same calculation as in ffmpeg's filter.
fn response(band: usize, gain: f32, at: f32) -> f32 {
    const RATE: f32 = 48_000.0;
    let middle = TAU * frequency(band) / RATE;
    let width = middle.sin() * (LN_2 / 2.0 * middle / middle.sin()).sinh();
    let strength = 10f32.powf(gain / 40.0);
    let turn = (TAU * at / RATE).min(PI);
    let size = |first: f32, last: f32| {
        let half = -2.0 * middle.cos();
        let real = first + half * turn.cos() + last * (2.0 * turn).cos();
        let imaginary = half * turn.sin() + last * (2.0 * turn).sin();
        real.hypot(imaginary)
    };
    let above = size(1.0 + width * strength, 1.0 - width * strength);
    let below = size(1.0 + width / strength, 1.0 - width / strength);
    20.0 * (above / below).log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAT: Gains = [0.0; EQ_BANDS];

    fn with(band: usize, gain: f32) -> Gains {
        let mut gains = FLAT;
        gains[band] = gain;
        gains
    }

    #[test]
    fn flat_needs_no_filter() {
        assert_eq!(filter(&FLAT), None);
        assert_eq!(filter(&with(3, 0.01)), None);
        let text = filter(&with(5, -6.0)).unwrap();
        assert!(text.starts_with("@eq:lavfi=[aformat="), "{text}");
        assert!(text.contains("volume@pre=-0.00dB") || text.contains("volume@pre=0.00dB"), "{text}");
        assert!(text.contains("equalizer@b5=f=1000:t=o:w=1:g=-6.00"), "{text}");
        assert!(text.ends_with("equalizer@b9=f=16000:t=o:w=1:g=0.00]"), "{text}");
    }

    #[test]
    fn a_band_does_what_it_says_in_its_middle() {
        for band in 0..EQ_BANDS {
            for gain in [-12.0, 6.0] {
                let there = response(band, gain, frequency(band));
                assert!((there - gain).abs() < 0.05, "band {band}: {there}");
            }
        }
        // Two octaves away, little is left.
        assert!(response(5, 12.0, 4000.0).abs() < 1.5);
    }

    #[test]
    fn boosts_make_room() {
        assert!((preamp(&with(5, 6.0)) + 6.0).abs() < 0.1);
        assert_eq!(preamp(&with(5, -6.0)), 0.0);
        // Together, neighbors reach further than each of them.
        let both = preamp(&[0.0, 0.0, 0.0, 0.0, 6.0, 6.0, 0.0, 0.0, 0.0, 0.0]);
        assert!((-10.0..-6.5).contains(&both), "{both}");
    }

    #[test]
    fn only_changes_are_sent() {
        let steps =
            |from, to| changes(&from, &to).into_iter().map(|(_, _, target)| target).collect::<Vec<_>>();
        assert!(steps(FLAT, FLAT).is_empty());
        assert_eq!(steps(with(2, -3.0), with(2, -5.0)), ["equalizer@b2"]);
        // Room is made before a boost, and given back after one.
        assert_eq!(steps(with(2, 3.0), with(2, 5.0)), ["volume@pre", "equalizer@b2"]);
        assert_eq!(steps(with(2, 5.0), with(2, 3.0)), ["equalizer@b2", "volume@pre"]);
    }
}
