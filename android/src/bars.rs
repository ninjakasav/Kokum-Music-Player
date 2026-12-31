//! How much of the screen Android's own bars cover.
//!
//! Slint only counts the bars that are visible when it looks. On Samsung's phones the buttons are hidden
//! while the phone is locked, and afterwards Kokum's tabs would lie under them.

use jni::objects::{JIntArray, JObject};
use jni::{Env, jni_sig, jni_str};
use slint::android::AndroidApp;
use slint::android::android_activity::{MainEvent, PollEvent};

use crate::background::in_java;

/// For every event.
pub fn follow(app: &AndroidApp, event: &PollEvent<'_>) {
    use MainEvent::{ConfigChanged, ContentRectChanged, GainedFocus, WindowResized};
    if let PollEvent::Main(
        GainedFocus | WindowResized { .. } | ContentRectChanged { .. } | ConfigChanged { .. },
    ) = event
        && let Some(sizes) = in_java(|env| sizes(env, app))
    {
        kokum_app::phone::set_bars(sizes);
    }
}

/// At the top, left, bottom and right, in the screen's pixels.
fn sizes(env: &mut Env, app: &AndroidApp) -> jni::errors::Result<[i32; 4]> {
    // SAFETY: the activity is a global reference that `app` keeps.
    let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
    let sizes = env.call_method(&activity, jni_str!("bars"), jni_sig!("()[I"), &[])?.l()?;
    let sizes = env.cast_local::<JIntArray>(sizes)?;
    let mut read = [0; 4];
    sizes.get_region(env, 0, &mut read)?;
    Ok(read)
}
