//! Lists glide on after a swipe also if Android's animations are off, as in other apps.
//!
//! Slint would stop them under the finger then. So it is told that motion is fine, and Kokum leaves out
//! its own animations.

use i_slint_core::{MotionPreference, SlintContext};
use slint::android::android_activity::{MainEvent, PollEvent};

/// For every event, once Slint is done with it.
pub fn follow(event: &PollEvent<'_>) {
    // Slint asks Android anew each time.
    if !matches!(event, PollEvent::Main(MainEvent::GainedFocus)) {
        return;
    }
    let Some(slint) = SlintContext::current() else { return };
    kokum_app::phone::set_calm(slint.motion_preference() == MotionPreference::Reduced);
    slint.set_motion_preference(MotionPreference::NoPreference);
}
