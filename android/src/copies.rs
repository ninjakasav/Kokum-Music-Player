//! What keeps copying without a screen: CopyService.java, which also shows how far it is.

use std::path::PathBuf;

use jni::objects::{JClass, JObject, JString, JValue};
use jni::{EnvUnowned, jni_sig, jni_str};
use kokum_app::phone::News;
use kokum_core::CopyEnd;

use crate::java::{self, in_java, own_class};
use crate::session;

const CLASS: &str = "io.github.ninjakasav.kokum.trial.CopyService";

/// Passes on what matters to Android.
pub fn follow(news: &News) {
    match news {
        News::Copying { title, number, total } => copying(title, *number, *total),
        News::Ended(end) => ended(tries_again(end)),
        News::Changed(_) => {}
    }
}

fn tries_again(end: &Result<CopyEnd, String>) -> bool {
    matches!(end, Err(_) | Ok(CopyEnd::Later(..)))
}

fn copying(title: &str, number: usize, total: usize) {
    in_java(|env| {
        let class = own_class(env, CLASS)?;
        let title = JObject::from(JString::from_str(env, title)?);
        let count = |count: usize| JValue::Int(i32::try_from(count).unwrap_or(i32::MAX));
        env.call_static_method(
            &class,
            jni_str!("copying"),
            jni_sig!("(Landroid/content/Context;Ljava/lang/String;II)V"),
            &[JValue::Object(java::context()?), JValue::Object(&title), count(number), count(total)],
        )
        .map(drop)
    });
}

fn ended(again: bool) {
    in_java(|env| {
        let class = own_class(env, CLASS)?;
        let signature = jni_sig!("(Landroid/content/Context;Z)V");
        let values = [JValue::Object(java::context()?), JValue::Bool(again)];
        env.call_static_method(&class, jni_str!("ended"), signature, &values).map(drop)
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_CopyService_begin<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    context: JObject<'a>,
    folder: JString<'a>,
) {
    crate::begin_logging();
    let folder = env
        .with_env(|env| {
            java::begin_without_screen(env, &context)?;
            folder.try_to_string(env)
        })
        .resolve::<jni::errors::LogErrorAndDefault>();
    // The library may take a moment, and this is the main thread.
    std::thread::spawn(move || match session::open(&PathBuf::from(folder)) {
        Ok(session) => session.copier.wake_if_idle(),
        Err(e) => {
            log::error!("no copies without a library: {e}");
            ended(true);
        }
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_ninjakasav_kokum_trial_CopyService_stop(_: EnvUnowned, _: JClass) {
    log::info!("the user stops the copying");
    // The library may be busy.
    std::thread::spawn(|| {
        if let Some(session) = session::current() {
            session.copier.stop();
        }
    });
}
