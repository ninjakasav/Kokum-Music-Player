//! Turns measured levels into the visualizer's movement and shapes.

use std::fmt::Write;
use std::time::{Duration, Instant};

use kokum_player::{BANDS, Levels};

/// Between two frames.
pub const FRAME: Duration = Duration::from_millis(33);
/// The range that is shown, in dB below the loudest recent band.
const RANGE: f32 = 34.0;
/// Anything quieter counts as silence.
const FLOOR: f32 = -62.0;
/// Music has less energy towards the top; this much is added per band, in dB.
const TILT: f32 = 0.9;
/// Makes beats stand out: most of the time, songs stay in the upper part of the range.
const CONTRAST: f32 = 1.9;
/// Without new levels for this long, it sinks.
const PATIENCE: Duration = Duration::from_millis(200);
/// Points along a wave.
const POINTS: usize = 24;

pub struct Visual {
    target: [f32; BANDS],
    /// From 0 to 1.
    shown: [f32; BANDS],
    /// The loudest band lately. Quiet songs move as much as loud ones, at any volume.
    peak: f32,
    phase: f32,
    heard: Option<Instant>,
}

impl Default for Visual {
    fn default() -> Self {
        Self { target: [0.0; BANDS], shown: [0.0; BANDS], peak: FLOOR + RANGE, phase: 0.0, heard: None }
    }
}

impl Visual {
    pub fn hear(&mut self, levels: &Levels, now: Instant) {
        let tilted: Levels = std::array::from_fn(|i| levels[i] + i as f32 * TILT);
        let loudest = tilted.iter().copied().fold(f32::MIN, f32::max);
        // Falls slowly, so that a quiet passage looks quiet.
        self.peak = (self.peak - 0.05).max(loudest).max(FLOOR + RANGE);
        self.target =
            tilted.map(|level| ((level - self.peak + RANGE) / RANGE).clamp(0.0, 1.0).powf(CONTRAST));
        self.heard = Some(now);
    }

    /// Moves on by one frame. False once nothing moves any more.
    pub fn step(&mut self, now: Instant) -> bool {
        if self.heard.is_none_or(|heard| now.duration_since(heard) > PATIENCE) {
            self.heard = None;
            self.target = [0.0; BANDS];
        }
        // Up at once, down gently.
        for (shown, target) in self.shown.iter_mut().zip(self.target) {
            *shown += (target - *shown) * if target > *shown { 0.6 } else { 0.16 };
        }
        self.phase += 0.035;
        let moving = self.heard.is_some() || self.shown.iter().any(|level| *level > 0.004);
        if !moving {
            self.shown = [0.0; BANDS];
        }
        moving
    }

    pub fn levels(&self) -> &[f32; BANDS] {
        &self.shown
    }

    /// An SVG path that fills the area below one of three waves.
    pub fn wave(&self, layer: usize, width: f32, height: f32) -> String {
        let mut soft = self.shown;
        for _ in 0..3 {
            let last = soft;
            soft = std::array::from_fn(|i| {
                (last[i.saturating_sub(1)] + 2.0 * last[i] + last[(i + 1).min(BANDS - 1)]) / 4.0
            });
        }
        let layer = layer as f32;
        let y = |point: usize| {
            let x = point as f32 / POINTS as f32;
            // Each layer looks at a slightly different place, which drifts.
            let drift = 0.05 * (self.phase * (0.7 + 0.25 * layer) + layer * 2.1).sin();
            let at = (x + drift).clamp(0.0, 1.0) * (BANDS - 1) as f32;
            let (band, part) = (at as usize, at.fract());
            let part = part * part * (3.0 - 2.0 * part);
            let level = soft[band] + (soft[(band + 1).min(BANDS - 1)] - soft[band]) * part;
            let ripple =
                1.0 + 0.16 * (x * (9.0 + 3.0 * layer) + self.phase * (1.6 - 0.5 * layer) + layer).sin();
            height * (1.0 - (level * ripple * (1.0 - 0.2 * layer)).clamp(0.0, 1.0))
        };
        let step = width / POINTS as f32;
        let mut path = format!("M 0 {height:.1} L 0 {:.1}", y(0));
        for i in 0..POINTS {
            // Catmull-Rom: the slope at a point follows its neighbours.
            let (before, from, to, after) = (y(i.saturating_sub(1)), y(i), y(i + 1), y((i + 2).min(POINTS)));
            let x = i as f32 * step;
            let _ = write!(
                path,
                " C {:.1} {:.1} {:.1} {:.1} {:.1} {to:.1}",
                x + step / 3.0,
                (from + (to - before) / 6.0).min(height),
                x + step * 2.0 / 3.0,
                (to - (after - from) / 6.0).min(height),
                x + step
            );
        }
        let _ = write!(path, " L {width:.1} {height:.1} Z");
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_rises_with_the_music_and_settles_after_it() {
        let mut visual = Visual::default();
        let mut now = Instant::now();
        assert!(!visual.step(now));
        let mut levels = [-90.0; BANDS];
        levels[3] = -20.0;
        for _ in 0..10 {
            now += FRAME;
            visual.hear(&levels, now);
            assert!(visual.step(now));
        }
        assert!(visual.levels()[3] > 0.95 && visual.levels()[10] == 0.0, "{:?}", visual.levels());
        let frames = (0..200).take_while(|_| {
            now += FRAME;
            visual.step(now)
        });
        assert!((10..90).contains(&frames.count()));
        assert_eq!(visual.levels(), &[0.0; BANDS]);
    }

    #[test]
    fn quiet_songs_move_too_but_silence_does_not() {
        let mut visual = Visual::default();
        let now = Instant::now();
        visual.hear(&[-120.0; BANDS], now);
        assert_eq!(visual.target, [0.0; BANDS]);
        visual.hear(&std::array::from_fn(|i| -40.0 - i as f32 * TILT), now);
        assert!(visual.target.iter().all(|t| *t > 0.3), "{:?}", visual.target);
    }

    #[test]
    fn waves_stay_inside_their_area() {
        let visual = Visual { shown: [1.0; BANDS], ..Visual::default() };
        for layer in 0..3 {
            let path = visual.wave(layer, 340.0, 200.0);
            let numbers: Vec<f32> = path.split_whitespace().filter_map(|w| w.parse().ok()).collect();
            assert!(numbers.iter().all(|n| (-12.0..=341.0).contains(n)), "{path}");
            assert!(path.starts_with("M 0 200.0") && path.ends_with('Z'));
        }
    }
}
