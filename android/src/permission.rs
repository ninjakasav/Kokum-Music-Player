//! Since Android 17, an app may only talk to servers in the local network once the user allows it. Without
//! that, connections just time out. `MainActivity.java` asks, and says what Android allows.

use jni::objects::{JClass, JValue};
use jni::sys::jboolean;
use jni::{EnvUnowned, jni_sig, jni_str};
use kokum_app::phone::{self, Answer};

use crate::java::{in_java, own_class};

/// Lets Android ask the user, or opens its settings. The answer comes later.
pub fn ask_for_local_network(in_settings: bool) {
    in_java(|env| {
        let class = own_class(env, "io.github.ninjakasav.kokum.trial.MainActivity")?;
        let method = jni_str!("askForLocalNetwork");
        env.call_static_method(&class, method, jni_sig!("(Z)V"), &[JValue::Bool(in_settings)])?;
        Ok(())
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_MainActivity_localNetwork<'a>(
    _: EnvUnowned<'a>,
    _: JClass<'a>,
    allowed: jboolean,
) {
    phone::set_local_network(allowed);
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_MainActivity_localNetworkAnswered<'a>(
    _: EnvUnowned<'a>,
    _: JClass<'a>,
    allowed: jboolean,
    again: jboolean,
) {
    phone::answer_local_network(match (allowed, again) {
        (true, _) => Answer::Yes,
        (false, true) => Answer::No,
        (false, false) => Answer::Never,
    });
}
