//! What Kokum is made of, and where it comes from.

use jni::strings::JNIStr;
use jni::{jni_sig, jni_str};

use crate::java::{in_java, own_class};

pub fn show_licenses() {
    call(jni_str!("showLicenses"));
}

pub fn open_website() {
    call(jni_str!("openWebsite"));
}

fn call(method: &JNIStr) {
    in_java(|env| {
        let class = own_class(env, "io.github.ninjakasav.kokum.MainActivity")?;
        env.call_static_method(&class, method, jni_sig!("()V"), &[])?;
        Ok(())
    });
}
