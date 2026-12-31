//! Whether the network's data is dear. `Network.java` says so whenever it changes.

use std::sync::atomic::{AtomicBool, Ordering};

use jni::EnvUnowned;
use jni::objects::JClass;
use jni::sys::jboolean;
use kokum_app::phone::{self, Playback};

use crate::session;

static METERED: AtomicBool = AtomicBool::new(false);

/// For music that has just come to life; from then on it is told.
pub fn tell(playback: &Playback) {
    phone::set_metered(playback, METERED.load(Ordering::SeqCst));
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_Network_changed<'a>(
    _: EnvUnowned<'a>,
    _: JClass<'a>,
    metered: jboolean,
) {
    if METERED.swap(metered, Ordering::SeqCst) != metered {
        log::info!("the network's data is {}", if metered { "dear" } else { "free" });
    }
    if let Some(session) = session::current() {
        tell(&session.playback);
    }
}
