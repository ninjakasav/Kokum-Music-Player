//! Media keys and the system's media controls: MPRIS on Linux, Now Playing on macOS, and the panel beside
//! the volume on Windows.

#[cfg(windows)]
mod owner;
#[cfg(all(test, windows))]
mod tests;

use std::rc::Rc;
use std::time::Duration;

use kokum_core::LibraryTrack;
use souvlaki::{
    MediaControlEvent as Event, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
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
    live: bool,
    /// After the controls, which end before it.
    #[cfg(windows)]
    _owner: owner::Owner,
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
        let config = PlatformConfig { dbus_name: crate::identity::app_id(), display_name: "Kokum", hwnd };
        let result = MediaControls::new(config).and_then(|mut controls| {
            controls.attach(handler)?;
            Ok(controls)
        });
        let controls = result.inspect_err(|e| log::warn!("no media controls: {e:?}")).ok()?;
        Some(Self {
            controls,
            playing: None,
            told_ms: 0,
            live: false,
            #[cfg(windows)]
            _owner: owner,
        })
    }

    pub fn track(&mut self, track: &LibraryTrack) {
        self.live = track.is_radio();
        let metadata = MediaMetadata {
            title: Some(&track.title),
            artist: Some(&track.artist),
            album: Some(&track.album),
            duration: Some(Duration::from_millis(track.duration_ms)),
            cover_url: None,
        };
        if let Err(e) = self.controls.set_metadata(metadata) {
            log::warn!("media controls: {e:?}");
        }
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

    /// Windows doesn't work out the position by itself, nor learns of jumps.
    pub fn moved(&mut self, position_ms: u64) {
        if cfg!(windows) && !self.live && position_ms.abs_diff(self.told_ms) >= MOVED {
            self.state(self.playing, position_ms);
        }
    }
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
