//! What happens to the sound between the file and the speakers.
//!
//! mpv has one setting for all of its filters, `af`. Only this module writes it, so that no part of the
//! chain switches another one off.

use libmpv2::Mpv;

use crate::levels::{Levels, Meter};

#[derive(Default)]
pub struct SoundChain {
    /// Set while levels are wanted.
    meter: Option<Meter>,
}

impl SoundChain {
    pub fn measure(&mut self, mpv: &Mpv, on: bool) {
        if on == self.is_measuring() {
            return;
        }
        let meter = if on { Meter::new() } else { None };
        match mpv.set_property("af", filters(meter.as_ref()).as_str()) {
            // The old meter goes only now, when mpv no longer writes to it.
            Ok(()) => self.meter = meter,
            Err(e) => log::warn!("mpv can't measure levels: {e}"),
        }
    }

    pub fn is_measuring(&self) -> bool {
        self.meter.is_some()
    }

    /// What is being heard, if it is measured.
    pub fn levels(&mut self, mpv: &Mpv) -> Option<Levels> {
        let meter = self.meter.as_mut()?;
        meter.at(mpv.get_property("time-pos").ok()?)
    }

    /// After a seek, what was measured before no longer counts.
    pub fn forget_levels(&mut self) {
        if let Some(meter) = &mut self.meter {
            meter.clear();
        }
    }
}

/// The value for `af`, in the order the sound goes through.
fn filters(meter: Option<&Meter>) -> String {
    meter.map(Meter::filter).unwrap_or_default()
}
