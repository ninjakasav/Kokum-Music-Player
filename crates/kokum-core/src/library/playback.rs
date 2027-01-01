//! What a track needs to be played and shown, and telling its source about plays.

use std::time::Instant;

use super::Library;
use crate::db::{METERED_QUALITY, Play};
use crate::offline::Quality;
use crate::provider::*;
use crate::{Error, LibraryTrack, Lyrics, Result, locked, radio};

/// Hardly anybody hears a difference on the way, and lossless files are about five times as large.
const DEFAULT_METERED: Quality = Quality::Limited(192);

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
        let provider = self.provider(track.source_id)?;
        let source = match self.stream_quality()? {
            Quality::Original => provider.stream(&track.remote_id)?,
            Quality::Limited(kbps) => provider.stream_limited(&track.remote_id, kbps)?,
        };
        Ok(StreamSource { gain, ..source })
    }

    fn stream_quality(&self) -> Result<Quality> {
        if !self.is_metered() {
            return Ok(Quality::Original);
        }
        self.metered_quality()
    }

    /// What plays where data is dear.
    pub fn metered_quality(&self) -> Result<Quality> {
        let saved = self.db().preference(METERED_QUALITY)?;
        Ok(saved.map_or(DEFAULT_METERED, |q| Quality::named(&q)))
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

    /// Counts a play here, and tells the source's server. Plays that it misses are told later, by the
    /// next play or sync.
    pub fn report_playback(&self, track: &LibraryTrack, report: PlaybackReport) -> Result<()> {
        if let PlaybackReport::Played { at } = report {
            self.db().record_play(track.id, at)?;
        }
        let provider = self.provider(track.source_id)?;
        if !provider.capabilities().playback_reports {
            return Ok(());
        }
        if self.is_away(track.source_id) {
            return Err(Error::Offline("its source can\u{2019}t be reached".into()));
        }
        match report {
            PlaybackReport::Started => provider.report_playback(&track.remote_id, report),
            PlaybackReport::Played { .. } => self.tell_plays(track.source_id),
        }
    }

    /// Tells a source's server about every play that it hasn't heard of, oldest first: for some, the last
    /// one they hear of is the latest.
    pub(super) fn tell_plays(&self, source: i64) -> Result<()> {
        let provider = self.provider(source)?;
        if !provider.capabilities().playback_reports || !locked(&self.telling).insert(source) {
            // Whoever is at it takes the new ones along.
            return Ok(());
        }
        let result = self.tell_missed(source, &*provider);
        if result.is_err() {
            locked(&self.telling).remove(&source);
        }
        result
    }

    fn tell_missed(&self, source: i64, provider: &dyn LibraryProvider) -> Result<()> {
        let mut after = 0;
        while let Some(play) = self.next_missed(source, after)? {
            after = play.id;
            let told = provider.report_playback(&play.remote_id, PlaybackReport::Played { at: play.at });
            match told {
                Ok(()) => self.db().play_reported(play.id)?,
                Err(e) if !answers(provider, &e) => return Err(e),
                Err(Error::NotFound(_)) => {
                    log::info!("source {source} no longer has a track that was played");
                    self.db().play_reported(play.id)?;
                }
                // It doesn't hold up the others.
                Err(e) => log::warn!("source {source} refused a play: {e}"),
            }
        }
        Ok(())
    }

    /// When there is none, this also ends the telling, before anybody can add another.
    fn next_missed(&self, source: i64, after: i64) -> Result<Option<Play>> {
        let mut telling = locked(&self.telling);
        let play = self.db().missed_play(source, after)?;
        if play.is_none() {
            telling.remove(&source);
        }
        Ok(play)
    }
}

/// Whether the server is there and only refused this one play. Something in front of it may answer, too.
fn answers(provider: &dyn LibraryProvider, e: &Error) -> bool {
    !matches!(e, Error::Offline(_) | Error::Auth(_) | Error::Secrets(_) | Error::Certificate { .. })
        && provider.check().is_ok()
}
