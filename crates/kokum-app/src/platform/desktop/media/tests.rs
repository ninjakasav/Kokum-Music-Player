//! Asks Windows itself what it shows, and presses the buttons there.

use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};
use windows::core::Result;

use super::*;

const LIMIT: Duration = Duration::from_secs(10);

/// Handles the window's messages, as the event loop does, until there is a result.
fn wait_for<T>(what: &str, mut get: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        let mut message = MSG::default();
        // SAFETY: the message outlives the calls, and is only used if there was one.
        unsafe {
            while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
        if let Some(value) = get() {
            return value;
        }
        assert!(start.elapsed() < LIMIT, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn title(session: &Session) -> Result<String> {
    Ok(session.TryGetMediaPropertiesAsync()?.join()?.Title()?.to_string())
}

fn has_cover(session: &Session) -> Result<bool> {
    let properties = session.TryGetMediaPropertiesAsync()?.join()?;
    // Without one there is an error that means success.
    let Ok(cover) = properties.Thumbnail() else { return Ok(false) };
    Ok(cover.OpenReadAsync()?.join()?.Size()? > 0)
}

fn status(session: &Session) -> Option<Status> {
    session.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()).ok()
}

fn position(session: &Session) -> Option<Duration> {
    session.GetTimelineProperties().and_then(|times| times.Position()).ok().map(Duration::from)
}

fn event(events: &Receiver<Event>) -> Event {
    wait_for("the event", || events.try_recv().ok())
}

#[test]
fn windows_shows_the_track_and_its_buttons_work() {
    let (sender, events) = channel();
    let mut media = Media::with(move |event| drop(sender.send(event))).unwrap();
    let track = LibraryTrack {
        // Without a source it would be a radio station.
        source_id: 1,
        title: "Kokum's test".into(),
        artist: "Somebody".into(),
        duration_ms: 200_000,
        ..LibraryTrack::default()
    };
    media.track(&track, None);
    media.state(Some(true), 0);

    let manager = Manager::RequestAsync().unwrap().join().unwrap();
    let session = wait_for("the track", || {
        let sessions = manager.GetSessions().ok()?;
        sessions.into_iter().find(|s| title(s).is_ok_and(|title| title == track.title))
    });
    wait_for("the state", || (status(&session) == Some(Status::Playing)).then_some(()));

    assert!(!has_cover(&session).unwrap());
    let dir = tempfile::tempdir().unwrap();
    // Like those that Kokum keeps: the name doesn't say what it is.
    let file = dir.path().join("cover-480");
    image::RgbImage::new(480, 480).save_with_format(&file, image::ImageFormat::Jpeg).unwrap();
    media.cover(Some(file));
    wait_for("the cover", || has_cover(&session).is_ok_and(|has| has).then_some(()));
    media.track(&track, None);
    wait_for("no cover", || has_cover(&session).is_ok_and(|has| !has).then_some(()));
    // One that isn't there doesn't keep the rest away.
    let other = LibraryTrack { title: "Kokum's other test".into(), ..track };
    media.track(&other, Some(dir.path().join("gone")));
    wait_for("the other track", || title(&session).is_ok_and(|title| title == other.title).then_some(()));

    session.TryPauseAsync().unwrap().join().unwrap();
    assert_eq!(event(&events), Event::Pause);
    session.TrySkipNextAsync().unwrap().join().unwrap();
    assert_eq!(event(&events), Event::Next);
    // In units of 100 nanoseconds.
    session.TryChangePlaybackPositionAsync(900_000_000).unwrap().join().unwrap();
    assert_eq!(event(&events), Event::SetPosition(MediaPosition(Duration::from_secs(90))));

    media.moved(90_000);
    wait_for("the position", || position(&session).filter(|at| *at >= Duration::from_secs(90)));
    media.state(Some(false), 90_000);
    wait_for("the pause", || (status(&session) == Some(Status::Paused)).then_some(()));
}
