//! Keeps surround fill in step with the track, the output and the settings.

use libmpv2::Mpv;

use super::{Engine, try_mpv};
use crate::fill::{self, layout_for};
use crate::{Event, Speakers};

#[cfg(target_os = "linux")]
pub(super) fn watch(
    wake: std::sync::mpsc::Sender<crate::command::Command>,
) -> Option<crate::pulse::WatchGuard> {
    use crate::command::{Command, SoundCommand};
    crate::pulse::watch(move |detected| {
        let _ = wake.send(Command::Sound(SoundCommand::Detected(detected)));
    })
}

impl Engine {
    /// Before the music goes to another output: headphones must not get it. mpv makes its filters anew
    /// there.
    pub(super) fn empty_speakers(&mut self) {
        self.sound.fill(&self.mpv, None);
        self.sound.settle(&self.mpv);
        self.follower.moved();
    }

    pub(super) fn fill_speakers(&mut self) {
        let speakers = self.follower.speakers(self.output.used());
        let filter = speakers.as_ref().and_then(|s| self.filter_for(s));
        self.sound.fill(&self.mpv, filter);
        if speakers != self.speakers {
            self.speakers.clone_from(&speakers);
            (self.on_event)(Event::Speakers(speakers));
        }
    }

    /// The system has already sent the music to other speakers, perhaps headphones. mpv would first play
    /// what it has ready, still filled and thus too loud; going to the same place again drops that.
    pub(super) fn drop_buffered(&mut self) {
        if self.loaded && !self.live() {
            self.sound.settle(&self.mpv);
            try_mpv("seek", self.mpv.command("seek", &["0", "relative+exact"]));
            self.sound.forget_levels();
        }
    }

    fn filter_for(&self, speakers: &Speakers) -> Option<String> {
        let fill = self.fills.get(&speakers.name)?;
        fill::filter(fill, layout_for(fill, speakers)?, self.channels)
    }

    /// mpv waits meanwhile, so that the first sound of a track is right already.
    pub(super) fn file_opened(&mut self) {
        self.channels = channels(&self.mpv);
        self.sound.settle(&self.mpv);
        self.fill_speakers();
    }
}

/// How many channels the open file has, if it says so.
fn channels(mpv: &Mpv) -> Option<i64> {
    let count = mpv.get_property::<i64>("track-list/count").ok()?;
    let audio =
        |i: &i64| mpv.get_property::<String>(&format!("track-list/{i}/type")).is_ok_and(|t| t == "audio");
    let track = (0..count).find(audio)?;
    mpv.get_property(&format!("track-list/{track}/demux-channel-count")).ok()
}
