//! How this Kokum was installed, and so which file updates it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use kokum_core::update::Version;

use crate::identity;

#[derive(Debug, Clone, PartialEq)]
pub enum Install {
    Flatpak,
    AppImage,
    Arch,
    Deb,
    /// With openSUSE's way to install it, or Fedora's.
    Rpm {
        zypper: bool,
    },
    /// By the archive's install.sh, below this folder.
    Archive(PathBuf),
    /// By the installer for Windows.
    Setup,
    /// From the zip for Windows.
    Zip,
    /// Built from source, for example.
    Unknown,
}

/// The file that updates it, and how.
#[derive(Debug, PartialEq)]
pub struct Update {
    /// What to call the file on a button.
    pub label: &'static str,
    pub file: String,
    pub how: &'static str,
    pub command: String,
}

const IN_FOLDER: &str = "Then run this in the folder of the download, and start Kokum again:";

impl Install {
    /// Asks the system's package managers, which may take a moment.
    pub fn find() -> Self {
        let Ok(exe) = std::env::current_exe() else { return Self::Unknown };
        // An update has replaced the file while it was running.
        let exe = exe.to_str().and_then(|e| e.strip_suffix(" (deleted)")).map_or(exe.clone(), Into::into);
        let image = std::env::var_os("APPIMAGE").and(std::env::var_os("APPDIR"));
        Self::detect(&exe, identity::sandboxed(), image, owner)
    }

    fn detect(
        exe: &Path,
        flatpak: bool,
        image: Option<OsString>,
        owner: impl FnOnce(&Path) -> Option<Self>,
    ) -> Self {
        if flatpak {
            return Self::Flatpak;
        }
        // Programs that another AppImage starts have these variables too, but are elsewhere.
        if image.is_some_and(|dir| !dir.is_empty() && exe.starts_with(dir)) {
            return Self::AppImage;
        }
        if exe.starts_with("/usr")
            && !exe.starts_with("/usr/local")
            && let Some(package) = owner(exe)
        {
            return package;
        }
        let beside = |name| exe.parent().is_some_and(|folder| folder.join(name).exists());
        if beside("unins000.exe") {
            return Self::Setup;
        }
        if beside("libmpv-2.dll") {
            return Self::Zip;
        }
        match exe.parent().filter(|bin| bin.ends_with("bin")).and_then(Path::parent) {
            Some(prefix) if prefix.join("share/licenses/kokum/LICENSE").exists() => {
                Self::Archive(prefix.to_owned())
            }
            _ => Self::Unknown,
        }
    }

    /// `None` if there is no file for it, only the release's page.
    pub fn update(&self, version: Version) -> Option<Update> {
        self.update_for(version, std::env::consts::ARCH)
    }

    fn update_for(&self, version: Version, arch: &str) -> Option<Update> {
        let deb_arch = match arch {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        let (label, file) = match self {
            Self::Flatpak => ("Flatpak", format!("kokum-{version}-{arch}.flatpak")),
            Self::AppImage => ("AppImage", format!("kokum-{version}-{arch}.AppImage")),
            Self::Arch => ("Arch package", format!("kokum-{version}-1-{arch}.pkg.tar.zst")),
            Self::Deb => ("deb package", format!("kokum_{version}-1_{deb_arch}.deb")),
            Self::Rpm { .. } => ("rpm package", format!("kokum-{version}-1.{arch}.rpm")),
            Self::Archive(_) => ("archive", format!("kokum-{version}-linux-{arch}.tar.gz")),
            Self::Setup => ("installer", format!("kokum-{version}-windows-{arch}-setup.exe")),
            Self::Zip => ("zip file", format!("kokum-{version}-windows-{arch}.zip")),
            Self::Unknown => return None,
        };
        let command = match self {
            Self::Flatpak => format!("flatpak install --user ./{file}"),
            Self::AppImage => format!("chmod +x {file}"),
            Self::Arch => format!("sudo pacman -U {file}"),
            Self::Deb => format!("sudo apt install ./{file}"),
            Self::Rpm { zypper: true } => format!("sudo zypper install --allow-unsigned-rpm ./{file}"),
            Self::Rpm { zypper: false } => format!("sudo dnf install ./{file}"),
            Self::Archive(prefix) => {
                let home = std::env::var_os("HOME").map(|h| Path::new(&h).join(".local"));
                let shown = prefix.display().to_string().replace('\'', r"'\''");
                let before = if home.as_ref() == Some(prefix) {
                    String::new()
                } else if prefix.starts_with("/usr") || prefix.starts_with("/opt") {
                    format!("sudo PREFIX='{shown}' ")
                } else {
                    format!("PREFIX='{shown}' ")
                };
                format!("tar -xzf {file} && {before}./kokum-{version}-linux-{arch}/install.sh")
            }
            Self::Setup | Self::Zip => file.clone(),
            Self::Unknown => return None,
        };
        let how = match self {
            Self::AppImage => {
                "Then run this in the folder of the download, quit Kokum, and start the new file from now on:"
            }
            Self::Setup => "Then quit Kokum and open the downloaded file:",
            Self::Zip => "Then quit Kokum, and replace its folder with the one in the downloaded file:",
            _ => IN_FOLDER,
        };
        Some(Update { label, file, how, command })
    }
}

/// Which package manager installed this file. Several may be there, such as rpm on Debian.
fn owner(exe: &Path) -> Option<Install> {
    let asks = [
        ("pacman", "-Qo", Install::Arch),
        ("dpkg-query", "-S", Install::Deb),
        ("rpm", "-qf", Install::Rpm { zypper: Path::new("/usr/bin/zypper").exists() }),
    ];
    asks.into_iter().find_map(|(program, option, install)| {
        let mut ask = Command::new(program);
        ask.arg(option).arg(exe).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        ask.status().is_ok_and(|status| status.success()).then_some(install)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(exe: &str, image: Option<&str>, owner: Option<Install>) -> Install {
        Install::detect(Path::new(exe), false, image.map(Into::into), |_| owner)
    }

    #[test]
    fn finds_how_it_was_installed() {
        assert_eq!(Install::detect(Path::new("/app/bin/kokum"), true, None, |_| None), Install::Flatpak);
        let mount = "/tmp/.mount_kokumX";
        let inside = format!("{mount}/usr/bin/kokum");
        assert_eq!(detect(&inside, Some(mount), None), Install::AppImage);
        // Started by another AppImage, such as a terminal.
        assert_eq!(detect("/usr/bin/kokum", Some("/tmp/.mount_term"), Some(Install::Arch)), Install::Arch);
        assert_eq!(detect("/usr/bin/kokum", Some(""), Some(Install::Deb)), Install::Deb);
        // No package has files there, so nobody needs to be asked.
        assert_eq!(detect("/usr/local/bin/none", None, Some(Install::Arch)), Install::Unknown);
        assert_eq!(detect("/home/me/kokum/target/debug/kokum", None, None), Install::Unknown);
    }

    #[test]
    fn finds_the_archives_folder() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("bin/kokum");
        assert_eq!(detect(exe.to_str().unwrap(), None, None), Install::Unknown);
        let licenses = dir.path().join("share/licenses/kokum");
        std::fs::create_dir_all(&licenses).unwrap();
        std::fs::write(licenses.join("LICENSE"), "").unwrap();
        assert_eq!(detect(exe.to_str().unwrap(), None, None), Install::Archive(dir.path().into()));
    }

    #[test]
    fn finds_what_windows_has() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("kokum.exe");
        let found = || detect(exe.to_str().unwrap(), None, None);
        assert_eq!(found(), Install::Unknown);
        std::fs::write(dir.path().join("libmpv-2.dll"), "").unwrap();
        assert_eq!(found(), Install::Zip);
        std::fs::write(dir.path().join("unins000.exe"), "").unwrap();
        assert_eq!(found(), Install::Setup);
    }

    #[test]
    fn files_are_named_as_in_the_releases() {
        let version = "0.3.7".parse().unwrap();
        let rpm = |zypper| Install::Rpm { zypper };
        // From the release 0.3.7.
        let files = [
            (Install::Arch, "kokum-0.3.7-1-x86_64.pkg.tar.zst"),
            (rpm(false), "kokum-0.3.7-1.x86_64.rpm"),
            (rpm(true), "kokum-0.3.7-1.x86_64.rpm"),
            (Install::Archive("/usr/local".into()), "kokum-0.3.7-linux-x86_64.tar.gz"),
            (Install::AppImage, "kokum-0.3.7-x86_64.AppImage"),
            (Install::Flatpak, "kokum-0.3.7-x86_64.flatpak"),
            (Install::Deb, "kokum_0.3.7-1_amd64.deb"),
            // As packaging/windows calls them.
            (Install::Setup, "kokum-0.3.7-windows-x86_64-setup.exe"),
            (Install::Zip, "kokum-0.3.7-windows-x86_64.zip"),
        ];
        for (install, file) in files {
            let update = install.update_for(version, "x86_64").unwrap();
            assert_eq!(update.file, file);
            assert!(update.command.contains(file));
        }
        assert_eq!(Install::Unknown.update_for(version, "x86_64"), None);
        let command =
            |prefix: &str| Install::Archive(prefix.into()).update_for(version, "x86_64").unwrap().command;
        assert!(
            command("/usr/local")
                .contains("&& sudo PREFIX='/usr/local' ./kokum-0.3.7-linux-x86_64/install.sh")
        );
        assert!(command("/srv/a b").contains("&& PREFIX='/srv/a b' ./"));
    }
}
