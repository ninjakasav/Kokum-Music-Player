//! Kokum, a music player: everything but its start, which is another thing for each system.

mod accent;
mod art;
mod autoplay;
mod choice;
mod controller;
mod copying;
mod demo;
mod equalizer;
mod install;
mod latest;
mod listening;
mod model;
mod order;
mod outputs;
#[cfg(phone)]
pub mod phone;
mod platform;
mod playback;
mod program;
mod rules;
mod saved;
mod selection;
mod sleep;
mod stats;
mod surround;
mod visual;

pub use program::run;
pub(crate) use ui::*;

/// What Slint makes of the files in `ui`.
#[allow(clippy::all, clippy::todo, clippy::unwrap_used, clippy::too_many_lines, unused_qualifications)]
mod ui {
    slint::include_modules!();
}
