//! Looks for a newer Kokum, and shows where to get it.

use std::cell::Cell;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kokum_core::update::{self, Release};

use super::{Controller, post};
use crate::choice::yes_or_no;
use crate::install::Install;

/// "yes" to look once a day.
const AUTO: &str = "update-auto";
/// When it last asked, and the latest release then.
const LATEST: &str = "update-latest";
const DAY: u64 = 24 * 60 * 60;
/// How often it looks whether a day has passed. The computer may have slept meanwhile.
const EVERY: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub(super) struct Updates {
    auto: Cell<bool>,
    /// In Unix seconds; 0 is never.
    checked: Cell<u64>,
    checking: Cell<bool>,
    timer: slint::Timer,
}

impl Controller {
    pub(super) fn restore_updates(&self) {
        let auto = self.saved_switch(AUTO, false);
        self.updates.auto.set(auto);
        self.with_app(|app| app.set_update_auto(auto));
        if let Some((time, release)) = self.saved(LATEST).as_deref().and_then(read) {
            self.updates.checked.set(time);
            if release.is_newer() {
                self.spawn(|_| Install::find(), move |c, install| c.show_update(&release, &install));
            }
        }
        self.updates.timer.start(slint::TimerMode::Repeated, EVERY, || post(|c| c.check_daily()));
        self.check_daily();
    }

    pub(super) fn set_auto_update(&self, auto: bool) {
        self.updates.auto.set(auto);
        self.with_app(|app| app.set_update_auto(auto));
        self.save(vec![(AUTO, yes_or_no(auto).into())]);
        self.check_daily();
    }

    fn check_daily(&self) {
        if self.updates.auto.get() && due(self.updates.checked.get(), now()) {
            self.check_for_updates(false);
        }
    }

    /// `asked` is whether the user waits for the answer.
    pub(super) fn check_for_updates(&self, asked: bool) {
        if self.updates.checking.replace(true) {
            return;
        }
        self.with_app(|app| app.set_update_checking(true));
        self.spawn(
            |_| update::latest().map(|release| (release, Install::find())),
            move |c, result| {
                c.updates.checking.set(false);
                c.with_app(|app| app.set_update_checking(false));
                match result {
                    Ok((release, install)) => c.checked(&release, &install, asked),
                    Err(e) if asked => {
                        c.with_app(|app| app.set_update_status(format!("Couldn't check: {e}").into()));
                    }
                    // Next hour, then.
                    Err(e) => log::info!("couldn't check for updates: {e}"),
                }
            },
        );
    }

    fn checked(&self, release: &Release, install: &Install, asked: bool) {
        let time = now();
        self.updates.checked.set(time);
        let known = self.saved(LATEST).as_deref().and_then(read).map(|(_, r)| r.version);
        self.save(vec![(LATEST, write(time, release))]);
        if !release.is_newer() {
            self.with_app(|app| {
                app.set_update_version("".into());
                app.set_update_status("You have the latest version.".into());
            });
            return;
        }
        self.show_update(release, install);
        // Once is enough; afterwards the mark on Settings stays.
        if !asked && known != Some(release.version) {
            self.message(&format!("Kokum {} is available. See Settings, under About.", release.version));
        }
    }

    pub fn show_update(&self, release: &Release, install: &Install) {
        let update = install.update(release.version);
        let found = update.and_then(|u| Some((release.download(&u.file)?, u)));
        self.with_app(|app| {
            app.set_update_version(release.version.to_string().into());
            app.set_update_status(format!("Kokum {} is available.", release.version).into());
            app.set_update_page(release.page().into());
            let (url, label, how, command) = match found {
                Some((url, u)) => (url, u.label, u.how, u.command),
                None => Default::default(),
            };
            app.set_update_url(url.into());
            app.set_update_label(label.into());
            app.set_update_how(how.into());
            app.set_update_command(command.into());
        });
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs())
}

/// Also if the clock was wrong and the last time is in the future.
fn due(checked: u64, now: u64) -> bool {
    now.checked_sub(checked).is_none_or(|passed| passed >= DAY)
}

/// The time, the version and the files, between spaces.
fn write(time: u64, release: &Release) -> String {
    format!("{time} {} {}", release.version, release.files.join(" "))
}

fn read(text: &str) -> Option<(u64, Release)> {
    let mut words = text.split_whitespace();
    let time = words.next()?.parse().ok()?;
    let version = words.next()?.parse().ok()?;
    Some((time, Release { version, files: words.map(Into::into).collect() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_once_a_day() {
        assert!(due(0, 1_800_000_000) && due(1000, 1000 + DAY) && due(2000, 1000));
        assert!(!due(1000, 1000) && !due(1000, 999 + DAY));
    }

    #[test]
    fn the_last_answer_is_kept() {
        let files = vec!["a.deb".to_owned(), "b.rpm".into()];
        let release = Release { version: "1.2.3".parse().unwrap(), files };
        assert_eq!(read(&write(5, &release)), Some((5, release)));
        let bare = Release { version: "1.2.3".parse().unwrap(), files: Vec::new() };
        assert_eq!(read(&write(5, &bare)), Some((5, bare)));
        assert!(read("").is_none() && read("x 1.2.3").is_none() && read("5 new").is_none());
    }
}
