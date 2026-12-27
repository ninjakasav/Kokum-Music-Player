//! Surround fill as Settings shows it and as it is saved.

use std::collections::{BTreeMap, HashMap};

use kokum_player::{Fill, FillChoice, Layout, Speakers};
use serde::{Deserialize, Serialize};

use crate::FillMode;
use crate::choice::Choice;

/// How loud the added speakers can be, in dB.
pub const LEVELS: [i8; 5] = [0, -3, -6, -9, -12];

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    choice: String,
    level: i8,
    subwoofer: bool,
    confirmed: bool,
}

/// By the outputs' names.
pub type Fills = HashMap<String, Fill>;

pub fn read(text: &str) -> Fills {
    let saved: BTreeMap<String, Saved> = serde_json::from_str(text).unwrap_or_else(|e| {
        log::warn!("the settings for surround fill can't be read: {e}");
        BTreeMap::new()
    });
    let fill = |s: Saved| Fill {
        choice: choice(FillMode::named(Some(&s.choice))),
        level: f32::from(s.level),
        subwoofer: s.subwoofer,
        confirmed: s.confirmed,
    };
    saved.into_iter().map(|(name, s)| (name, fill(s))).collect()
}

pub fn write(fills: &Fills) -> String {
    let saved = |f: &Fill| Saved {
        choice: mode(f.choice).name().into(),
        level: LEVELS[level_row(f.level)],
        subwoofer: f.subwoofer,
        confirmed: f.confirmed,
    };
    let all: BTreeMap<_, _> = fills.iter().map(|(name, fill)| (name, saved(fill))).collect();
    serde_json::to_string(&all).unwrap_or_default()
}

/// The place in [`LEVELS`] that comes closest.
pub fn level_row(level: f32) -> usize {
    let distance = |row: &usize| (f32::from(LEVELS[*row]) - level).abs();
    (0..LEVELS.len()).min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(0)
}

pub fn choice(mode: FillMode) -> FillChoice {
    match mode {
        FillMode::Off => FillChoice::Off,
        FillMode::Automatic => FillChoice::Automatic,
        FillMode::Quad => FillChoice::Fixed(Layout::Quad),
        FillMode::Surround51 => FillChoice::Fixed(Layout::Surround51),
        FillMode::Surround71 => FillChoice::Fixed(Layout::Surround71),
    }
}

pub fn mode(choice: FillChoice) -> FillMode {
    match choice {
        FillChoice::Off => FillMode::Off,
        FillChoice::Automatic => FillMode::Automatic,
        FillChoice::Fixed(Layout::Quad) => FillMode::Quad,
        FillChoice::Fixed(Layout::Surround51) => FillMode::Surround51,
        FillChoice::Fixed(Layout::Surround71) => FillMode::Surround71,
    }
}

/// What is known about an output, such as "AV Receiver: 5.1 detected".
pub fn found(speakers: &Speakers) -> String {
    let what = match speakers.channels {
        None => "speakers not detected".into(),
        Some(1) => "mono detected".into(),
        Some(2) => "stereo detected".into(),
        Some(all) => {
            let low = usize::from(speakers.subwoofer);
            format!("{}.{low} detected", all - low)
        }
    };
    format!("{}: {what}", speakers.label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_saving_and_reading() {
        let mut fills = Fills::new();
        for (i, mode) in
            [FillMode::Off, FillMode::Automatic, FillMode::Quad, FillMode::Surround51, FillMode::Surround71]
                .into_iter()
                .enumerate()
        {
            assert_eq!(super::mode(choice(mode)), mode);
            let level = f32::from(LEVELS[i]);
            let fill = Fill { choice: choice(mode), level, subwoofer: i == 1, confirmed: i == 2 };
            fills.insert(format!("output {i}"), fill);
        }
        assert_eq!(read(&write(&fills)), fills);
    }

    #[test]
    fn unknown_settings_leave_the_fill_off() {
        let fills = read(r#"{"a": {"choice": "9.1.6", "level": -3}, "b": {}}"#);
        assert_eq!(fills["a"], Fill { level: -3.0, ..Fill::default() });
        assert_eq!(fills["b"], Fill::default());
        assert!(read("").is_empty());
        assert!(read("[1]").is_empty());
    }

    #[test]
    fn outputs_are_described() {
        let text = |channels, subwoofer| {
            found(&Speakers { label: "AV".into(), channels, subwoofer, ..Speakers::default() })
        };
        assert_eq!(text(Some(6), true), "AV: 5.1 detected");
        assert_eq!(text(Some(8), true), "AV: 7.1 detected");
        assert_eq!(text(Some(5), true), "AV: 4.1 detected");
        assert_eq!(text(Some(4), false), "AV: 4.0 detected");
        assert_eq!(text(Some(2), false), "AV: stereo detected");
        assert_eq!(text(None, false), "AV: speakers not detected");
    }
}
