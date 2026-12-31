//! Playback through libmpv, with Kokum's own queue on top.
//!
//! One thread owns mpv. mpv's playlist never holds more than the current track and the next one:
//! preloading the next is what makes playback gapless. Needs mpv 0.38 or newer.

mod command;
mod device;
mod engine;
mod equalizer;
mod events;
mod fill;
mod gain;
mod levels;
#[cfg(target_os = "linux")]
mod pulse;
mod queue;
mod sound;
mod speakers;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use kokum_core::{LibraryTrack, Move, StreamSource};

use command::{Command, QueueCommand, SoundCommand};
pub use device::Device;
pub use equalizer::{EQ_BANDS, EQ_RANGE, Gains, frequency};
pub use fill::{Fill, FillChoice, Layout, layout_for};
pub use gain::ReplayGain;
pub use levels::{BANDS, Levels};
pub use queue::Repeat;
pub use speakers::Speakers;

/// What the system calls the program that plays.
const CLIENT_NAME: &str = "Kokum";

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
    /// Whether the music is silent because it still has to come from somewhere.
    Loading(bool),
    /// What a radio station says it is playing.
    StreamTitle(String),
    /// How loud the music is right now. Sent about 30 times per second while playing, once
    /// [`Player::measure_levels`] has asked for it.
    Levels(Levels),
    /// The outputs that can be chosen; sent once at the start, and when one comes or goes.
    Devices(Vec<Device>),
    /// The output that the music comes from has changed, or what is known about it; `None` if it isn't
    /// known at all.
    Speakers(Option<Speakers>),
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

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Plays without a sound device, in real time; for tests and screenshots.
    pub silent: bool,
    /// A file with the certificates to trust, where mpv doesn't find the system's by itself.
    pub certificates: Option<PathBuf>,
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
        self.send(Command::Queue(QueueCommand::Play { tracks, index }));
    }
    /// Brings back a queue without playing it, or opening anything: the current track goes on from
    /// `ms` once it is played. `tracks` are those of the snapshot; `None` if one is gone.
    pub fn restore(&self, snapshot: Snapshot, tracks: Vec<Option<LibraryTrack>>, ms: u64) {
        self.send(Command::Queue(QueueCommand::Restore { snapshot, tracks, ms }));
    }
    /// Puts tracks after the current one, or at the end of the queue. Doesn't start playback.
    pub fn add(&self, tracks: Vec<LibraryTrack>, next: bool) {
        self.send(Command::Queue(QueueCommand::Add { tracks, next }));
    }
    /// Puts tracks at the end of the queue, unless its last track is no longer the one with the id
    /// `after`.
    pub fn extend(&self, tracks: Vec<LibraryTrack>, after: i64) {
        self.send(Command::Queue(QueueCommand::Extend { tracks, after }));
    }
    /// Takes tracks out of the queue that haven't been played yet.
    pub fn remove_upcoming(&self, ids: Vec<i64>) {
        self.send(Command::Queue(QueueCommand::RemoveUpcoming(ids)));
    }
    /// Moves tracks to other places after the current one, whose row is 0, until one of them isn't in its
    /// row by now.
    pub fn move_upcoming(&self, moves: Vec<Move>) {
        self.send(Command::Queue(QueueCommand::Move(moves)));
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
        self.send(Command::Sound(SoundCommand::Volume(volume)));
    }
    /// Makes everything quieter for a while, from 1 to 0, whatever the volume is.
    pub fn set_fade(&self, fade: f32) {
        self.send(Command::Sound(SoundCommand::Fade(fade)));
    }
    /// Stops when the current track has ended. The next one then waits, as after [`Player::restore`]. This
    /// holds for one stop, and for whatever track is the current one by then.
    pub fn stop_after_track(&self, on: bool) {
        self.send(Command::StopAfter(on));
    }
    pub fn set_shuffle(&self, on: bool) {
        self.send(Command::Queue(QueueCommand::Shuffle(on)));
    }
    /// Takes a source's tracks out of the queue.
    pub fn remove_source(&self, source_id: i64) {
        self.send(Command::Queue(QueueCommand::RemoveSource(source_id)));
    }
    /// For a visualizer. Switching it while a track plays may be heard as a tiny gap.
    pub fn measure_levels(&self, on: bool) {
        self.send(Command::Sound(SoundCommand::MeasureLevels(on)));
    }
    /// Where the music goes; `None` is the system's default, which also helps out while the device isn't
    /// there.
    pub fn set_device(&self, device: Option<Device>) {
        self.send(Command::Sound(SoundCommand::Device(device)));
    }
    /// All zero for none. May come many times a second while something plays.
    pub fn set_equalizer(&self, gains: Gains) {
        self.send(Command::Sound(SoundCommand::Equalizer(gains)));
    }
    /// Surround fill for each output, by [`Speakers::name`]. The others have none.
    pub fn set_fills(&self, fills: HashMap<String, Fill>) {
        self.send(Command::Sound(SoundCommand::Fills(fills)));
    }
    pub fn set_replay_gain(&self, mode: ReplayGain) {
        self.send(Command::Sound(SoundCommand::ReplayGain(mode)));
    }
    /// Whether the network's data is dear. Then less of each track is loaded ahead of time. The tracks to
    /// come are resolved again.
    pub fn set_sparing(&self, on: bool) {
        self.send(Command::Spare(on));
    }
    pub fn set_repeat(&self, repeat: Repeat) {
        self.send(Command::Queue(QueueCommand::Repeat(repeat)));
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
