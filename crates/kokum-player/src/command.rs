//! What [`Player`](crate::Player) asks of its thread.

use kokum_core::{LibraryTrack, Move};

use crate::{Device, Repeat, ReplayGain, Snapshot};

pub enum Command {
    Queue(QueueCommand),
    Sound(SoundCommand),
    /// Plays the nth upcoming track; 0 is the current one.
    Jump(usize),
    Toggle,
    Pause(bool),
    Next,
    Previous,
    Seek(u64),
    SeekBy(i64),
    /// mpv has events waiting.
    Wake,
    Quit,
}

pub enum QueueCommand {
    Play {
        tracks: Vec<LibraryTrack>,
        index: usize,
    },
    Restore {
        snapshot: Snapshot,
        tracks: Vec<Option<LibraryTrack>>,
        ms: u64,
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
    Move(Vec<Move>),
    Shuffle(bool),
    Repeat(Repeat),
    RemoveSource(i64),
}

pub enum SoundCommand {
    Volume(f32),
    Device(Option<Device>),
    ReplayGain(ReplayGain),
    MeasureLevels(bool),
}
