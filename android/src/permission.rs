//! Since Android 17, an app may only talk to servers in the local network once the user allows it.
//! Without that, connections just time out.

use std::time::{Duration, Instant};

use jni::objects::{JObject, JObjectArray, JString};
use jni::sys::jint;
use jni::{Env, JavaVM, bind_java_type, jni_str};
use slint::android::AndroidApp;

const FIRST_VERSION: i32 = 37;
const GRANTED: jint = 0;
/// For the user's answer. Android doesn't tell a native app about a refusal.
const PATIENCE: Duration = Duration::from_secs(20);

bind_java_type! {
    Activity => "android.app.Activity",
    methods {
        fn check_self_permission(permission: JString) -> jint,
        fn request_permissions(permissions: JString[], code: jint) -> (),
    },
}

/// Asks for the permission if it is needed, and waits for the answer. Not for the screen's thread.
pub fn wait_for_local_network(app: &AndroidApp) {
    if AndroidApp::sdk_version() < FIRST_VERSION {
        return;
    }
    let begin = Instant::now();
    let mut asked = false;
    while begin.elapsed() < PATIENCE {
        match granted(app, !asked) {
            Ok(true) => return,
            Ok(false) => asked = true,
            Err(e) => {
                log::warn!("the permission for the local network: {e}");
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn granted(app: &AndroidApp, ask: bool) -> jni::errors::Result<bool> {
    JavaVM::singleton()?.attach_current_thread(|env: &mut Env| {
        // SAFETY: the activity is a global reference that `app` keeps.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let activity = env.as_cast::<Activity>(&activity)?;
        let name = JString::from_jni_str(env, jni_str!("android.permission.ACCESS_LOCAL_NETWORK"))?;
        if activity.check_self_permission(env, &name)? == GRANTED {
            return Ok(true);
        }
        if ask {
            let names = JObjectArray::<JString>::new(env, 1, &name)?;
            activity.request_permissions(env, &names, 1)?;
        }
        Ok(false)
    })
}
