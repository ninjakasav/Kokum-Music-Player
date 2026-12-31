//! What [`Player`](crate::Player) asks of its thread.

use std::collections::HashMap;

use kokum_core::{LibraryTrack, Move};

use crate::speakers::Detected;
use crate::{Device, Fill, Gains, Repeat, ReplayGain, Snapshot};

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
    /// The next track waits once the current one has ended.
    StopAfter(bool),
    /// Data is dear, or no longer.
    Spare(bool),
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
    /// Comes on top of the volume.
    Fade(f32),
    Equalizer(Gains),
    Device(Option<Device>),
    ReplayGain(ReplayGain),
    Fills(HashMap<String, Fill>),
    /// The sound server has news.
    #[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "only Linux detects them"))]
    Detected(Option<Detected>),
    MeasureLevels(bool),
}
