use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use kokum_core::{LibraryTrack, StreamSource};
use libmpv2::{Format, Mpv};

use crate::events::{self, MpvEvent};
use crate::levels::Meter;
use crate::queue::Queue;
use crate::{Command, Event, Options, Resolver};

/// How often the position is reported while playing.
const TICK: Duration = Duration::from_millis(250);
/// How often the levels are.
const LEVELS_TICK: Duration = Duration::from_millis(33);
/// "Previous" restarts the track after this long.
const RESTART_MS: u64 = 3000;
/// Tracks reported as upcoming.
const UPCOMING: usize = 1000;
/// Radio stations announce their songs in this property.
const STREAM_TITLE: &str = "metadata/by-key/icy-title";
/// Keeps a live stream going through short network failures. `%n%` quotes the next n bytes.
const LIVE_OPTIONS: &str = "stream-lavf-o=%54%reconnect=1,reconnect_streamed=1,reconnect_delay_max=5";

pub struct Engine {
    mpv: Mpv,
    queue: Queue,
    /// The current track's id in mpv's playlist.
    entry: Option<i64>,
    /// The track that waits in mpv's playlist: its id there and its queue position.
    preloaded: Option<(i64, usize)>,
    /// mpv has begun with the current track.
    started: bool,
    /// The current track can be seeked; mpv drops seeks that come earlier.
    loaded: bool,
    /// Where to go once it is.
    pending_seek: Option<u64>,
    /// The current track was restored, and goes on from here once it is played.
    resume: Option<u64>,
    paused: bool,
    /// The last one reported.
    stream_title: String,
    /// Set while levels are wanted.
    meter: Option<Meter>,
    /// Tracks that failed in a row.
    failures: usize,
    resolve: Box<Resolver>,
    on_event: Box<dyn FnMut(Event) + Send>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        // libmpv2 frees the callback before it closes mpv, which may still call it until then.
        // SAFETY: the handle is valid for as long as `mpv`. mpv never calls the old callback once this
        // has returned.
        unsafe {
            libmpv2_sys::mpv_set_wakeup_callback(self.mpv.ctx.as_ptr(), None, std::ptr::null_mut());
        }
    }
}

/// For what may fail without harm.
fn try_mpv<T>(what: &str, result: Result<T, libmpv2::Error>) {
    if let Err(e) = result {
        log::warn!("mpv {what}: {e}");
    }
}

impl Engine {
    pub fn new(
        options: &Options,
        wake: Sender<Command>,
        resolve: Box<Resolver>,
        on_event: Box<dyn FnMut(Event) + Send>,
    ) -> Result<Self, libmpv2::Error> {
        let mut mpv = Mpv::with_initializer(|init| {
            // The user's mpv.conf and scripts are for the mpv player, not for Kokum.
            init.set_option("config", "no")?;
            // An mpv that was built without scripts doesn't know these.
            for option in ["load-scripts", "ytdl"] {
                let _ = init.set_option(option, "no");
            }
            init.set_option("terminal", "no")?;
            init.set_option("idle", "yes")?;
            init.set_option("vid", "no")?;
            init.set_option("audio-display", "no")?;
            init.set_option("audio-client-name", "Kokum")?;
            init.set_option("gapless-audio", "weak")?;
            init.set_option("prefetch-playlist", "yes")?;
            init.set_option("replaygain", "track")?;
            // By default up to 200 MB of a stream stay in memory. This holds minutes of lossless music;
            // seeking further asks the server again.
            init.set_option("demuxer-max-bytes", "24MiB")?;
            init.set_option("demuxer-max-back-bytes", "8MiB")?;
            if options.silent {
                init.set_option("ao", "null")?;
            }
            Ok(())
        })?;
        mpv.observe_property("idle-active", Format::Flag, 0)?;
        mpv.observe_property(STREAM_TITLE, Format::String, 0)?;
        mpv.set_wakeup_callback(move || {
            let _ = wake.send(Command::Wake);
        });
        Ok(Self {
            mpv,
            queue: Queue::default(),
            entry: None,
            preloaded: None,
            started: false,
            loaded: false,
            pending_seek: None,
            resume: None,
            paused: false,
            stream_title: String::new(),
            meter: None,
            failures: 0,
            resolve,
            on_event,
        })
    }

    pub fn run(mut self, commands: &Receiver<Command>) {
        let mut ticked = Instant::now();
        let mut reported = ticked;
        loop {
            // Nothing wakes this thread while playback is stopped or paused.
            let command = if self.started && !self.paused {
                let tick = if self.meter.is_some() { LEVELS_TICK } else { TICK };
                match commands.recv_timeout(tick.saturating_sub(ticked.elapsed())) {
                    Err(RecvTimeoutError::Timeout) => {
                        ticked = Instant::now();
                        self.report_levels();
                        if reported.elapsed() + LEVELS_TICK / 2 >= TICK {
                            reported = ticked;
                            self.catch_up();
                            self.report_position();
                        }
                        continue;
                    }
                    other => other.ok(),
                }
            } else {
                commands.recv().ok()
            };
            // The queue must match what mpv is doing before a command changes it.
            self.drain_events();
            match command {
                None | Some(Command::Quit) => return,
                Some(command) => self.handle(command),
            }
        }
    }

    #[expect(clippy::too_many_lines, reason = "a list of commands")]
    fn handle(&mut self, command: Command) {
        match command {
            Command::Play { tracks, index } => {
                self.queue.set(tracks, index);
                self.failures = 0;
                if self.queue.len() == 0 { self.stop() } else { self.start(self.queue.position()) }
            }
            Command::Restore { snapshot, tracks, ms } => {
                let same = self.queue.restore(snapshot, tracks);
                let Some(track) = self.queue.current().cloned() else { return };
                let ms = if same && !track.is_radio() { ms } else { 0 };
                self.resume = Some(ms);
                self.report_queue();
                (self.on_event)(Event::Restored { track, ms });
            }
            Command::Add { tracks, next } => {
                self.queue.add(tracks, next);
                // First, because opening the next track can take a moment.
                self.report_queue();
                self.preload();
            }
            Command::Extend { tracks, after } => {
                // Otherwise the queue has changed, and these don't go with it.
                if self.queue.last().is_some_and(|t| t.id == after) {
                    self.handle(Command::Add { tracks, next: false });
                }
            }
            Command::RemoveUpcoming(ids) => {
                self.queue.remove_upcoming(&ids);
                self.report_queue();
                self.preload();
            }
            Command::Move(moves) => {
                // Each counts on those before it.
                let moved = moves.into_iter().take_while(|m| self.queue.move_upcoming(m.track, m.from, m.to));
                if moved.count() > 0 {
                    self.report_queue();
                    self.preload();
                }
            }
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
            // mpv's scale is already perceptual.
            Command::Volume(volume) => {
                try_mpv("volume", self.mpv.set_property("volume", f64::from(volume.clamp(0.0, 1.0)) * 100.0));
            }
            Command::Shuffle(on) => {
                self.queue.set_shuffle(on);
                self.preload();
                self.report_queue();
            }
            Command::Repeat(repeat) => {
                self.queue.repeat = repeat;
                self.preload();
            }
            Command::RemoveSource(source_id) => {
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
            Command::MeasureLevels(on) => self.measure_levels(on),
            Command::Wake | Command::Quit => {}
        }
    }

    /// Plays again after the queue ended.
    fn restart(&mut self) {
        if self.queue.len() > 0 {
            self.failures = 0;
            let position = self.queue.position();
            // Perhaps asked for twice, before it has begun.
            let resume = self.resume.or(self.pending_seek);
            self.start(position);
            if self.entry.is_some() && self.queue.position() == position {
                self.pending_seek = resume;
            }
        }
    }

    /// Replaces whatever is playing. Tracks that can't be resolved are skipped.
    fn start(&mut self, position: usize) {
        self.queue.move_to(position);
        self.started = false;
        self.loaded = false;
        self.entry = None;
        self.preloaded = None;
        self.pending_seek = None;
        self.resume = None;
        while let Some(track) = self.queue.current().cloned() {
            let result = (self.resolve)(&track).and_then(|source| {
                self.load(&source, "replace", track.is_radio()).map_err(|e| e.to_string())
            });
            match result {
                Ok(entry) => {
                    self.entry = Some(entry);
                    self.pause(false);
                    return;
                }
                Err(reason) => {
                    self.failures += 1;
                    let live = track.is_radio();
                    (self.on_event)(Event::Failed { track, reason });
                    if live {
                        // Another station is no replacement.
                        break;
                    }
                    match self.queue.following() {
                        Some(next) if self.failures < self.queue.len() => self.queue.move_to(next),
                        _ => break,
                    }
                }
            }
        }
        self.stop();
    }

    /// Returns the id mpv gave the file in its playlist.
    fn load(&self, source: &StreamSource, mode: &str, live: bool) -> Result<i64, libmpv2::Error> {
        if live {
            self.mpv.command("loadfile", &[&source.location, mode, "-1", LIVE_OPTIONS])?;
        } else if source.headers.is_empty() {
            self.mpv.command("loadfile", &[&source.location, mode])?;
        } else {
            let headers: Vec<_> = source.headers.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let headers = headers.join(",");
            // %n% quotes the next n bytes.
            let options = format!("http-header-fields=%{}%{headers}", headers.len());
            self.mpv.command("loadfile", &[&source.location, mode, "-1", &options])?;
        }
        let count: i64 = self.mpv.get_property("playlist-count")?;
        self.mpv.get_property(&format!("playlist/{}/id", count - 1))
    }

    /// Puts the track that comes next into mpv's playlist, replacing an earlier choice.
    fn preload(&mut self) {
        if !self.started {
            return;
        }
        self.preloaded = None;
        try_mpv("playlist-clear", self.mpv.command("playlist-clear", &[]));
        if self.live() {
            // A station that breaks off must not turn into the next one.
            return;
        }
        let mut next = self.queue.after_end();
        // Look past tracks that can't be resolved, at most once around.
        for _ in 0..self.queue.len() {
            let Some(position) = next else { return };
            let Some(track) = self.queue.at(position).cloned() else { return };
            let result = (self.resolve)(&track)
                .and_then(|source| self.load(&source, "append", false).map_err(|e| e.to_string()));
            match result {
                Ok(entry) => {
                    self.preloaded = Some((entry, position));
                    return;
                }
                Err(reason) => (self.on_event)(Event::Failed { track, reason }),
            }
            next = Some(position + 1).filter(|&p| p < self.queue.len());
        }
    }

    fn stop(&mut self) {
        self.started = false;
        self.entry = None;
        self.preloaded = None;
        self.resume = None;
        try_mpv("stop", self.mpv.command("stop", &[]));
        (self.on_event)(Event::Stopped);
    }

    fn pause(&mut self, paused: bool) {
        self.paused = paused;
        try_mpv("pause", self.mpv.set_property("pause", paused));
        (self.on_event)(Event::Paused(paused));
    }

    fn seek(&mut self, ms: u64) {
        if self.resume.is_some() && !self.live() {
            let duration_ms = self.duration_ms();
            self.resume = Some(ms.min(duration_ms));
            (self.on_event)(Event::Position { ms: ms.min(duration_ms), duration_ms });
            return;
        }
        if self.entry.is_some() && !self.live() {
            if !self.loaded {
                self.pending_seek = Some(ms);
                return;
            }
            let seconds = format!("{:.3}", ms as f64 / 1000.0);
            try_mpv("seek", self.mpv.command("seek", &[&seconds, "absolute"]));
            if let Some(meter) = &mut self.meter {
                meter.clear();
            }
            let duration_ms = self.duration_ms();
            (self.on_event)(Event::Position { ms: ms.min(duration_ms), duration_ms });
        }
    }

    fn drain_events(&mut self) {
        while let Some(event) = events::poll(&self.mpv) {
            match event {
                MpvEvent::Started { entry } => self.entry_started(entry),
                MpvEvent::Loaded if self.started => {
                    self.failures = 0;
                    self.loaded = true;
                    if let Some(ms) = self.pending_seek.take() {
                        self.seek(ms);
                    }
                }
                MpvEvent::Failed { entry, reason } if self.entry == Some(entry) => {
                    self.failures += 1;
                    if let Some(track) = self.queue.current().cloned() {
                        (self.on_event)(Event::Failed { track, reason });
                    }
                    if self.failures >= self.queue.len() {
                        self.stop();
                    }
                }
                MpvEvent::Property => {
                    self.report_stream_title();
                    self.idle_changed();
                }
                // From a file that has been replaced since.
                MpvEvent::Loaded | MpvEvent::Failed { .. } => {}
            }
        }
    }

    /// mpv leaves out a change that is undone before it looks: when a file fails at once, it was never
    /// busy. Without another look, that track would seem to play forever.
    fn catch_up(&mut self) {
        // What happened before comes first, such as the reason for a failure.
        self.drain_events();
        self.report_stream_title();
        self.idle_changed();
    }

    fn entry_started(&mut self, entry: i64) {
        if let Some((_, position)) = self.preloaded.take_if(|(id, _)| *id == entry) {
            // mpv went on to the preloaded track by itself.
            self.queue.move_to(position);
            self.entry = Some(entry);
            self.pending_seek = None;
        } else if self.entry != Some(entry) {
            return;
        }
        self.started = true;
        self.loaded = false;
        self.stream_title.clear();
        if let Some(track) = self.queue.current().cloned() {
            let duration_ms = track.duration_ms;
            (self.on_event)(Event::Started(track));
            (self.on_event)(Event::Position { ms: self.pending_seek.unwrap_or(0), duration_ms });
        }
        self.report_queue();
        self.preload();
    }

    fn idle_changed(&mut self) {
        // Read the property again: the event may be from before the last command.
        if !self.started || !self.mpv.get_property("idle-active").unwrap_or(false) {
            return;
        }
        match self.preloaded {
            // The track ended before the next one was in mpv's playlist.
            Some((_, position)) => self.start(position),
            None => {
                self.started = false;
                self.entry = None;
                (self.on_event)(Event::Stopped);
            }
        }
    }

    fn report_stream_title(&mut self) {
        if !self.started || !self.live() {
            return;
        }
        if let Ok(title) = self.mpv.get_property::<String>(STREAM_TITLE)
            && title != self.stream_title
        {
            self.stream_title.clone_from(&title);
            (self.on_event)(Event::StreamTitle(title));
        }
    }

    /// The current track is a radio station.
    fn live(&self) -> bool {
        self.queue.current().is_some_and(LibraryTrack::is_radio)
    }

    fn report_queue(&mut self) {
        let upcoming = self.queue.upcoming(UPCOMING);
        (self.on_event)(Event::Queue { upcoming });
        (self.on_event)(Event::Changed(self.queue.snapshot()));
    }

    fn report_position(&mut self) {
        if self.mpv.get_property::<f64>("time-pos").is_ok() {
            let (ms, duration_ms) = (self.position_ms(), self.duration_ms());
            (self.on_event)(Event::Position { ms, duration_ms });
        }
    }

    fn measure_levels(&mut self, on: bool) {
        if on == self.meter.is_some() {
            return;
        }
        let meter = if on { Meter::new() } else { None };
        let filter = meter.as_ref().map(Meter::filter).unwrap_or_default();
        match self.mpv.set_property("af", filter.as_str()) {
            Ok(()) => self.meter = meter,
            Err(e) => log::warn!("mpv can't measure levels: {e}"),
        }
    }

    fn report_levels(&mut self) {
        let Some(meter) = &mut self.meter else { return };
        if let Some(levels) = self.mpv.get_property("time-pos").ok().and_then(|p| meter.at(p)) {
            (self.on_event)(Event::Levels(levels));
        }
    }

    fn position_ms(&self) -> u64 {
        if let Some(ms) = self.resume {
            return ms;
        }
        (self.mpv.get_property::<f64>("time-pos").unwrap_or(0.0).max(0.0) * 1000.0) as u64
    }

    /// The index's value when it has one: for transcoded streams mpv can only guess.
    fn duration_ms(&self) -> u64 {
        match self.queue.current() {
            Some(track) if track.duration_ms > 0 || track.is_radio() => track.duration_ms,
            _ => (self.mpv.get_property::<f64>("duration").unwrap_or(0.0).max(0.0) * 1000.0) as u64,
        }
    }
}
