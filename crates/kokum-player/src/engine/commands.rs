//! What the engine does when it is told to.

use kokum_core::LibraryTrack;

use super::{Engine, try_mpv};
use crate::command::{Command, QueueCommand, SoundCommand};
use crate::queue::Queue;
use crate::{Event, Snapshot};

/// "Previous" restarts the track after this long.
const RESTART_MS: u64 = 3000;

impl Engine {
    pub(super) fn handle(&mut self, command: Command) {
        match command {
            Command::Queue(command) => self.change_queue(command),
            Command::Sound(command) => self.change_sound(command),
            Command::Jump(offset) => {
                let position = self.queue.position() + offset;
                if self.queue.at(position).is_some() {
                    self.failures = 0;
                    self.start(position);
                }
            }
            Command::Toggle if !self.started => self.restart(),
            Command::Toggle => self.pause(!self.paused),
            Command::Pause(false) if !self.started => self.restart(),
            Command::Pause(paused) => self.pause(paused),
            Command::Next => match self.queue.following() {
                Some(position) => self.start(position),
                None => self.stop(),
            },
            Command::Previous => {
                if self.position_ms() > RESTART_MS && !self.live() {
                    self.seek(0);
                } else if self.queue.len() > 0 {
                    self.start(self.queue.preceding());
                }
            }
            Command::Seek(ms) => self.seek(ms),
            Command::SeekBy(ms) => self.seek(self.position_ms().saturating_add_signed(ms)),
            Command::StopAfter(on) => {
                if on != self.stop_after {
                    self.stop_after = on;
                    self.preload();
                }
            }
            Command::Spare(on) => {
                if self.loading.spare(&self.mpv, on) {
                    // The waiting track was opened for the other network.
                    self.preload();
                }
            }
            Command::Wake | Command::Quit => {}
        }
    }

    fn change_queue(&mut self, command: QueueCommand) {
        match command {
            QueueCommand::Play { tracks, index } => {
                self.queue.set(tracks, index);
                self.failures = 0;
                if self.queue.len() == 0 { self.stop() } else { self.start(self.queue.position()) }
            }
            QueueCommand::Restore { snapshot, tracks, ms } => self.restore(snapshot, tracks, ms),
            QueueCommand::Add { tracks, next } => {
                self.queue.add(tracks, next);
                // First, because opening the next track can take a moment.
                self.report_queue();
                self.preload();
            }
            QueueCommand::Extend { tracks, after } => {
                // Otherwise the queue has changed, and these don't go with it.
                if self.queue.last().is_some_and(|t| t.id == after) {
                    self.change_queue(QueueCommand::Add { tracks, next: false });
                }
            }
            QueueCommand::RemoveUpcoming(ids) => {
                self.queue.remove_upcoming(&ids);
                self.report_queue();
                self.preload();
            }
            QueueCommand::Move(moves) => {
                // Each counts on those before it.
                let moved = moves.into_iter().take_while(|m| self.queue.move_upcoming(m.track, m.from, m.to));
                if moved.count() > 0 {
                    self.report_queue();
                    self.preload();
                }
            }
            QueueCommand::Shuffle(on) => {
                self.queue.set_shuffle(on);
                self.preload();
                self.report_queue();
            }
            QueueCommand::Repeat(repeat) => {
                self.queue.repeat = repeat;
                self.preload();
            }
            QueueCommand::RemoveSource(source_id) => self.remove_source(source_id),
        }
    }

    fn change_sound(&mut self, command: SoundCommand) {
        match command {
            SoundCommand::Volume(volume) => {
                self.volume = volume;
                self.set_loudness();
            }
            SoundCommand::Fade(fade) => {
                self.fade = fade;
                self.set_loudness();
            }
            SoundCommand::Equalizer(gains) => self.sound.equalize(&self.mpv, gains),
            SoundCommand::Device(device) => {
                self.empty_speakers();
                if self.output.choose(&self.mpv, device) {
                    self.report_devices();
                }
                self.fill_speakers();
            }
            SoundCommand::ReplayGain(mode) => {
                self.replay_gain = mode;
                try_mpv("replaygain", self.mpv.set_property("replaygain", mode.name()));
                let fallback = f64::from(mode.fallback(self.source.gain));
                try_mpv("replaygain-fallback", self.mpv.set_property("replaygain-fallback", fallback));
                // The waiting track was opened with the old one.
                self.preload();
            }
            SoundCommand::Fills(fills) => {
                self.fills = fills;
                self.fill_speakers();
            }
            SoundCommand::Detected(detected) => {
                self.follower.update(detected);
                let filled = self.sound.is_filling();
                self.fill_speakers();
                if filled && !self.sound.is_filling() {
                    self.drop_buffered();
                }
            }
            SoundCommand::MeasureLevels(on) => self.sound.measure(&self.mpv, on),
        }
    }

    fn set_loudness(&self) {
        // mpv's scale is already perceptual.
        let volume = f64::from(self.volume.clamp(0.0, 1.0) * self.fade.clamp(0.0, 1.0)) * 100.0;
        try_mpv("volume", self.mpv.set_property("volume", volume));
    }

    fn restore(&mut self, snapshot: Snapshot, tracks: Vec<Option<LibraryTrack>>, ms: u64) {
        let same = self.queue.restore(snapshot, tracks);
        let Some(track) = self.queue.current().cloned() else { return };
        let ms = if same && !track.is_radio() { ms } else { 0 };
        self.resume = Some(ms);
        self.report_queue();
        (self.on_event)(Event::Restored { track, ms });
    }

    fn remove_source(&mut self, source_id: i64) {
        let playing = self.entry.is_some();
        let current_gone = self.queue.remove_source(source_id);
        if !current_gone {
            self.preload();
        } else if self.queue.current().is_some() && playing && !self.paused {
            self.start(self.queue.position());
        } else {
            // Nothing follows, or nothing was playing: don't start by surprise.
            self.queue = Queue::emptied(&self.queue);
            self.stop();
        }
        self.report_queue();
    }
}
