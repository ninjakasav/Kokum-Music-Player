//! What plays, and what follows from it: the queue, Autoplay, counting plays, and the place to go on from
//! after a restart.
//!
//! None of this needs a window, nor knows that there is one. It belongs to the whole program, and tells
//! what happens as [`Notice`]s, which come from several threads.

mod resume;
mod sleep;
pub mod sound;
#[cfg(test)]
mod tests;

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, Once, Weak};
use std::time::Instant;

use kokum_core::{Library, LibraryTrack, Move, PlaybackReport, locked, now};
use kokum_player::{Event, Options, Player, Repeat, Snapshot};

use self::resume::Saved;
use self::sleep::Sleep;
use crate::autoplay::Autoplay;
use crate::listening::Listening;

/// What there is to show.
#[derive(Debug)]
#[expect(clippy::large_enum_variant, reason = "almost all of them are the large one")]
pub enum Notice {
    /// From the player, after everything here has followed it.
    Player(Event),
    /// This track counts as played, in the library, too.
    Counted(i64),
    /// The queue from before the restart is back, and is shuffled or not.
    Shuffled(bool),
    /// How long until the sleep timer ends the music; empty if it is off.
    Sleep(String),
    /// Something for the user to read.
    Trouble(String),
}

/// Every clone is the same one.
#[derive(Clone)]
pub struct Playback(Arc<Shared>);

struct Shared {
    library: Arc<Library>,
    player: Player,
    /// Commands go to the player while this is locked, so that no other thread's come in between. They
    /// never wait.
    state: Mutex<State>,
    /// What the library has of it. Locked while it is written there, so that the newest comes last.
    saved: Mutex<Saved>,
    /// What was before the restart is back.
    restored: Once,
    save: Sender<()>,
    inputs: Sender<Input>,
    tell: Box<dyn Fn(Notice) + Send + Sync>,
}

/// For the thread that follows the player.
#[expect(clippy::large_enum_variant, reason = "almost all of them are the large one")]
enum Input {
    Player(Event),
    /// The sleep timer was set.
    Sleep,
    /// There is a new screen, which knows nothing yet.
    Repeat,
}

#[derive(Default)]
struct State {
    /// Begins with the current track.
    queue: Vec<LibraryTrack>,
    listening: Listening,
    autoplay: Autoplay,
    repeat: Repeat,
    playing: bool,
    /// The player's queue, once there was one.
    snapshot: Option<Snapshot>,
    /// What was before the restart is back, or on its way.
    begun: bool,
    /// The player has got something from before the restart.
    found: bool,
    /// The user has played something since the start.
    chosen: bool,
    sleep: Sleep,
    /// As they are now: the player keeps them as they were when they were queued.
    stations: Vec<LibraryTrack>,
}

impl Playback {
    /// `tell` must not wait for anything.
    pub fn new(
        library: Arc<Library>,
        options: &Options,
        tell: impl Fn(Notice) + Send + Sync + 'static,
    ) -> Result<Self, kokum_player::Error> {
        let resolver = library.clone();
        let (inputs, received) = channel();
        let events = inputs.clone();
        let player = Player::new(
            options,
            move |track| resolver.stream(track).map_err(|e| e.to_string()),
            move |event| drop(events.send(Input::Player(event))),
        )?;
        let (save, wake) = channel();
        let shared = Arc::new(Shared {
            library,
            player,
            state: Mutex::default(),
            saved: Mutex::default(),
            restored: Once::new(),
            save,
            inputs,
            tell: Box::new(tell),
        });
        let (follower, saver) = (Arc::downgrade(&shared), Arc::downgrade(&shared));
        spawn("playback", move || follow(&follower, &received));
        // Apart, because the library may be busy for a while.
        spawn("saving", move || resume::keep_saving(&saver, &wake));
        Ok(Self(shared))
    }

    pub fn library(&self) -> &Arc<Library> {
        &self.0.library
    }

    /// For everything that only the player has to know.
    pub fn player(&self) -> &Player {
        &self.0.player
    }

    fn state<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut locked(&self.0.state))
    }

    /// The current track. It may be newer than the last [`Notice`] that arrived.
    pub fn track(&self) -> Option<LibraryTrack> {
        self.state(|s| s.listening.track().cloned())
    }

    /// The same, unless it is a radio station.
    pub fn song(&self) -> Option<LibraryTrack> {
        self.track().filter(|t| !t.is_radio())
    }

    pub fn position_ms(&self) -> u64 {
        self.state(|s| s.listening.position_ms())
    }

    pub fn queue(&self) -> Vec<LibraryTrack> {
        self.state(|s| s.queue.clone())
    }

    /// How many tracks to come are Autoplay's.
    pub fn autoplayed(&self) -> usize {
        self.state(|s| s.autoplay.waiting(&s.queue).len())
    }

    /// Tracks that have an order are heard in it; from others, only the one in `row` plays, and Autoplay
    /// finds what follows.
    pub fn play(&self, mut tracks: Vec<LibraryTrack>, row: usize, has_an_order: bool) {
        if row >= tracks.len() {
            return;
        }
        self.state(|s| {
            s.chosen = true;
            s.autoplay.restart(!has_an_order);
            if has_an_order {
                self.0.player.play(tracks, row);
            } else {
                self.0.player.play(vec![tracks.swap_remove(row)], 0);
            }
        });
    }

    /// The user's own tracks, right after the current one or at the end.
    pub fn add(&self, tracks: Vec<LibraryTrack>, next: bool) {
        self.state(|s| {
            s.chosen = true;
            if s.queue.is_empty() {
                // They begin a new queue, and it goes on after them.
                s.autoplay.restart(true);
            }
            if !next && s.repeat == Repeat::Off {
                // They come before those of Autoplay that nobody has heard yet, and others follow.
                let waiting = s.autoplay.waiting(&s.queue);
                if !waiting.is_empty() {
                    self.0.player.remove_upcoming(waiting);
                }
            }
            tracks.iter().for_each(|t| s.autoplay.adopt(t.id));
            self.0.player.add(tracks, next);
        });
    }

    /// These `tracks` are the user's own choice now, and Autoplay doesn't take them out again.
    pub fn move_upcoming(&self, tracks: &[i64], moves: Vec<Move>) {
        self.state(|s| {
            tracks.iter().for_each(|&track| s.autoplay.adopt(track));
            self.0.player.move_upcoming(moves);
        });
    }

    pub fn repeat(&self) -> Repeat {
        self.state(|s| s.repeat)
    }

    pub fn set_repeat(&self, repeat: Repeat) {
        self.state(|s| {
            s.repeat = repeat;
            self.0.player.set_repeat(repeat);
            self.0.follow_sleep(s);
        });
        self.0.save_soon();
        self.0.extend();
    }

    /// The current track has new details, if it is this one.
    pub fn update(&self, track: LibraryTrack) {
        self.state(|s| {
            if s.listening.id() == Some(track.id) {
                s.listening.update(track);
            }
        });
    }

    pub fn set_favorite(&self, id: i64, favorite: bool) {
        self.state(|s| s.listening.set_favorite(id, favorite));
    }

    /// Radio stations were edited. Returns the current one, if that has changed.
    pub fn update_stations(&self, stations: Vec<LibraryTrack>) -> Option<LibraryTrack> {
        self.state(|s| {
            s.stations = stations;
            let old = s.listening.station()?;
            let new = s.stations.iter().find(|new| new.id == old.id && *new != old)?.clone();
            s.listening.update(new.clone());
            Some(new)
        })
    }
}

/// Follows the player and the clock until the end.
fn follow(shared: &Weak<Shared>, inputs: &Receiver<Input>) {
    // When the sleep timer has something to do.
    let mut due: Option<Instant> = None;
    loop {
        let input = match due {
            Some(due) => inputs.recv_timeout(due.saturating_duration_since(Instant::now())),
            None => inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let Some(shared) = shared.upgrade() else { return };
        match input {
            Ok(Input::Player(event)) => shared.player_event(event),
            Ok(Input::Repeat) => shared.tell_again(),
            Ok(Input::Sleep) | Err(RecvTimeoutError::Timeout) => due = shared.sleep_tick(),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().name(name.into()).spawn(work).expect("a thread starts");
}

impl Shared {
    fn player_event(self: &Arc<Self>, mut event: Event) {
        let mut report = None;
        {
            let mut state = locked(&self.state);
            match &mut event {
                Event::Queue { upcoming } => {
                    upcoming.iter_mut().for_each(|t| state.renew(t));
                    if upcoming.is_empty() {
                        state.listening = Listening::default();
                    }
                    state.autoplay.queue_changed(upcoming);
                    state.queue.clone_from(upcoming);
                    self.follow_sleep(&mut state);
                }
                Event::Changed(snapshot) => state.snapshot = Some(snapshot.clone()),
                Event::Restored { track, ms } => {
                    state.renew(track);
                    state.listening = Listening::to(track.clone(), *ms);
                }
                Event::Started(track) => {
                    state.renew(track);
                    if !track.is_radio() {
                        let skipped = state.listening.skipped();
                        state.autoplay.started(track.id, skipped);
                    }
                    state.listening = Listening::to(track.clone(), 0);
                    state.playing = true;
                    report = Some((track.clone(), PlaybackReport::Started));
                }
                Event::Position { ms, duration_ms } => {
                    let played = state.listening.moved(*ms, *duration_ms);
                    report = played.map(|track| (track, PlaybackReport::Played { at: now() }));
                }
                Event::Paused(paused) => state.playing = !*paused,
                Event::Stopped => {
                    state.playing = false;
                    state.listening.end();
                }
                _ => {}
            }
        }
        let extend = matches!(event, Event::Queue { .. });
        let save = matches!(event, Event::Changed(_) | Event::Paused(true) | Event::Stopped);
        let stopped = event == Event::Stopped;
        (self.tell)(Notice::Player(event));
        if save {
            self.save_soon();
        }
        if stopped {
            self.sleep_stopped();
        }
        if extend {
            self.extend();
        }
        if let Some((track, report)) = report {
            self.report(track, report);
        }
    }

    /// What a new screen has to show.
    fn tell_again(&self) {
        let state = locked(&self.state);
        let Some(track) = state.listening.track().cloned() else { return };
        let (upcoming, ms) = (state.queue.clone(), state.listening.position_ms());
        let paused = !state.playing;
        let shuffle = state.snapshot.as_ref().is_some_and(|s| s.shuffle);
        drop(state);
        (self.tell)(Notice::Shuffled(shuffle));
        for event in [Event::Queue { upcoming }, Event::Restored { track, ms }, Event::Paused(paused)] {
            (self.tell)(Notice::Player(event));
        }
        // It may be running.
        let _ = self.inputs.send(Input::Sleep);
    }

    /// Tells the library, and through it the track's server.
    fn report(self: &Arc<Self>, track: LibraryTrack, report: PlaybackReport) {
        if track.is_radio() {
            return;
        }
        let (library, shared) = (self.library.clone(), Arc::downgrade(self));
        spawn("report", move || {
            if let Err(e) = library.report_playback(&track, report) {
                log::warn!("playback wasn't reported: {e}");
            }
            if let (PlaybackReport::Played { .. }, Some(shared)) = (report, shared.upgrade()) {
                (shared.tell)(Notice::Counted(track.id));
            }
        });
    }

    /// Looks for more tracks if the queue is about to end.
    fn extend(self: &Arc<Self>) {
        let request = {
            let mut state = locked(&self.state);
            // A queue that waits for its first track isn't about to end.
            if state.listening.track().is_none() {
                return;
            }
            let repeats = state.repeat != Repeat::Off;
            let Some(request) = state.autoplay.request(&state.queue, repeats) else { return };
            state.autoplay.pending = true;
            request
        };
        let (library, shared) = (self.library.clone(), Arc::downgrade(self));
        spawn("autoplay", move || {
            let found = library.autoplay(&request.seeds, &request.heard, request.count);
            if let Some(shared) = shared.upgrade() {
                shared.extend_with(found, request.after);
            }
        });
    }

    fn extend_with(self: &Arc<Self>, found: kokum_core::Result<Vec<LibraryTrack>>, after: i64) {
        let mut state = locked(&self.state);
        state.autoplay.pending = false;
        if state.queue.last().map(|t| t.id) != Some(after) {
            // It has changed meanwhile.
            drop(state);
            return self.extend();
        }
        match found {
            Ok(tracks) if tracks.is_empty() || !state.autoplay.is_on() => {}
            Ok(tracks) => {
                state.autoplay.offered(&tracks);
                self.player.extend(tracks, after);
            }
            Err(e) => log::warn!("Autoplay found nothing: {e}"),
        }
    }
}

impl State {
    /// Puts a station's details as they are now into `track`, if it is one.
    fn renew(&self, track: &mut LibraryTrack) {
        if let Some(station) = self.stations.iter().find(|s| track.is_radio() && s.id == track.id) {
            track.clone_from(station);
        }
    }
}
