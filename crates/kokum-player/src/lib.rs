//! Playback through libmpv, with Kokum's own queue on top.
//!
//! One thread owns mpv. mpv's playlist never holds more than the current track and the next one:
//! preloading the next is what makes playback gapless. Needs mpv 0.38 or newer.

mod engine;
mod events;
mod levels;
mod queue;

use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use kokum_core::{LibraryTrack, StreamSource};

pub use levels::{BANDS, Levels};
pub use queue::Repeat;

#[derive(Debug, thiserror::Error)]
#[error("libmpv: {0}")]
pub struct Error(#[from] libmpv2::Error);

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The queue, its order or the current track changed. `upcoming` starts with the current track.
    Queue {
        upcoming: Vec<LibraryTrack>,
    },
    /// What to give to [`Player::restore`] to get this queue again. Follows every [`Event::Queue`].
    Changed(Snapshot),
    /// The track that waits to be played, after [`Player::restore`].
    Restored {
        track: LibraryTrack,
        ms: u64,
    },
    /// A track began.
    Started(LibraryTrack),
    /// Sent a few times per second while playing, and after a seek.
    Position {
        ms: u64,
        duration_ms: u64,
    },
    Paused(bool),
    /// What a radio station says it is playing.
    StreamTitle(String),
    /// How loud the music is right now. Sent about 30 times per second while playing, once
    /// [`Player::measure_levels`] has asked for it.
    Levels(Levels),
    /// The queue ended.
    Stopped,
    /// A track couldn't be played and was skipped.
    Failed {
        track: LibraryTrack,
        reason: String,
    },
}

/// A queue without its tracks' details.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// The tracks' ids, in the order without shuffling.
    pub tracks: Vec<i64>,
    /// Indices into `tracks`, in the order they play in.
    pub order: Vec<usize>,
    /// Index into `order`.
    pub position: usize,
    pub shuffle: bool,
}

pub(crate) enum Command {
    Restore {
        snapshot: Snapshot,
        tracks: Vec<Option<LibraryTrack>>,
        ms: u64,
    },
    Play {
        tracks: Vec<LibraryTrack>,
        index: usize,
    },
    /// Puts tracks after the current one, or at the end.
    Add {
        tracks: Vec<LibraryTrack>,
        next: bool,
    },
    /// Puts tracks at the end while the track with this id is the last one.
    Extend {
        tracks: Vec<LibraryTrack>,
        after: i64,
    },
    RemoveUpcoming(Vec<i64>),
    Move {
        id: i64,
        from: usize,
        to: usize,
    },
    /// Plays the nth upcoming track; 0 is the current one.
    Jump(usize),
    Toggle,
    Pause(bool),
    Next,
    Previous,
    Seek(u64),
    SeekBy(i64),
    Volume(f32),
    Shuffle(bool),
    Repeat(Repeat),
    RemoveSource(i64),
    MeasureLevels(bool),
    /// mpv has events waiting.
    Wake,
    Quit,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Plays without a sound device, in real time; for tests and screenshots.
    pub silent: bool,
}

type Resolver = dyn Fn(&LibraryTrack) -> Result<StreamSource, String> + Send;

/// Controls playback from any thread, without blocking.
pub struct Player {
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// `resolve` turns a track into something to open; it and `on_event` run on the player's thread.
    pub fn new(
        options: &Options,
        resolve: impl Fn(&LibraryTrack) -> Result<StreamSource, String> + Send + 'static,
        on_event: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, Error> {
        let (commands, receiver) = channel();
        let wake = commands.clone();
        let engine = engine::Engine::new(options, wake, Box::new(resolve), Box::new(on_event))?;
        let thread = std::thread::Builder::new()
            .name("player".into())
            .spawn(move || engine.run(&receiver))
            .expect("the player thread starts");
        Ok(Self { commands, thread: Some(thread) })
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    pub fn play(&self, tracks: Vec<LibraryTrack>, index: usize) {
        self.send(Command::Play { tracks, index });
    }
    /// Brings back a queue without playing it, or opening anything: the current track goes on from
    /// `ms` once it is played. `tracks` are those of the snapshot; `None` if one is gone.
    pub fn restore(&self, snapshot: Snapshot, tracks: Vec<Option<LibraryTrack>>, ms: u64) {
        self.send(Command::Restore { snapshot, tracks, ms });
    }
    /// Puts tracks after the current one, or at the end of the queue. Doesn't start playback.
    pub fn add(&self, tracks: Vec<LibraryTrack>, next: bool) {
        self.send(Command::Add { tracks, next });
    }
    /// Puts tracks at the end of the queue, unless its last track is no longer the one with the id
    /// `after`.
    pub fn extend(&self, tracks: Vec<LibraryTrack>, after: i64) {
        self.send(Command::Extend { tracks, after });
    }
    /// Takes tracks out of the queue that haven't been played yet.
    pub fn remove_upcoming(&self, ids: Vec<i64>) {
        self.send(Command::RemoveUpcoming(ids));
    }
    /// Moves the track `from` places after the current one to another place after it, unless another
    /// track is there by now.
    pub fn move_upcoming(&self, id: i64, from: usize, to: usize) {
        self.send(Command::Move { id, from, to });
    }
    pub fn jump(&self, upcoming: usize) {
        self.send(Command::Jump(upcoming));
    }
    pub fn toggle(&self) {
        self.send(Command::Toggle);
    }
    pub fn set_paused(&self, paused: bool) {
        self.send(Command::Pause(paused));
    }
    pub fn next(&self) {
        self.send(Command::Next);
    }
    /// Restarts the track, or goes back when it has only just begun.
    pub fn previous(&self) {
        self.send(Command::Previous);
    }
    pub fn seek(&self, ms: u64) {
        self.send(Command::Seek(ms));
    }
    pub fn seek_by(&self, ms: i64) {
        self.send(Command::SeekBy(ms));
    }
    /// From 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        self.send(Command::Volume(volume));
    }
    pub fn set_shuffle(&self, on: bool) {
        self.send(Command::Shuffle(on));
    }
    /// Takes a source's tracks out of the queue.
    pub fn remove_source(&self, source_id: i64) {
        self.send(Command::RemoveSource(source_id));
    }
    /// For a visualizer. Switching it while a track plays may be heard as a tiny gap.
    pub fn measure_levels(&self, on: bool) {
        self.send(Command::MeasureLevels(on));
    }
    pub fn set_repeat(&self, repeat: Repeat) {
        self.send(Command::Repeat(repeat));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
