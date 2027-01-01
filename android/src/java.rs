//! Calls to Java from any thread.

use std::sync::OnceLock;

use jni::objects::{Global, JClass, JObject, JString, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};
use slint::android::AndroidApp;

pub type Object = Global<JObject<'static>>;

/// The app's context, which outlives its screens.
static CONTEXT: OnceLock<Object> = OnceLock::new();

/// Call this with every screen; the first one counts.
pub fn begin(app: &AndroidApp) {
    in_java(|env| {
        // SAFETY: the activity is a global reference that `app` keeps.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let method = jni_str!("getApplicationContext");
        let context =
            env.call_method(&activity, method, jni_sig!("()Landroid/content/Context;"), &[])?.l()?;
        begin_without_screen(env, &context)
    });
}

/// The same, with the app's context.
pub fn begin_without_screen(env: &mut Env, context: &JObject) -> jni::errors::Result<()> {
    let context = env.new_global_ref(context)?;
    CONTEXT.get_or_init(|| context);
    Ok(())
}

/// After [`begin`].
pub fn context() -> jni::errors::Result<&'static Object> {
    CONTEXT.get().ok_or(jni::errors::Error::NullPtr("no context yet"))
}

/// `None` if it failed, which the log then says.
pub fn in_java<T>(act: impl FnOnce(&mut Env) -> jni::errors::Result<T>) -> Option<T> {
    let result = JavaVM::singleton().and_then(|vm| {
        vm.attach_current_thread(|env: &mut Env| {
            let result = act(env);
            if env.exception_check() {
                env.exception_describe();
                env.exception_clear();
            }
            result
        })
    });
    result.inspect_err(|e| log::warn!("Java: {e}")).ok()
}

/// One of the app's own classes, which threads made by Rust don't find by themselves. After [`begin`].
pub fn own_class<'a>(env: &mut Env<'a>, name: &str) -> jni::errors::Result<JClass<'a>> {
    let loader = env
        .call_method(context()?, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?
        .l()?;
    let name = JObject::from(JString::from_str(env, name)?);
    let class = env
        .call_method(
            &loader,
            jni_str!("loadClass"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
            &[JValue::Object(&name)],
        )?
        .l()?;
    env.cast_local::<JClass>(class)
}
