//! What the preferences call the user's choices.
//!
//! A name that was released never changes: it is in people's libraries.

use crate::{CloseAction, FillMode, GainMode, RepeatMode, StartAction, ViewMode, VisualizerMode};

/// One of a few options that is kept for the next start.
pub trait Choice: Sized {
    fn name(self) -> &'static str;

    /// Nothing, or something unknown, is the default.
    fn named(name: Option<&str>) -> Self;
}

/// The first option is the default. An option without a name doesn't compile.
macro_rules! choice {
    ($type:ident: $first:ident = $first_name:literal $(, $option:ident = $name:literal)*) => {
        impl Choice for $type {
            fn name(self) -> &'static str {
                match self {
                    Self::$first => $first_name,
                    $(Self::$option => $name,)*
                }
            }

            fn named(name: Option<&str>) -> Self {
                match name {
                    $(Some($name) => Self::$option,)*
                    _ => Self::$first,
                }
            }
        }
    };
}

choice!(CloseAction: Quit = "quit", Minimize = "minimize", Tray = "tray");
choice!(FillMode: Off = "off", Automatic = "automatic", Quad = "4.0", Surround51 = "5.1", Surround71 = "7.1");
choice!(GainMode: Track = "track", Album = "album", Off = "off");
choice!(RepeatMode: Off = "off", All = "all", One = "one");
choice!(StartAction: Window = "window", Minimized = "minimized", Tray = "tray");
choice!(ViewMode: List = "list", Compact = "compact", Grid = "grid");
choice!(VisualizerMode: Waves = "waves", Bars = "bars", Off = "off");

pub fn yes_or_no(on: bool) -> &'static str {
    if on { "yes" } else { "no" }
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;

    use super::*;

    /// `options` are all of them with their names, the default first.
    fn check<T: Choice + Copy + PartialEq + Debug>(options: &[(T, &str)]) {
        for (option, name) in options {
            assert_eq!(option.name(), *name);
            assert_eq!(T::named(Some(name)), *option);
        }
        assert_eq!(T::named(None), options[0].0);
        assert_eq!(T::named(Some("from the future")), options[0].0);
    }

    #[test]
    fn choices_survive_saving_and_reading() {
        use {
            CloseAction as C, GainMode as G, RepeatMode as R, StartAction as S, ViewMode as V,
            VisualizerMode as M,
        };
        check(&[(C::Quit, "quit"), (C::Minimize, "minimize"), (C::Tray, "tray")]);
        use FillMode as F;
        check(&[
            (F::Off, "off"),
            (F::Automatic, "automatic"),
            (F::Quad, "4.0"),
            (F::Surround51, "5.1"),
            (F::Surround71, "7.1"),
        ]);
        check(&[(G::Track, "track"), (G::Album, "album"), (G::Off, "off")]);
        check(&[(R::Off, "off"), (R::All, "all"), (R::One, "one")]);
        check(&[(S::Window, "window"), (S::Minimized, "minimized"), (S::Tray, "tray")]);
        check(&[(V::List, "list"), (V::Compact, "compact"), (V::Grid, "grid")]);
        check(&[(M::Waves, "waves"), (M::Bars, "bars"), (M::Off, "off")]);
    }
}
