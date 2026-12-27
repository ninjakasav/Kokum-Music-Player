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
    /// The filter for surround fill, while there is something to fill.
    fill: Option<String>,
}

impl SoundChain {
    pub fn measure(&mut self, mpv: &Mpv, on: bool) {
        if on == self.is_measuring() {
            return;
        }
        let meter = if on { Meter::new() } else { None };
        // The old meter goes only afterwards, when mpv no longer writes to it.
        if write(mpv, meter.as_ref(), self.fill.as_deref()) {
            self.meter = meter;
        }
    }

    pub fn fill(&mut self, mpv: &Mpv, filter: Option<String>) {
        if filter != self.fill && write(mpv, self.meter.as_ref(), filter.as_deref()) {
            self.fill = filter;
        }
    }

    pub fn is_filling(&self) -> bool {
        self.fill.is_some()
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

/// Returns whether mpv accepts the filters. The meter comes first: it is there for the music, not for
/// the speakers.
fn write(mpv: &Mpv, meter: Option<&Meter>, fill: Option<&str>) -> bool {
    let parts: Vec<_> = meter.map(Meter::filter).into_iter().chain(fill.map(Into::into)).collect();
    let result = mpv.set_property("af", parts.join(",").as_str());
    result.inspect_err(|e| log::warn!("mpv doesn't accept the filters: {e}")).is_ok()
}
