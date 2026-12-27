use std::sync::Arc;

use keyring::Entry;
use kokum_core::secrets::SecretStore;
use kokum_core::{Error, Result};

use crate::identity;

/// The operating system's keychain: Secret Service, macOS Keychain or Windows Credential Manager.
/// Holds the name that the secrets are filed under.
pub struct Keychain(&'static str);

/// The app was first called Kokam: secrets saved under that name are moved when they are needed.
pub fn keychain() -> Arc<dyn SecretStore> {
    let store = Keychain(identity::app_id());
    // A Flatpak has its own library but shares the keychain, where both would use the same keys.
    if identity::sandboxed() {
        Arc::new(store)
    } else {
        Arc::new(Moving { to: store, from: Keychain("kokam") })
    }
}

fn failed(e: &keyring::Error) -> Error {
    Error::Secrets(e.to_string())
}

impl Keychain {
    fn entry(&self, key: &str) -> Result<Entry> {
        Entry::new(self.0, key).map_err(|e| failed(&e))
    }
}

impl SecretStore for Keychain {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(failed(&e)),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.entry(key)?.set_password(value).map_err(|e| failed(&e))
    }

    fn delete(&self, key: &str) -> Result<()> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(failed(&e)),
        }
    }
}

struct Moving<S> {
    to: S,
    from: S,
}

impl<S: SecretStore> SecretStore for Moving<S> {
    fn get(&self, key: &str) -> Result<Option<String>> {
        if let Some(value) = self.to.get(key)? {
            return Ok(Some(value));
        }
        let Some(value) = self.from.get(key)? else { return Ok(None) };
        // The old one goes only when the new one can be read back.
        self.to.set(key, &value)?;
        if self.to.get(key)?.as_ref() == Some(&value)
            && let Err(e) = self.from.delete(key)
        {
            log::warn!("an old keychain entry is left: {e}");
        }
        Ok(Some(value))
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.to.set(key, value)
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.to.delete(key)?;
        self.from.delete(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kokum_core::secrets::MemorySecrets;

    #[test]
    fn old_secrets_move_to_the_new_name() {
        let store = Moving { to: MemorySecrets::default(), from: MemorySecrets::default() };
        assert_eq!(store.get("a").unwrap(), None);
        store.from.set("a", "one").unwrap();
        store.from.set("b", "two").unwrap();
        assert_eq!(store.get("a").unwrap().unwrap(), "one");
        assert_eq!(store.from.get("a").unwrap(), None);
        assert_eq!(store.get("a").unwrap().unwrap(), "one");
        // Removing a source leaves nothing under either name.
        store.delete("b").unwrap();
        assert_eq!(store.get("b").unwrap(), None);
    }
}
