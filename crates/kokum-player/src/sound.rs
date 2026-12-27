//! What happens to the sound between the file and the speakers.
//!
//! mpv has one setting for all of its filters, `af`. Only this module writes it, so that no part of the
//! chain switches another one off.

use libmpv2::Mpv;

use crate::equalizer::{self, Gains};
use crate::levels::{Levels, Meter};

#[derive(Default)]
pub struct SoundChain {
    equalizer: Gains,
    /// Set while levels are wanted.
    meter: Option<Meter>,
    /// The filter for surround fill, while there is something to fill.
    fill: Option<String>,
    /// What `af` says about the equalizer. The running filter may have been changed since.
    written: Gains,
}

impl SoundChain {
    pub fn measure(&mut self, mpv: &Mpv, on: bool) {
        if on == self.is_measuring() {
            return;
        }
        let meter = if on { Meter::new() } else { None };
        // The old meter goes only afterwards, when mpv no longer writes to it.
        if write(mpv, &self.equalizer, meter.as_ref(), self.fill.as_deref()) {
            self.meter = meter;
            self.written = self.equalizer;
        }
    }

    pub fn fill(&mut self, mpv: &Mpv, filter: Option<String>) {
        if filter != self.fill && write(mpv, &self.equalizer, self.meter.as_ref(), filter.as_deref()) {
            self.fill = filter;
            self.written = self.equalizer;
        }
    }

    /// While a slider moves, this comes many times a second. Then the running filter is changed: writing
    /// `af` makes new ones, which can be heard.
    pub fn equalize(&mut self, mpv: &Mpv, gains: Gains) {
        let before = std::mem::replace(&mut self.equalizer, gains);
        if before == gains {
            return;
        }
        let send = |(name, value, target): (&str, String, String)| {
            mpv.command("af-command", &[equalizer::LABEL, name, &value, &target]).is_ok()
        };
        // If there is a filter, it stays until the next track, even if it no longer does anything.
        let runs = !equalizer::is_flat(&self.written);
        if !(runs && equalizer::changes(&before, &gains).into_iter().all(send)) {
            self.settle(mpv);
        }
    }

    /// Before mpv makes its filters anew, as for another track or after a seek: they start with what `af`
    /// says.
    pub fn settle(&mut self, mpv: &Mpv) {
        if self.written != self.equalizer
            && write(mpv, &self.equalizer, self.meter.as_ref(), self.fill.as_deref())
        {
            self.written = self.equalizer;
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

/// Returns whether mpv accepts the filters. The meter comes after the equalizer, so that it shows what is
/// heard, and before the fill, which is there for the speakers and not for the music.
fn write(mpv: &Mpv, gains: &Gains, meter: Option<&Meter>, fill: Option<&str>) -> bool {
    let parts = [equalizer::filter(gains), meter.map(Meter::filter), fill.map(Into::into)];
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    let result = mpv.set_property("af", parts.join(",").as_str());
    result.inspect_err(|e| log::warn!("mpv doesn't accept the filters: {e}")).is_ok()
}
