//! What a track needs to be played and shown, and telling its source about plays.

use std::time::Instant;

use super::Library;
use crate::provider::*;
use crate::{Error, LibraryTrack, Lyrics, Result, locked, now, radio};

impl Library {
    /// What to play: the copy on this computer, if there is one.
    pub fn stream(&self, track: &LibraryTrack) -> Result<StreamSource> {
        if track.is_radio() {
            return Ok(StreamSource { location: radio::stream(&track.remote_id)?, ..Default::default() });
        }
        let gain = self.db().gain(track.id)?;
        if let Some(copy) = self.copy_of(track)? {
            return Ok(StreamSource { location: copy, gain, ..Default::default() });
        }
        if self.is_away(track.source_id) {
            return Err(Error::Offline("its source can\u{2019}t be reached".into()));
        }
        *locked(&self.streamed) = Some(Instant::now());
        let source = self.provider(track.source_id)?.stream(&track.remote_id)?;
        Ok(StreamSource { gain, ..source })
    }

    pub fn artwork(&self, track: &LibraryTrack, size: u32) -> Result<Option<Vec<u8>>> {
        match &track.artwork_id {
            Some(id) if track.source_id == radio::RADIO => self.db().picture(id),
            Some(id) => self.provider(track.source_id)?.artwork(id, size),
            None => Ok(None),
        }
    }

    /// From the track's source. Kokum asks nobody else, because they would learn what is played.
    pub fn lyrics(&self, track: &LibraryTrack) -> Result<Option<Lyrics>> {
        if track.is_radio() { Ok(None) } else { self.provider(track.source_id)?.lyrics(track) }
    }

    pub fn report_playback(&self, track: &LibraryTrack, report: PlaybackReport) -> Result<()> {
        let play = match report {
            PlaybackReport::Played => self.db().record_play(track.id, now())?,
            PlaybackReport::Started => None,
        };
        let provider = self.provider(track.source_id)?;
        if provider.capabilities().playback_reports {
            provider.report_playback(&track.remote_id, report)?;
            if let Some(play) = play {
                self.db().play_reported(play)?;
            }
        }
        Ok(())
    }
}
