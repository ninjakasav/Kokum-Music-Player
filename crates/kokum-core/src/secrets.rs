use std::collections::HashMap;
use std::sync::Mutex;

use crate::{Result, locked};

/// Where passwords live. The app uses the operating system's keychain.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// Forgets everything on exit; for tests and the demo.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecrets {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(locked(&self.0).get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        locked(&self.0).insert(key.into(), value.into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        locked(&self.0).remove(key);
        Ok(())
    }
}
