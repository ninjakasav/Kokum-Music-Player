//! The queue and the place in it, kept for the next start.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Weak};

use kokum_core::{LibraryTrack, Result, locked};
use kokum_player::Repeat;

use super::{Input, Notice, Playback, Shared, State, spawn};
use crate::choice::Choice;
use crate::saved::{Place, Queue};

/// The preferences' names.
const QUEUE: &str = "queue";
const PLACE: &str = "queue-place";
const REPEAT: &str = "repeat";

/// What the library has. Empty for what isn't known.
#[derive(Default)]
pub(super) struct Saved {
    queue: String,
    place: String,
    repeat: Repeat,
}

struct Found {
    queue: Queue,
    place: Place,
    tracks: Vec<Option<LibraryTrack>>,
}

impl Playback {
    /// Goes on as before the restart: at once with what repeats, and with the queue when it is there. Later
    /// calls are for new screens, which are told how things are.
    pub fn restore(&self) {
        if !self.begin() {
            let _ = self.0.inputs.send(Input::Repeat);
            return;
        }
        let shared = Arc::downgrade(&self.0);
        spawn("restore", move || {
            if let Some(shared) = shared.upgrade() {
                shared.restore_queue();
            }
        });
    }

    /// Plays on where the music ended, also when that was before a restart. There may be no window yet.
    /// Returns whether there is anything to play. Waits for the library.
    #[cfg_attr(not(any(phone, test)), expect(dead_code, reason = "only a phone plays without a window"))]
    pub fn resume(&self) -> bool {
        self.begin();
        self.0.restore_queue();
        let any = self.state(|s| s.found || s.listening.track().is_some());
        if any {
            self.0.player.set_paused(false);
        }
        any
    }

    /// What repeats, and how it sounds. Returns whether this was the first time.
    fn begin(&self) -> bool {
        if self.state(|s| std::mem::replace(&mut s.begun, true)) {
            return false;
        }
        let repeat = Repeat::named(self.saved(REPEAT).as_deref());
        locked(&self.0.saved).repeat = repeat;
        self.state(|s| s.repeat = repeat);
        self.0.player.set_repeat(repeat);
        self.restore_sound();
        true
    }

    pub(super) fn saved(&self, key: &str) -> Option<String> {
        self.0.library.db().preference(key).unwrap_or_else(|e| {
            log::warn!("{e}");
            None
        })
    }

    /// Before the program ends, when nothing else would get to it.
    pub fn save_now(&self) {
        if let Err(e) = self.0.save() {
            log::warn!("the queue wasn't saved: {e}");
        }
    }
}

/// Saves when it is asked to, until the end.
pub(super) fn keep_saving(shared: &Weak<Shared>, wake: &Receiver<()>) {
    while wake.recv().is_ok() {
        // Once is enough for all that was asked meanwhile.
        while wake.try_recv().is_ok() {}
        let Some(shared) = shared.upgrade() else { return };
        if let Err(e) = shared.save() {
            (shared.tell)(Notice::Trouble(e.to_string()));
        }
    }
}

impl Shared {
    pub(super) fn save_soon(&self) {
        let _ = self.save.send(());
    }

    /// Writes what has changed since the last time.
    fn save(&self) -> Result<()> {
        let mut saved = locked(&self.saved);
        let (place, repeat) = {
            let state = locked(&self.state);
            (state.to_save(), state.repeat)
        };
        let db = self.library.db();
        if let Some((queue, place)) = place {
            if saved.queue != queue {
                db.set_preference(QUEUE, &queue)?;
                saved.queue = queue;
            }
            if saved.place != place {
                db.set_preference(PLACE, &place)?;
                saved.place = place;
            }
        }
        if saved.repeat != repeat {
            db.set_preference(REPEAT, repeat.name())?;
            saved.repeat = repeat;
        }
        Ok(())
    }

    /// Only the first call does it; others wait for that.
    fn restore_queue(&self) {
        self.restored.call_once(|| match self.find_saved() {
            Ok(Some(found)) => self.go_on(found),
            Ok(None) => {}
            Err(e) => (self.tell)(Notice::Trouble(e.to_string())),
        });
    }

    fn find_saved(&self) -> Result<Option<Found>> {
        let db = self.library.db();
        let Some(text) = db.preference(QUEUE)? else { return Ok(None) };
        let queue: Queue = match serde_json::from_str(&text) {
            Ok(queue) => queue,
            Err(e) => {
                log::warn!("the last queue can't be read: {e}");
                return Ok(None);
            }
        };
        let place = db.preference(PLACE)?.and_then(|p| Place::parse(&p)).unwrap_or_default();
        let tracks = db.tracks_by_id(&queue.tracks)?;
        Ok(Some(Found { queue, place, tracks }))
    }

    fn go_on(&self, found: Found) {
        let Found { queue, place, tracks } = found;
        let shuffle = queue.shuffle;
        {
            let mut state = locked(&self.state);
            if state.chosen || state.snapshot.is_some() {
                // The user was faster.
                return;
            }
            state.found = tracks.iter().any(Option::is_some);
            self.player.restore(queue.snapshot(place), tracks, place.ms);
            state.autoplay.restore(queue.autoplay);
        }
        (self.tell)(Notice::Shuffled(shuffle));
    }
}

impl State {
    /// The queue and the place in it, if they are known.
    fn to_save(&self) -> Option<(String, String)> {
        let snapshot = self.snapshot.as_ref()?;
        // It is just being restored.
        if self.listening.track().is_none() && !snapshot.tracks.is_empty() {
            return None;
        }
        let place = Place { position: snapshot.position, ms: self.listening.resume_ms() }.text();
        let queue = Queue::new(snapshot, self.autoplay.save());
        Some((serde_json::to_string(&queue).unwrap_or_default(), place))
    }
}
