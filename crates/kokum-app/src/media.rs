//! Media keys and the system's media controls: MPRIS on Linux, Now Playing on macOS.

use std::rc::Rc;
use std::time::Duration;

use kokum_core::LibraryTrack;
use souvlaki::{
    MediaControlEvent as Event, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};

use crate::controller::{Controller, post};

pub struct Media(MediaControls);

impl Media {
    /// `None` when the system has no media controls, such as without a D-Bus session.
    pub fn new() -> Option<Self> {
        let config =
            PlatformConfig { dbus_name: crate::identity::app_id(), display_name: "Kokum", hwnd: None };
        let result = MediaControls::new(config).and_then(|mut controls| {
            controls.attach(|event: Event| post(move |c| handle(c, &event)))?;
            Ok(controls)
        });
        result.inspect_err(|e| log::warn!("no media controls: {e:?}")).ok().map(Self)
    }

    pub fn track(&mut self, track: &LibraryTrack) {
        let metadata = MediaMetadata {
            title: Some(&track.title),
            artist: Some(&track.artist),
            album: Some(&track.album),
            duration: Some(Duration::from_millis(track.duration_ms)),
            cover_url: None,
        };
        if let Err(e) = self.0.set_metadata(metadata) {
            log::warn!("media controls: {e:?}");
        }
    }

    /// `playing` is `None` when stopped.
    pub fn state(&mut self, playing: Option<bool>, position_ms: u64) {
        let progress = Some(MediaPosition(Duration::from_millis(position_ms)));
        let state = match playing {
            None => MediaPlayback::Stopped,
            Some(true) => MediaPlayback::Playing { progress },
            Some(false) => MediaPlayback::Paused { progress },
        };
        if let Err(e) = self.0.set_playback(state) {
            log::warn!("media controls: {e:?}");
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
