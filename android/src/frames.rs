//! Logs how soon the first frame is there, and how smooth scrolling and animations are.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use slint::{RenderingState, Window};

/// A longer pause between two frames means that nothing moved.
const STILL: Duration = Duration::from_millis(200);
const ENOUGH: usize = 60;

pub fn measure(window: &Window, started: Instant) {
    let gaps = RefCell::new(Vec::new());
    let mut last: Option<Instant> = None;
    let result = window.set_rendering_notifier(move |state, _| {
        if !matches!(state, RenderingState::AfterRendering) {
            return;
        }
        let now = Instant::now();
        match last.replace(now) {
            None => log::info!("first frame after {} ms", started.elapsed().as_millis()),
            Some(before) if now - before < STILL => gaps.borrow_mut().push(now - before),
            Some(_) => {}
        }
        let mut gaps = gaps.borrow_mut();
        if gaps.len() == ENOUGH {
            gaps.sort_unstable();
            let ms = |d: Duration| d.as_secs_f32() * 1000.0;
            log::info!(
                "{ENOUGH} frames: usually {:.1} ms apart, 95% within {:.1} ms, longest {:.1} ms",
                ms(gaps[ENOUGH / 2]),
                ms(gaps[ENOUGH * 95 / 100]),
                ms(gaps[ENOUGH - 1]),
            );
            gaps.clear();
        }
    });
    if let Err(e) = result {
        log::warn!("frames can't be measured: {e}");
    }
}
