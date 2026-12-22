//! The accent color, and the variants of it that stay readable.

use slint::Color;

pub type Rgb = [u8; 3];

/// Name and code. The first is the design's.
pub const PRESETS: [(&str, &str); 8] = [
    ("Violet", "#7c6cff"),
    ("Blue", "#4f8cff"),
    ("Cyan", "#22b8cf"),
    ("Green", "#34c77b"),
    ("Amber", "#f5a524"),
    ("Orange", "#ff7a45"),
    ("Red", "#f2555a"),
    ("Pink", "#ec5fa8"),
];

/// About what the panels look like behind text.
const BACKGROUND: Rgb = [0x32, 0x28, 0x46];
const DARK: Rgb = [0x16, 0x16, 0x20];
const WHITE: Rgb = [255; 3];
/// What the design's own color has on that background, rounded down.
const TEXT_CONTRAST: f32 = 3.2;
/// White icons are kept down to this; the design is white on color.
const ICON_CONTRAST: f32 = 2.2;

/// `#rrggbb` or `#rgb`, also without the `#`.
pub fn parse(text: &str) -> Option<Rgb> {
    let hex = text.trim().trim_start_matches('#');
    let digits: Vec<u8> = hex.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    match digits[..] {
        [r, g, b] => Some([r * 17, g * 17, b * 17]),
        [a, b, c, d, e, f] => Some([a * 16 + b, c * 16 + d, e * 16 + f]),
        _ => None,
    }
}

pub fn code([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn color([r, g, b]: Rgb) -> Color {
    Color::from_rgb_u8(r, g, b)
}

/// For text and icons on the panels: as light as it must be.
pub fn readable(accent: Rgb) -> Rgb {
    let mix = |part: u32| accent.map(|c| (u32::from(c) + (255 - u32::from(c)) * part / 20) as u8);
    (0..=20).map(mix).find(|c| contrast(*c, BACKGROUND) >= TEXT_CONTRAST).unwrap_or(WHITE)
}

/// For icons and text on the accent color itself.
pub fn on(accent: Rgb) -> Rgb {
    if contrast(WHITE, accent) >= ICON_CONTRAST { WHITE } else { DARK }
}

/// As WCAG defines it, from 1 to 21.
fn contrast(a: Rgb, b: Rgb) -> f32 {
    let light = |color: Rgb| {
        let [r, g, b] = color.map(|c| {
            let c = f32::from(c) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(parse(" #7C6cff "), Some([0x7c, 0x6c, 0xff]));
        assert_eq!(parse("f80"), Some([0xff, 0x88, 0]));
        for bad in ["", "#", "#12345", "#gggggg", "red", "#1234567", "é12"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert!(PRESETS.iter().all(|(_, c)| parse(c).map(code).as_deref() == Some(*c)));
    }

    #[test]
    fn every_color_stays_readable() {
        // The design's color is used as it is.
        let violet = parse(PRESETS[0].1).unwrap();
        assert_eq!((readable(violet), on(violet)), (violet, WHITE));
        for accent in [[0; 3], [0, 0, 255], [40, 20, 60], [255, 255, 0], WHITE, [128; 3]] {
            assert!(contrast(readable(accent), BACKGROUND) >= TEXT_CONTRAST, "{accent:?}");
            assert!(contrast(on(accent), accent) >= ICON_CONTRAST, "{accent:?}");
        }
        assert_eq!(on([255, 255, 0]), DARK);
    }
}
