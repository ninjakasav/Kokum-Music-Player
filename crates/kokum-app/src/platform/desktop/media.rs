//! Media keys and the system's media controls: MPRIS on Linux, Now Playing on macOS, and the panel beside
//! the volume on Windows.

#[cfg(windows)]
mod owner;
#[cfg(all(test, windows))]
mod tests;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use kokum_core::{LibraryTrack, encode};
use souvlaki::{
    Error, MediaControlEvent as Event, MediaControls, MediaMetadata, MediaPlayback, MediaPosition,
    PlatformConfig, SeekDirection,
};

use crate::controller::{Controller, post};

/// How far the system's position may be off, in milliseconds. Windows asks for a new one this often.
const MOVED: u64 = 5000;

pub struct Media {
    controls: MediaControls,
    /// `None` when stopped.
    playing: Option<bool>,
    /// The position that the system was told last.
    told_ms: u64,
    /// What it was told last about the track.
    track: LibraryTrack,
    cover: Option<PathBuf>,
    /// After the controls, which end before it.
    #[cfg(windows)]
    owner: owner::Owner,
}

impl Media {
    /// `None` when the system has no media controls, such as without a D-Bus session.
    pub fn new() -> Option<Self> {
        Self::with(|event| post(move |c| handle(c, &event)))
    }

    fn with(handler: impl Fn(Event) + Send + 'static) -> Option<Self> {
        #[cfg(windows)]
        let owner = owner::Owner::new().inspect_err(|e| log::warn!("no media controls: {e}")).ok()?;
        #[cfg(windows)]
        let hwnd = Some(owner.handle());
        #[cfg(not(windows))]
        let hwnd = None;
        let config = PlatformConfig { dbus_name: super::identity::app_id(), display_name: "Kokum", hwnd };
        let result = MediaControls::new(config).and_then(|mut controls| {
            controls.attach(handler)?;
            Ok(controls)
        });
        let controls = result.inspect_err(|e| log::warn!("no media controls: {e:?}")).ok()?;
        Some(Self {
            controls,
            playing: None,
            told_ms: 0,
            track: LibraryTrack::default(),
            cover: None,
            #[cfg(windows)]
            owner,
        })
    }

    /// `cover` is a file with its cover, if there is one already.
    pub fn track(&mut self, track: &LibraryTrack, cover: Option<PathBuf>) {
        (self.track, self.cover) = (track.clone(), cover);
        let url = self.cover.as_deref().and_then(url);
        let mut result = self.tell(url.as_deref());
        // The rest is worth showing without it.
        if url.is_some()
            && let Err(e) = &result
        {
            log::warn!("the media controls' cover: {e:?}");
            result = self.tell(None);
        }
        if let Err(e) = result {
            log::warn!("media controls: {e:?}");
        }
    }

    /// The same track's cover, which took a while.
    pub fn cover(&mut self, cover: Option<PathBuf>) {
        if self.cover != cover {
            self.track(&self.track.clone(), cover);
        }
    }

    fn tell(&mut self, cover_url: Option<&str>) -> Result<(), Error> {
        // It would keep the last track's.
        #[cfg(windows)]
        if cover_url.is_none()
            && let Err(e) = self.owner.clear_cover()
        {
            log::warn!("the media controls' cover: {e}");
        }
        self.controls.set_metadata(MediaMetadata {
            title: Some(&self.track.title),
            artist: Some(&self.track.artist),
            album: Some(&self.track.album),
            duration: Some(Duration::from_millis(self.track.duration_ms)),
            cover_url,
        })
    }

    /// `playing` is `None` when stopped.
    pub fn state(&mut self, playing: Option<bool>, position_ms: u64) {
        (self.playing, self.told_ms) = (playing, position_ms);
        let progress = Some(MediaPosition(Duration::from_millis(position_ms)));
        let state = match playing {
            None => MediaPlayback::Stopped,
            Some(true) => MediaPlayback::Playing { progress },
            Some(false) => MediaPlayback::Paused { progress },
        };
        if let Err(e) = self.controls.set_playback(state) {
            log::warn!("media controls: {e:?}");
        }
    }

    /// Before Kokum ends. Ending them properly takes up to a second, in which a new Kokum would find this one.
    pub fn leave(self) {
        std::mem::forget(self);
    }

    /// Windows doesn't work out the position by itself, nor learns of jumps.
    pub fn moved(&mut self, position_ms: u64) {
        if cfg!(windows) && !self.track.is_radio() && position_ms.abs_diff(self.told_ms) >= MOVED {
            self.state(self.playing, position_ms);
        }
    }
}

/// The file's address, as the system's media controls want it. `None` for names that aren't Unicode.
fn url(file: &Path) -> Option<String> {
    let path = file.to_str()?;
    // There it isn't a real one, but the path as it is.
    let path =
        if cfg!(windows) { path.into() } else { path.split('/').map(encode).collect::<Vec<_>>().join("/") };
    Some(format!("file://{path}"))
}

fn handle(controller: &Rc<Controller>, event: &Event) {
    let player = controller.player();
    let signed =
        |direction: &SeekDirection, ms: i64| if *direction == SeekDirection::Forward { ms } else { -ms };
    match event {
        Event::Play => player.set_paused(false),
        Event::Pause | Event::Stop => player.set_paused(true),
        Event::Toggle => player.toggle(),
        Event::Next => player.next(),
        Event::Previous => player.previous(),
        Event::Seek(direction) => player.seek_by(signed(direction, 10_000)),
        Event::SeekBy(direction, by) => player.seek_by(signed(direction, by.as_millis() as i64)),
        Event::SetPosition(MediaPosition(at)) => player.seek(at.as_millis() as u64),
        Event::Raise => controller.show_window(),
        Event::Quit => drop(slint::quit_event_loop()),
        _ => {}
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn covers_have_an_address() {
        let file = Path::new("/home/me/My Müsic/covers/1/ab-480");
        assert_eq!(url(file).unwrap(), "file:///home/me/My%20M%C3%BCsic/covers/1/ab-480");
    }
}
