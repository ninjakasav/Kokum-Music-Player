//! Asks the sound server of Linux about its outputs, through PulseAudio's interface. PipeWire offers it,
//! too.

use std::ffi::{CStr, CString};
use std::io::BufReader;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kokum_core::locked;
use pulseaudio::protocol::{self as pa, ChannelPosition, Command, CommandReply, ProtocolError};

use crate::CLIENT_NAME;
use crate::speakers::{Detected, Pairs, Speakers};

/// From 21 on, outputs list the formats that they pass through. The crate doesn't know them all, such as
/// the TrueHD of an AV receiver, and then can't read any output.
const VERSION: u16 = 20;
/// Of the key that programs show the server. Any other length is refused, but not a wrong key: the server
/// sees that the same user is asking.
const COOKIE_LENGTH: usize = 256;
/// For an answer.
const PATIENCE: Duration = Duration::from_secs(3);
/// After the server went away: it may be restarting.
const RETRIES: usize = 15;
const RETRY: Duration = Duration::from_secs(2);

/// Stops watching when it is dropped.
#[derive(Default)]
pub struct Watch {
    stopped: AtomicBool,
    /// The one that waits for news.
    socket: Mutex<Option<UnixStream>>,
}

pub struct WatchGuard(Arc<Watch>);

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.0.stopped.store(true, Relaxed);
        if let Some(socket) = &*locked(&self.0.socket) {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

/// Reports what is there now, and again whenever it changes; `None` once nobody tells any more.
pub fn watch(report: impl Fn(Option<Detected>) + Send + 'static) -> Option<WatchGuard> {
    let watch = Arc::new(Watch::default());
    let guard = WatchGuard(watch.clone());
    let run = move || {
        let mut failures = 0;
        while !watch.stopped.load(Relaxed) && failures <= RETRIES {
            let mut answered = false;
            let result = follow(&watch, &mut |detected| {
                answered = true;
                report(Some(detected));
            });
            if let Err(e) = result
                && !watch.stopped.load(Relaxed)
            {
                log::info!("the sound server doesn't tell about its outputs: {e}");
            }
            if answered {
                failures = 0;
                report(None);
            } else if failures == 0 {
                // It was never there, or is something else.
                return;
            }
            failures += 1;
            std::thread::sleep(RETRY);
        }
    };
    std::thread::Builder::new().name("outputs".into()).spawn(run).ok()?;
    Some(guard)
}

/// Returns only when something goes wrong.
fn follow(watch: &Watch, report: &mut dyn FnMut(Detected)) -> Result<(), ProtocolError> {
    // News can come at any time, also between a question and its answer. So each has its own connection.
    let mut news = Connection::open()?;
    let mut questions = Connection::open()?;
    *locked(&watch.socket) = Some(news.stream.get_ref().try_clone()?);
    if watch.stopped.load(Relaxed) {
        return Ok(());
    }
    let mask = pa::SubscriptionMask::SINK | pa::SubscriptionMask::SINK_INPUT | pa::SubscriptionMask::SERVER;
    news.send(&Command::Subscribe(mask))?;
    pa::read_ack_message(&mut news.stream)?;
    // From now on, it may be quiet for days.
    news.stream.get_ref().set_read_timeout(None)?;
    let mut last = None;
    loop {
        let now = questions.detect()?;
        if last.as_ref() != Some(&now) {
            report(now.clone());
            last = Some(now);
        }
        // They come in bursts.
        loop {
            pa::read_command_message(&mut news.stream, news.version)?;
            if news.stream.buffer().is_empty() {
                break;
            }
        }
    }
}

struct Connection {
    stream: BufReader<UnixStream>,
    version: u16,
}

impl Connection {
    fn open() -> Result<Self, ProtocolError> {
        let path = pulseaudio::socket_path_from_env().ok_or(std::io::Error::other("no sound server"))?;
        let stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        let mut connection = Self { stream: BufReader::new(stream), version: VERSION };
        // Not every system has one, and a sandbox can't see it.
        let cookie = pulseaudio::cookie_path_from_env().and_then(|path| std::fs::read(path).ok());
        let mut cookie = cookie.unwrap_or_default();
        cookie.resize(COOKIE_LENGTH, 0);
        let auth: pa::AuthReply = connection.ask(&Command::Auth(pa::AuthParams {
            version: VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        }))?;
        connection.version = auth.version.min(VERSION);
        let mut about = pa::Props::new();
        about.set(pa::Prop::ApplicationName, CString::new(CLIENT_NAME).unwrap_or_default());
        let _: pa::SetClientNameReply = connection.ask(&Command::SetClientName(about))?;
        Ok(connection)
    }

    fn send(&mut self, command: &Command) -> Result<(), ProtocolError> {
        pa::write_command_message(self.stream.get_mut(), 0, command, self.version)
    }

    fn ask<T: CommandReply>(&mut self, command: &Command) -> Result<T, ProtocolError> {
        self.send(command)?;
        Ok(pa::read_reply_message(&mut self.stream, self.version)?.1)
    }

    fn detect(&mut self) -> Result<Detected, ProtocolError> {
        let server: pa::ServerInfo = self.ask(&Command::GetServerInfo)?;
        let sinks: pa::SinkInfoList = self.ask(&Command::GetSinkInfoList)?;
        let streams: pa::SinkInputInfoList = self.ask(&Command::GetSinkInputInfoList)?;
        let playing = own(&streams).and_then(|stream| sinks.iter().find(|s| s.index == stream.sink_index));
        Ok(Detected {
            outputs: sinks.iter().map(speakers).collect(),
            default: server.default_sink_name.as_deref().map(text),
            playing: playing.map(|sink| text(&sink.name)),
        })
    }
}

fn property(of: &pa::Props, name: &CStr) -> Option<String> {
    CStr::from_bytes_until_nul(of.get_bytes(name)?).ok().map(text)
}

/// Kokum's own stream. In a sandbox, the process has another number outside.
fn own(streams: &[pa::SinkInputInfo]) -> Option<&pa::SinkInputInfo> {
    let id = std::process::id().to_string();
    let ours =
        |s: &&pa::SinkInputInfo| property(&s.props, c"application.name").as_deref() == Some(CLIENT_NAME);
    let same = |s: &&pa::SinkInputInfo| property(&s.props, c"application.process.id").as_ref() == Some(&id);
    streams.iter().filter(ours).find(same).or_else(|| streams.iter().find(ours))
}

fn speakers(sink: &pa::SinkInfo) -> Speakers {
    use ChannelPosition as P;
    let has = |position| sink.channel_map.into_iter().any(|p| p == position);
    let pairs = Pairs {
        front: has(P::FrontLeft) && has(P::FrontRight),
        center: has(P::FrontCenter),
        rear: has(P::RearLeft) && has(P::RearRight),
        side: has(P::SideLeft) && has(P::SideRight),
    };
    let name = text(&sink.name);
    Speakers {
        label: sink.description.as_deref().map_or_else(|| name.clone(), text),
        name,
        channels: Some(sink.channel_map.into_iter().count()),
        subwoofer: has(P::Lfe),
        layout: pairs.layout(),
        is_virtual: !sink.flags.contains(pa::SinkFlags::HARDWARE)
            || property(&sink.props, c"node.virtual").as_deref() == Some("true"),
    }
}

fn text(name: &CStr) -> String {
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sink_becomes_an_output() {
        use ChannelPosition as P;
        let mut sink = pa::SinkInfo::new_dummy(1);
        sink.name = c"hdmi".into();
        sink.channel_map = pa::ChannelMap::new([
            P::FrontLeft,
            P::FrontRight,
            P::RearLeft,
            P::RearRight,
            P::FrontCenter,
            P::Lfe,
        ]);
        let found = speakers(&sink);
        assert_eq!((found.name.as_str(), found.channels, found.subwoofer), ("hdmi", Some(6), true));
        assert_eq!(found.layout, Some(crate::Layout::Surround51));
        assert!(found.is_virtual);
        sink.flags = pa::SinkFlags::HARDWARE;
        assert!(!speakers(&sink).is_virtual);
        sink.props.set_bytes(c"node.virtual", c"true".to_bytes_with_nul());
        assert!(speakers(&sink).is_virtual);
    }

    #[test]
    fn the_own_stream_is_found() {
        let stream = |index, name: &str, id: u32| {
            let mut stream = pa::SinkInputInfo { index, ..Default::default() };
            stream.props.set_bytes(c"application.name", CString::new(name).unwrap().as_bytes_with_nul());
            let id = CString::new(id.to_string()).unwrap();
            stream.props.set_bytes(c"application.process.id", id.as_bytes_with_nul());
            stream
        };
        let me = std::process::id();
        let found = |streams: &[pa::SinkInputInfo]| own(streams).map(|s| s.index);
        assert_eq!(found(&[stream(1, "Firefox", me)]), None);
        assert_eq!(found(&[stream(1, CLIENT_NAME, me + 1), stream(2, CLIENT_NAME, me)]), Some(2));
        assert_eq!(found(&[stream(1, "Firefox", 1), stream(3, CLIENT_NAME, me + 1)]), Some(3));
    }
}
