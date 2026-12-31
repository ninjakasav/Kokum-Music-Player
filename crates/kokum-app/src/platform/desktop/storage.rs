//! Where the library and the artwork are on this computer.

use std::path::{Path, PathBuf};

use anyhow::Context;
use kokum_core::db::Db;
use kokum_core::{Library, ProviderRegistry};

use super::secrets;

/// The user's library, and the folder for artwork.
pub fn open_library() -> anyhow::Result<(Library, PathBuf)> {
    let dirs = |name| directories::ProjectDirs::from("", "", name).context("there is no home folder");
    let (dirs, old) = (dirs("Kokum")?, dirs("Kokam")?);
    move_data(old.data_dir(), dirs.data_dir())
        .with_context(|| format!("couldn't move the library from {}", old.data_dir().display()))?;
    std::fs::create_dir_all(dirs.data_dir())?;
    let db = Db::open(&dirs.data_dir().join("library.db"))?;
    let library = Library::new(db, ProviderRegistry::with_builtin(), secrets::keychain())
        .with_copies(dirs.data_dir().join("offline"));
    Ok((library, dirs.cache_dir().join("covers")))
}

/// The app was first called Kokam: its data moves to the new name, once.
fn move_data(old: &Path, new: &Path) -> std::io::Result<()> {
    if new.exists() || !old.exists() {
        return Ok(());
    }
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(old, new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_moves_once_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("kokum-move-{}", std::process::id()));
        let (old, new) = (dir.join("kokam"), dir.join("share/kokum"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("library.db"), "mine").unwrap();
        move_data(&old, &new).unwrap();
        assert!(!old.exists());
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("library.db"), "other").unwrap();
        move_data(&old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("library.db")).unwrap(), "mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
