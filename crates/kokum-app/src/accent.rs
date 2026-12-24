//! The accent color, and the variants of it that stay readable.

use image::RgbaImage;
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

/// The panel over the window's background, and how much of it there is; `Theme.panel`.
const PANEL: Rgb = [0x12, 0x14, 0x1c];
const PANEL_PART: f32 = 0.75;
/// Colors with less than this are gray.
const COLORFUL: f32 = 0.12;
/// Hues that are told apart.
const HUES: usize = 24;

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
    readable_on(BACKGROUND, accent)
}

fn readable_on(background: Rgb, accent: Rgb) -> Rgb {
    let mix = |part: u32| accent.map(|c| (u32::from(c) + (255 - u32::from(c)) * part / 20) as u8);
    (0..=20).map(mix).find(|c| contrast(*c, background) >= TEXT_CONTRAST).unwrap_or(WHITE)
}

/// The color of a cover that stands out most from the window, whose background is made of `backdrop`.
/// `None` for a cover without colors.
pub fn of_cover(cover: &RgbaImage, backdrop: &RgbaImage) -> Option<Rgb> {
    let (window, lightest) = window(backdrop);
    let (window_hue, window_color) = hue(window);
    // The sum of each hue's colors, the vivid ones counting more, and how much of the cover it has.
    let mut hues = [([0.0f32; 3], 0.0f32, 0.0f32); HUES];
    for pixel in cover.pixels() {
        let rgb = [pixel[0], pixel[1], pixel[2]];
        let (hue, color) = hue(rgb);
        // What is nearly black has a hue only by chance.
        if color < COLORFUL || rgb.iter().all(|c| *c < 40) {
            continue;
        }
        let (sum, weight, count) = &mut hues[(hue * HUES as f32) as usize % HUES];
        (0..3).for_each(|i| sum[i] += f32::from(rgb[i]) * color);
        *weight += color;
        *count += 1.0;
    }
    let total = (cover.width() * cover.height()) as f32;
    let score = |&(sum, weight, count): &([f32; 3], f32, f32)| {
        let share = count / total;
        // Less could be a speck or the edge between two colors.
        if share < 0.01 {
            return None;
        }
        let accent = lighten(sum.map(|s| (s / weight) as u8), lightest);
        let (hue, color) = hue(accent);
        let apart = (hue - window_hue).abs();
        // From 0 to 1; a gray window has no hue to differ from.
        let differs = apart.min(1.0 - apart) * 2.0 * window_color.min(0.3) / 0.3;
        Some((color * (0.35 + differs) * share.powf(0.3) * (1.0 - 0.85 * brown(accent)), accent))
    };
    hues.iter().filter_map(score).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, accent)| accent)
}

/// From 0 to 1. Wood, skin and old paper are on many covers, but make a dull accent: brown, tan and
/// beige are only picked when there is hardly anything else. Vivid orange and gold aren't brown.
fn brown(color: Rgb) -> f32 {
    let (hue, color) = hue(color);
    let degrees = hue * 360.0;
    let ramp = |from: f32, to: f32, at: f32| ((at - from) / (to - from)).clamp(0.0, 1.0);
    let orange = ramp(5.0, 15.0, degrees) * ramp(62.0, 52.0, degrees);
    orange * ramp(0.75, 0.55, color)
}

/// The window's color behind the panel: on average, and where it is lightest.
fn window(backdrop: &RgbaImage) -> (Rgb, Rgb) {
    let behind = |color: [f32; 3]| {
        std::array::from_fn(|i| (color[i] * (1.0 - PANEL_PART) + f32::from(PANEL[i]) * PANEL_PART) as u8)
    };
    let (mut sum, mut lightest) = ([0.0; 3], [0; 3]);
    for pixel in backdrop.pixels() {
        let color = [pixel[0], pixel[1], pixel[2]].map(f32::from);
        (0..3).for_each(|i| sum[i] += color[i]);
        let color = behind(color);
        if luminance(color) > luminance(lightest) {
            lightest = color;
        }
    }
    let count = (backdrop.width() * backdrop.height()).max(1) as f32;
    (behind(sum.map(|s| s / count)), lightest)
}

/// First as bright as the color gets, which keeps it vivid, then lighter.
fn lighten(color: Rgb, background: Rgb) -> Rgb {
    let high = f32::from(color.into_iter().max().unwrap_or(0).max(1));
    let brighter = |part: u8| {
        let to = high + (255.0 - high) * f32::from(part) / 10.0;
        color.map(|c| (f32::from(c) * to / high) as u8)
    };
    let enough = |c: &Rgb| contrast(*c, background) >= TEXT_CONTRAST;
    (0..=10).map(brighter).find(enough).unwrap_or_else(|| readable_on(background, brighter(10)))
}

/// The hue from 0 to 1, and how colorful it is.
fn hue(color: Rgb) -> (f32, f32) {
    let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let range = high - low;
    if range == 0.0 {
        return (0.0, 0.0);
    }
    let sixth = if high == r {
        ((g - b) / range).rem_euclid(6.0)
    } else if high == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    (sixth / 6.0, range)
}

/// For icons and text on the accent color itself.
pub fn on(accent: Rgb) -> Rgb {
    if contrast(WHITE, accent) >= ICON_CONTRAST { WHITE } else { DARK }
}

/// As WCAG defines it, from 1 to 21.
fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

fn luminance(color: Rgb) -> f32 {
    let [r, g, b] = color.map(|c| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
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

    /// Stripes of colors, each as wide as given.
    fn cover(stripes: &[(Rgb, u32)]) -> RgbaImage {
        let width = stripes.iter().map(|s| s.1).sum();
        let row = stripes.iter().flat_map(|&([r, g, b], n)| (0..n).map(move |_| image::Rgba([r, g, b, 255])));
        let row: Vec<_> = row.collect();
        RgbaImage::from_fn(width, 4, |x, _| row[x as usize])
    }

    #[test]
    fn covers_give_a_color_that_stands_out() {
        let of = |stripes: &[(Rgb, u32)]| {
            let cover = cover(stripes);
            of_cover(&cover, &cover)
        };
        // Mostly blue: the orange stands out, but not a speck of it.
        let (blue, orange) = ([20, 60, 160], [230, 120, 30]);
        assert_eq!(of(&[(blue, 90), (orange, 10)]), Some(orange));
        let [r, _, b] = of(&[(blue, 399), (orange, 1)]).unwrap();
        assert!(b > r);
        // Brown is the last resort, however much of it there is.
        let (tan, teal) = ([190, 140, 95], [40, 120, 125]);
        let [r, g, b] = of(&[(tan, 80), ([0; 3], 15), (teal, 5)]).unwrap();
        assert!(r < g && r < b);
        assert_eq!(of(&[(tan, 80), ([0; 3], 20)]), Some(tan));
        assert_eq!((brown(orange), brown(teal), brown([200, 30, 30])), (0.0, 0.0, 0.0));
        assert!([tan, [120, 72, 40], [180, 135, 60]].iter().all(|c| brown(*c) > 0.9));
        // Nothing to pick from.
        assert_eq!(of(&[([0; 3], 5), ([128; 3], 5), (WHITE, 5), ([20, 0, 30], 5)]), None);
        // Always readable on that window.
        for color in [[90, 0, 0], [0, 0, 255], [30, 60, 20], [250, 240, 60], [255, 0, 255]] {
            for other in [[0; 3], WHITE, [10, 10, 60], [240, 200, 220]] {
                let image = cover(&[(color, 10), (other, 30)]);
                let accent = of_cover(&image, &image).unwrap();
                assert!(contrast(accent, window(&image).1) >= TEXT_CONTRAST, "{color:?} {other:?}");
            }
        }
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
