//! For Android's part of Kokum, which stays while its screens come and go.

use std::path::{Path, PathBuf};

use kokum_core::{Library, LibraryTrack};
use slint::{ComponentHandle, Window};

pub use crate::controller::{show, show_copying};
pub use crate::copying::{Copier, News};
pub use crate::platform::on_connecting;
pub use crate::playback::{Notice, Playback};
use crate::{MainWindow, art, controller};

/// Shows a new screen until it is gone. `covers` is the folder that keeps artwork, and `begin` gets the
/// window before anything is drawn. What `playback` tells has to come to [`show`], and what `copier` tells
/// to [`show_copying`].
pub fn run_screen(
    playback: Playback,
    copier: Copier,
    covers: PathBuf,
    begin: impl FnOnce(&Window),
) -> anyhow::Result<()> {
    let ui = MainWindow::new()?;
    begin(ui.window());
    controller::start(&ui, playback, Some(copier), Some(covers), false)?;
    controller::open_window()?;
    let result = slint::run_event_loop();
    controller::stop();
    // While it is shown, the window keeps everything in it.
    ui.hide()?;
    Ok(result?)
}

/// Whether the user wants no animations. Lists glide all the same.
pub fn set_calm(calm: bool) {
    controller::post(move |c| c.set_calm(calm));
}

/// How much Android's bars cover at the top, left, bottom and right, in the screen's pixels.
pub fn set_bars(sizes: [i32; 4]) {
    controller::post(move |c| c.set_bars(sizes));
}

/// Whether the network's data is dear. The user may come home or leave at any time.
pub fn set_metered(playback: &Playback, metered: bool) {
    // First, because the player asks for the next track again.
    playback.library().set_metered(metered);
    playback.player().set_sparing(metered);
}

/// The file with a track's cover, fetched if it isn't there yet. May take long.
pub fn cover_file(library: &Library, covers: &Path, track: &LibraryTrack) -> Option<PathBuf> {
    let disk = art::Disk::new(Some(covers.to_owned()));
    art::prepare(library, &disk, track);
    disk.cover(track)
}
