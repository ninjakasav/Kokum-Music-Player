//! Passwords in a file that only this app can read, each encrypted by Secrets.java with a key from
//! Android's keystore.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use jni::objects::{JClass, JObject, JString, JValue};
use jni::strings::JNIStr;
use jni::{Env, jni_sig, jni_str};
use kokum_core::secrets::SecretStore;
use kokum_core::{Error, Result, Settings};

use crate::background::{in_java, own_class};

const CLASS: &str = "io.github.ninjakasav.kokum.trial.Secrets";
const FILE: &str = "passwords.json";
/// Where the first trials kept them as plain text.
const PLAIN: &str = "secrets.json";

pub struct Secrets {
    file: PathBuf,
    /// Held while the file changes.
    changing: Mutex<()>,
}

impl Secrets {
    pub fn new(folder: &Path) -> Self {
        match fs::remove_file(folder.join(PLAIN)) {
            Ok(()) => log::info!("the passwords in plain text are gone"),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => log::warn!("the passwords in plain text are still there: {e}"),
        }
        Self { file: folder.join(FILE), changing: Mutex::default() }
    }

    /// What is in the file, still encrypted.
    fn read(&self) -> Result<Settings> {
        let data = match fs::read(&self.file) {
            Ok(data) => data,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Settings::new()),
            Err(e) => return Err(e.into()),
        };
        Ok(serde_json::from_slice(&data).unwrap_or_else(|e| {
            log::warn!("the file with the passwords is damaged: {e}");
            Settings::new()
        }))
    }

    fn change(&self, how: impl FnOnce(&mut Settings)) -> Result<()> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut all = self.read()?;
        how(&mut all);
        // The old file stays until the new one is complete.
        let new = self.file.with_extension("new");
        let mut file: File =
            OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
        file.write_all(&serde_json::to_vec(&all)?)?;
        file.sync_all()?;
        Ok(fs::rename(&new, &self.file)?)
    }
}

impl SecretStore for Secrets {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let Some(locked) = self.read()?.remove(key) else { return Ok(None) };
        in_java(|env| {
            let class = own_class(env, CLASS)?;
            call(env, &class, jni_str!("open"), key, &locked)
        })
        .ok_or_else(failed)
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let locked = in_java(|env| {
            let class = own_class(env, CLASS)?;
            call(env, &class, jni_str!("lock"), key, value)
        });
        let locked = locked.flatten().ok_or_else(failed)?;
        self.change(|all| {
            all.insert(key.into(), locked);
        })
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.change(|all| {
            all.remove(key);
        })
    }
}

fn failed() -> Error {
    Error::Secrets("Android can't protect or read the password now. Try again".into())
}

/// One of the two methods, which take and return the same.
fn call(
    env: &mut Env,
    class: &JClass,
    method: &JNIStr,
    name: &str,
    text: &str,
) -> jni::errors::Result<Option<String>> {
    let name = JObject::from(JString::from_str(env, name)?);
    let text = JObject::from(JString::from_str(env, text)?);
    let result = env
        .call_static_method(
            class,
            method,
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
            &[JValue::Object(&name), JValue::Object(&text)],
        )?
        .l()?;
    if result.is_null() {
        return Ok(None);
    }
    let result = env.cast_local::<JString>(result)?;
    Ok(Some(result.try_to_string(env)?))
}
