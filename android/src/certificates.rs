//! The certificates that Android trusts. It has a file for each, and libmpv wants them in one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Newer versions of Android update the first without a new system.
const FOLDERS: [&str; 2] = ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"];
const BUNDLE: &str = "certificates.pem";

/// Writes them to a file in `folder`. Without it, libmpv refuses secure connections.
pub fn bundle(folder: &Path) -> Option<PathBuf> {
    let certificates = FOLDERS.iter().find_map(|from| read(Path::new(from)).ok())?;
    let file = folder.join(BUNDLE);
    match fs::write(&file, certificates) {
        Ok(()) => Some(file),
        Err(e) => {
            log::warn!("the certificates weren't written: {e}");
            None
        }
    }
}

fn read(folder: &Path) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    for entry in fs::read_dir(folder)? {
        all.extend(fs::read(entry?.path())?);
        all.push(b'\n');
    }
    Ok(all)
}
