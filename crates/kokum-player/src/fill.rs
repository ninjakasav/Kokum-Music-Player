//! Surround fill: stereo music from all speakers of a surround set.
//!
//! The rear and side speakers repeat the front ones of their side, and the center gets a half of each.

use crate::Speakers;

/// Speakers on the floor; those above are left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Front and rear pairs, which mpv calls "quad". Its own "4.0" has a center and one rear speaker.
    Quad,
    Surround51,
    Surround71,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FillChoice {
    #[default]
    Off,
    /// The layout that the system reports.
    Automatic,
    Fixed(Layout),
}

/// What the user wants for one output.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Fill {
    pub choice: FillChoice,
    /// Of the added speakers, in dB; 0 is as loud as the front ones.
    pub level: f32,
    pub subwoofer: bool,
    /// Automatic may fill this output although it is a virtual one.
    pub confirmed: bool,
}

/// Which speakers to fill, if any.
#[must_use]
pub fn layout_for(fill: &Fill, speakers: &Speakers) -> Option<Layout> {
    match fill.choice {
        FillChoice::Off => None,
        FillChoice::Fixed(layout) => Some(layout),
        // A virtual output may end in headphones, whatever it reports.
        FillChoice::Automatic if speakers.is_virtual && !fill.confirmed => None,
        FillChoice::Automatic => speakers.layout,
    }
}

/// For mpv's `af`. `channels` are the track's; more than two stay as they are, as the fill would drop
/// their center and rear.
pub fn filter(fill: &Fill, layout: Layout, channels: Option<i64>) -> Option<String> {
    if channels.is_some_and(|c| c > 2) {
        return None;
    }
    let gain = 10f32.powf(fill.level.clamp(-60.0, 0.0) / 20.0);
    let (name, center, pairs) = match layout {
        Layout::Quad => ("quad", false, &["B"][..]),
        Layout::Surround51 => ("5.1", true, &["B"][..]),
        Layout::Surround71 => ("7.1", true, &["B", "S"][..]),
    };
    let mut pan = format!("pan={name}|FL=c0|FR=c1");
    if center {
        pan += &format!("|FC={0:.3}*c0+{0:.3}*c1", gain / 2.0);
    }
    for pair in pairs {
        pan += &format!("|{pair}L={gain:.3}*c0|{pair}R={gain:.3}*c1");
    }
    // Mono would be silent otherwise.
    let stereo = "aformat=channel_layouts=stereo";
    if fill.subwoofer && center {
        // Receivers play this channel 10 dB louder than the others.
        Some(format!(
            "@fill:lavfi=[{stereo},asplit[a][b];[b]pan=mono|c0=0.5*c0+0.5*c1,lowpass=f=120:p=2[low];\
             [a][low]amerge=inputs=2,{pan}|LFE=0.316*c2]"
        ))
    } else {
        Some(format!("@fill:lavfi=[{stereo},{pan}]"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speakers(layout: Option<Layout>, is_virtual: bool) -> Speakers {
        Speakers { layout, is_virtual, ..Speakers::default() }
    }

    #[test]
    fn automatic_follows_the_system() {
        let auto = Fill { choice: FillChoice::Automatic, ..Fill::default() };
        for layout in [None, Some(Layout::Quad), Some(Layout::Surround51), Some(Layout::Surround71)] {
            assert_eq!(layout_for(&auto, &speakers(layout, false)), layout);
            assert_eq!(layout_for(&auto, &speakers(layout, true)), None);
            assert_eq!(layout_for(&Fill { confirmed: true, ..auto }, &speakers(layout, true)), layout);
            assert_eq!(layout_for(&Fill::default(), &speakers(layout, false)), None);
            // The user knows better.
            let fixed = Fill { choice: FillChoice::Fixed(Layout::Quad), ..Fill::default() };
            assert_eq!(layout_for(&fixed, &speakers(layout, true)), Some(Layout::Quad));
        }
    }

    #[test]
    fn every_speaker_gets_its_side() {
        let text = |level, layout| filter(&Fill { level, ..Fill::default() }, layout, Some(2)).unwrap();
        let start = "@fill:lavfi=[aformat=channel_layouts=stereo,pan=";
        assert_eq!(text(0.0, Layout::Quad), format!("{start}quad|FL=c0|FR=c1|BL=1.000*c0|BR=1.000*c1]"));
        assert_eq!(
            text(-6.0, Layout::Surround51),
            format!("{start}5.1|FL=c0|FR=c1|FC=0.251*c0+0.251*c1|BL=0.501*c0|BR=0.501*c1]")
        );
        assert_eq!(
            text(0.0, Layout::Surround71),
            format!(
                "{start}7.1|FL=c0|FR=c1|FC=0.500*c0+0.500*c1|BL=1.000*c0|BR=1.000*c1|SL=1.000*c0|SR=1.000*c1]"
            )
        );
    }

    #[test]
    fn surround_tracks_stay_as_they_are() {
        let fill = Fill::default();
        assert_eq!(filter(&fill, Layout::Surround51, Some(6)), None);
        assert!(filter(&fill, Layout::Surround51, Some(1)).is_some());
        assert!(filter(&fill, Layout::Surround51, None).is_some());
    }

    #[test]
    fn only_layouts_with_a_subwoofer_get_one() {
        let fill = Fill { subwoofer: true, ..Fill::default() };
        assert!(filter(&fill, Layout::Surround71, None).unwrap().ends_with("|LFE=0.316*c2]"));
        assert!(!filter(&fill, Layout::Quad, None).unwrap().contains("LFE"));
    }
}
