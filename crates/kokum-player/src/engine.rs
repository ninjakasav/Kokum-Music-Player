//! The thread that owns mpv: it keeps mpv's short playlist in step with the queue, and reports what happens.

mod commands;
mod loading;
mod surround;

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use kokum_core::{LibraryTrack, StreamSource};
use libmpv2::{Format, Mpv};

use self::loading::{Loading, Way};
use crate::command::Command;
use crate::device::{self, Output};
use crate::events::{self, MpvEvent};
use crate::queue::Queue;
use crate::sound::SoundChain;
use crate::speakers::{Follower, Speakers};
use crate::{CLIENT_NAME, Event, Fill, Options, ReplayGain, Resolver};

/// How often the position is reported while playing.
const TICK: Duration = Duration::from_millis(250);
/// How often the levels are.
const LEVELS_TICK: Duration = Duration::from_millis(33);
/// Tracks reported as upcoming.
const UPCOMING: usize = 1000;
/// Radio stations announce their songs in this property.
const STREAM_TITLE: &str = "metadata/by-key/icy-title";
/// Keeps a live stream going through short network failures. `%n%` quotes the next n bytes.
const LIVE_OPTIONS: &str = "stream-lavf-o=%54%reconnect=1,reconnect_streamed=1,reconnect_delay_max=5";

struct Preloaded {
    /// Its id in mpv's playlist.
    entry: i64,
    /// Its place in the queue.
    position: usize,
    gain: Option<f32>,
}

pub struct Engine {
    mpv: Mpv,
    queue: Queue,
    /// The current track's id in mpv's playlist.
    entry: Option<i64>,
    /// How much louder it should be, as far as the library knows.
    gain: Option<f32>,
    /// The track that waits in mpv's playlist.
    preloaded: Option<Preloaded>,
    /// mpv has begun with the current track.
    started: bool,
    /// The current track can be seeked; mpv drops seeks that come earlier.
    loaded: bool,
    /// Where to go once it is.
    pending_seek: Option<u64>,
    /// The current track was restored, and goes on from here once it is played.
    resume: Option<u64>,
    paused: bool,
    /// The next track waits once this one has ended.
    stop_after: bool,
    /// From 0 to 1, as is what it is lowered by.
    volume: f32,
    fade: f32,
    /// The last one reported.
    stream_title: String,
    /// After `mpv`, which must be gone before the pipe it writes to.
    sound: SoundChain,
    output: Output,
    /// Finds out where the music comes from.
    follower: Follower,
    #[cfg(target_os = "linux")]
    _watch: Option<crate::pulse::WatchGuard>,
    /// The last ones reported.
    speakers: Option<Speakers>,
    /// By the speakers' name.
    fills: HashMap<String, Fill>,
    /// Those of the current track, once it is open.
    channels: Option<i64>,
    replay_gain: ReplayGain,
    loading: Loading,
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

/// An mpv that only plays music, and only what Kokum tells it to.
fn open(options: &Options) -> Result<Mpv, libmpv2::Error> {
    Mpv::with_initializer(|init| {
        // The user's mpv.conf and scripts are for the mpv player, not for Kokum.
        init.set_option("config", "no")?;
        // An mpv that was built without scripts doesn't know these.
        for option in ["load-scripts", "ytdl"] {
            let _ = init.set_option(option, "no");
        }
        // Some mpvs load through curl, which knows nothing of the options that Kokum has for ffmpeg.
        let _ = init.set_option("curl-enabled", "no");
        init.set_option("terminal", "no")?;
        init.set_option("idle", "yes")?;
        init.set_option("vid", "no")?;
        init.set_option("audio-display", "no")?;
        init.set_option("audio-client-name", CLIENT_NAME)?;
        init.set_option("gapless-audio", "weak")?;
        init.set_option("prefetch-playlist", "yes")?;
        init.set_option("replaygain", ReplayGain::default().name())?;
        // Within what is loaded, even if the server can't start in the middle.
        init.set_option("force-seekable", "yes")?;
        // By default up to 200 MB of a stream stay in memory. This holds minutes of lossless music;
        // seeking further asks the server again.
        init.set_option("demuxer-max-bytes", "24MiB")?;
        init.set_option("demuxer-max-back-bytes", "8MiB")?;
        if options.silent {
            init.set_option("ao", "null")?;
        }
        if let Some(file) = options.certificates.as_ref().and_then(|f| f.to_str()) {
            init.set_option("tls-ca-file", file)?;
        }
        Ok(())
    })
}

impl Engine {
    pub fn new(
        options: &Options,
        wake: Sender<Command>,
        resolve: Box<Resolver>,
        on_event: Box<dyn FnMut(Event) + Send>,
    ) -> Result<Self, libmpv2::Error> {
        let mut mpv = open(options)?;
        mpv.observe_property("idle-active", Format::Flag, 0)?;
        mpv.observe_property(STREAM_TITLE, Format::String, 0)?;
        if !options.silent {
            mpv.observe_property(device::LIST, Format::String, events::DEVICES)?;
        }
        events::stop_when_opened(&mpv);
        #[cfg(target_os = "linux")]
        let watch = if options.silent { None } else { surround::watch(wake.clone()) };
        mpv.set_wakeup_callback(move || {
            let _ = wake.send(Command::Wake);
        });
        Ok(Self {
            mpv,
            queue: Queue::default(),
            entry: None,
            gain: None,
            preloaded: None,
            started: false,
            loaded: false,
            pending_seek: None,
            resume: None,
            paused: false,
            stop_after: false,
            volume: 1.0,
            fade: 1.0,
            stream_title: String::new(),
            sound: SoundChain::default(),
            output: Output::new(options.silent),
            follower: Follower::default(),
            #[cfg(target_os = "linux")]
            _watch: watch,
            speakers: None,
            fills: HashMap::new(),
            channels: None,
            replay_gain: ReplayGain::default(),
            loading: Loading::default(),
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
            let waits = self.loading.target().is_some();
            let command = if self.started && (!self.paused || waits) {
                let tick = if self.sound.is_measuring() { LEVELS_TICK } else { TICK };
                match commands.recv_timeout(tick.saturating_sub(ticked.elapsed())) {
                    Err(RecvTimeoutError::Timeout) => {
                        ticked = Instant::now();
                        self.report_levels();
                        if reported.elapsed() + LEVELS_TICK / 2 >= TICK {
                            reported = ticked;
                            self.catch_up();
                            self.go_to_target();
                            self.loading.listening(&self.mpv);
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
        self.loading.closed();
        while let Some(track) = self.queue.current().cloned() {
            let result = (self.resolve)(&track).and_then(|source| {
                let entry = self.load(&source, "replace", track.is_radio()).map_err(|e| e.to_string())?;
                Ok((entry, source.gain))
            });
            match result {
                Ok((entry, gain)) => {
                    self.entry = Some(entry);
                    self.gain = gain;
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
        // Always given, so that what is set while a file plays ends with it.
        let mut options = format!("replaygain-fallback={:.2}", self.replay_gain.fallback(source.gain));
        if live {
            options = format!("{options},{LIVE_OPTIONS}");
        } else {
            options += &self.loading.options();
        }
        if !source.headers.is_empty() {
            let headers: Vec<_> = source.headers.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let headers = headers.join(",");
            // %n% quotes the next n bytes.
            options = format!("{options},http-header-fields=%{}%{headers}", headers.len());
        }
        self.mpv.command("loadfile", &[&source.location, mode, "-1", &options])?;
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
        // A station that breaks off must not turn into the next one.
        if self.live() || self.stop_after {
            return;
        }
        let mut next = self.queue.after_end();
        // Look past tracks that can't be resolved, at most once around.
        for _ in 0..self.queue.len() {
            let Some(position) = next else { return };
            let Some(track) = self.queue.at(position).cloned() else { return };
            let result = (self.resolve)(&track).and_then(|source| {
                let entry = self.load(&source, "append", false).map_err(|e| e.to_string())?;
                Ok(Preloaded { entry, position, gain: source.gain })
            });
            match result {
                Ok(preloaded) => {
                    self.preloaded = Some(preloaded);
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
        self.loading.closed();
        try_mpv("stop", self.mpv.command("stop", &[]));
        (self.on_event)(Event::Stopped);
    }

    fn pause(&mut self, paused: bool) {
        self.paused = paused;
        self.hold();
        (self.on_event)(Event::Paused(paused));
    }

    /// Silent as well while it can't go on where the user wants.
    fn hold(&self) {
        let paused = self.paused || self.loading.target().is_some();
        try_mpv("pause", self.mpv.set_property("pause", paused));
    }

    fn go_to_target(&mut self) {
        if let Some(ms) = self.loading.next_step(&self.mpv) {
            self.go_to(ms);
            self.hold();
        }
    }

    fn go_to(&mut self, ms: u64) {
        let seconds = format!("{:.3}", ms as f64 / 1000.0);
        self.sound.settle(&self.mpv);
        try_mpv("seek", self.mpv.command("seek", &[&seconds, "absolute"]));
        self.sound.forget_levels();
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
            match self.loading.way(&self.mpv, ms) {
                Way::Now => self.go_to(ms),
                Way::Wait => {}
                Way::OpenAgain => {
                    self.start(self.queue.position());
                    self.pending_seek = Some(ms);
                    return;
                }
            }
            self.hold();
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
                MpvEvent::Opened { hook } => {
                    self.file_opened();
                    events::go_on(&self.mpv, hook);
                }
                MpvEvent::Devices => {
                    let before = self.output.used().map(|(name, _)| name.to_owned());
                    if self.output.refresh(&self.mpv) {
                        self.report_devices();
                    }
                    if self.output.used().map(|(name, _)| name) != before.as_deref() {
                        self.sound.settle(&self.mpv);
                        self.follower.moved();
                    }
                    self.fill_speakers();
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
        if let Some(next) = self.preloaded.take_if(|next| next.entry == entry) {
            // mpv went on to the preloaded track by itself.
            self.queue.move_to(next.position);
            self.gain = next.gain;
            self.entry = Some(entry);
            self.pending_seek = None;
        } else if self.entry != Some(entry) {
            return;
        }
        self.started = true;
        self.loaded = false;
        self.loading.opened();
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
            Some(Preloaded { position, .. }) => self.start(position),
            None => {
                self.started = false;
                self.entry = None;
                self.loading.closed();
                (self.on_event)(Event::Stopped);
                if std::mem::take(&mut self.stop_after) {
                    self.wait_with_next();
                }
            }
        }
    }

    /// The track that would have followed waits at its beginning.
    fn wait_with_next(&mut self) {
        let Some(position) = self.queue.after_end() else { return };
        self.queue.move_to(position);
        let Some(track) = self.queue.current().cloned() else { return };
        self.resume = Some(0);
        self.report_queue();
        (self.on_event)(Event::Restored { track, ms: 0 });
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

    fn report_devices(&mut self) {
        (self.on_event)(Event::Devices(self.output.devices().to_vec()));
    }

    fn report_position(&mut self) {
        if self.mpv.get_property::<f64>("time-pos").is_ok() {
            let (ms, duration_ms) = (self.position_ms(), self.duration_ms());
            (self.on_event)(Event::Position { ms, duration_ms });
        }
    }

    fn report_levels(&mut self) {
        if let Some(levels) = self.sound.levels(&self.mpv) {
            (self.on_event)(Event::Levels(levels));
        }
    }

    fn position_ms(&self) -> u64 {
        if let Some(ms) = self.resume.or(self.loading.target()) {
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
