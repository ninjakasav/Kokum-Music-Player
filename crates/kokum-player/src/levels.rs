//! How loud each frequency band is at the moment that is being heard.
//!
//! A filter in mpv measures a copy of the sound and writes the result to a pipe, with timestamps:
//! mpv filters a few tenths of a second ahead of what is heard. The sound itself passes unchanged.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, PipeReader};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kokum_core::locked;

pub const BANDS: usize = 16;
/// In dB, from the lowest band to the highest.
pub type Levels = [f32; BANDS];

const SILENCE: f32 = -120.0;
/// Between the bands, in Hz.
const SPLITS: &str = "60 86 123 176 251 359 514 735 1051 1503 2150 3075 4399 6291 9000";
/// Rows kept at most, about six seconds.
const KEPT: usize = 256;

type Rows = Arc<Mutex<VecDeque<(f64, Levels)>>>;

pub struct Meter {
    rows: Rows,
    /// Open for as long as the filter may write.
    pipe: FilterEnd,
    clock: Clock,
}

impl Meter {
    pub fn new() -> Option<Self> {
        let open = || std::io::pipe().and_then(|(reader, pipe)| Ok((reader, FilterEnd::new(pipe)?)));
        let (reader, pipe) = open().inspect_err(|e| log::warn!("no levels: {e}")).ok()?;
        quiet();
        let rows = Rows::default();
        let filled = rows.clone();
        // It must always read: a full pipe would stop the sound.
        std::thread::Builder::new().name("levels".into()).spawn(move || read(reader, &filled)).ok()?;
        Some(Self { rows, pipe, clock: Clock::default() })
    }

    /// The value for mpv's `af` option.
    pub fn filter(&self) -> String {
        let bands: String = (0..BANDS).map(|i| format!("[b{i}]")).collect();
        format!(
            "@levels:lavfi=[asplit=2[out0][copy];\
             [copy]aformat=sample_fmts=fltp:sample_rates=22050:channel_layouts=mono,\
             acrossover=split={SPLITS}:order=4th{bands};\
             {bands}amerge=inputs={BANDS},asetnsamples=512,\
             astats=metadata=1:reset=1:measure_perchannel=RMS_level:measure_overall=none,\
             ametadata=mode=print:direct=1:file='pipe\\:{}',anullsink]",
            self.pipe.number()
        )
    }

    /// Forgets what was measured, after a seek or for another track.
    pub fn clear(&mut self) {
        locked(&self.rows).clear();
        self.clock = Clock::default();
    }

    /// The levels at mpv's `time-pos`.
    pub fn at(&mut self, position: f64) -> Option<Levels> {
        let now = self.clock.at(position, Instant::now());
        take(&mut locked(&self.rows), now)
    }
}

/// The end of the pipe that the filter writes to. ffmpeg knows it by its number.
#[cfg(unix)]
struct FilterEnd(std::io::PipeWriter);

#[cfg(unix)]
impl FilterEnd {
    #[expect(clippy::unnecessary_wraps, reason = "it can fail on Windows")]
    fn new(pipe: std::io::PipeWriter) -> std::io::Result<Self> {
        Ok(Self(pipe))
    }

    fn number(&self) -> libc::c_int {
        std::os::fd::AsRawFd::as_raw_fd(&self.0)
    }
}

/// On Windows only the C library numbers its files. Kokum and ffmpeg must share it, so mpv has to be one
/// that was built for the UCRT.
#[cfg(windows)]
struct FilterEnd(libc::c_int);

#[cfg(windows)]
impl FilterEnd {
    fn new(pipe: std::io::PipeWriter) -> std::io::Result<Self> {
        use std::os::windows::io::{AsRawHandle, IntoRawHandle};
        // SAFETY: the handle is open.
        let number = unsafe { libc::open_osfhandle(pipe.as_raw_handle() as libc::intptr_t, libc::O_BINARY) };
        if number == -1 {
            return Err(std::io::Error::last_os_error());
        }
        // It is closed with its number from now on.
        let _ = pipe.into_raw_handle();
        Ok(Self(number))
    }

    fn number(&self) -> libc::c_int {
        self.0
    }
}

#[cfg(windows)]
impl Drop for FilterEnd {
    fn drop(&mut self) {
        // SAFETY: only this closes it, and once. The filter is gone by now.
        unsafe { libc::close(self.0) };
    }
}

/// Without a terminal, ffmpeg's filters print a summary to the standard error output whenever they
/// end. This leaves only its warnings and errors.
#[cfg(unix)]
fn quiet() {
    const AV_LOG_WARNING: libc::c_int = 24;
    // SAFETY: ffmpeg's function has this signature, and may be called at any time. It is looked up
    // because Kokum links to ffmpeg only through mpv.
    unsafe {
        let function = libc::dlsym(libc::RTLD_DEFAULT, c"av_log_set_level".as_ptr());
        if !function.is_null() {
            let set_level: extern "C" fn(libc::c_int) = std::mem::transmute(function);
            set_level(AV_LOG_WARNING);
        }
    }
}

/// On Windows, Kokum has no standard error output that anyone would see.
#[cfg(not(unix))]
fn quiet() {}

/// Removes everything up to `now`, and returns the last of it.
fn take(rows: &mut VecDeque<(f64, Levels)>, now: f64) -> Option<Levels> {
    let mut found = None;
    while let Some(&(time, levels)) = rows.front() {
        // Far ahead: left over from before a seek, or from the end of the last track.
        let stale = time > now + 2.0;
        if time > now && !stale {
            break;
        }
        rows.pop_front();
        if !stale && time > now - 0.3 {
            found = Some(levels);
        }
    }
    found
}

fn read(pipe: PipeReader, rows: &Rows) {
    let mut row = (0.0, [SILENCE; BANDS]);
    for line in BufReader::new(pipe).lines().map_while(Result::ok) {
        if let Some((_, time)) = line.split_once("pts_time:") {
            row = (time.trim().parse().unwrap_or(0.0), [SILENCE; BANDS]);
        } else if let Some((band, level)) = parse(&line) {
            row.1[band] = level;
            if band == BANDS - 1 {
                let mut rows = locked(rows);
                rows.push_back(row);
                if rows.len() > KEPT {
                    rows.pop_front();
                }
            }
        }
    }
}

/// `lavfi.astats.3.RMS_level=-21.5` is the third band's.
fn parse(line: &str) -> Option<(usize, f32)> {
    let (band, level) = line.strip_prefix("lavfi.astats.")?.split_once(".RMS_level=")?;
    let band = band.parse::<usize>().ok()?.checked_sub(1).filter(|b| *b < BANDS)?;
    // Silence is "-inf"; "nan" becomes silence too.
    Some((band, level.trim().parse::<f32>().ok()?.max(SILENCE)))
}

/// mpv's position advances in steps of up to a tenth of a second. This one runs evenly.
#[derive(Default)]
struct Clock(Option<(Instant, f64)>);

impl Clock {
    fn at(&mut self, position: f64, now: Instant) -> f64 {
        let time = match self.0 {
            Some((since, time)) => {
                let time = time + now.duration_since(since).as_secs_f64();
                match position - time {
                    // A step has just been made, so it is exact.
                    ahead if (0.0..0.3).contains(&ahead) => position,
                    // Waiting for the next step; the slight pull corrects a clock that is too fast.
                    behind if (-0.3..0.0).contains(&behind) => time + behind * 0.02,
                    _ => position,
                }
            }
            None => position,
        };
        self.0 = Some((now, time));
        time
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn lines_from_the_filter_are_read() {
        assert_eq!(parse("lavfi.astats.3.RMS_level=-21.500000"), Some((2, -21.5)));
        assert_eq!(parse("lavfi.astats.16.RMS_level=-inf"), Some((15, SILENCE)));
        assert_eq!(parse("lavfi.astats.17.RMS_level=-1"), None);
        assert_eq!(parse("lavfi.astats.0.RMS_level=-1"), None);
        assert_eq!(parse("something else"), None);
    }

    #[test]
    fn levels_wait_until_they_are_heard() {
        let row = |time: f64| (time, [time as f32; BANDS]);
        let mut rows: VecDeque<_> = [1.0, 1.1, 1.2, 1.3].map(row).into();
        assert_eq!(take(&mut rows, 0.9), None);
        assert_eq!(take(&mut rows, 1.15), Some([1.1; BANDS]));
        assert_eq!(take(&mut rows, 1.16), None);
        assert_eq!(rows.len(), 2);
        // The end of the last track, before the start of this one.
        let mut rows: VecDeque<_> = [200.0, 200.1, 0.0, 0.1].map(row).into();
        assert_eq!(take(&mut rows, 0.05), Some([0.0; BANDS]));
    }

    #[test]
    fn the_clock_runs_evenly_between_steps() {
        let start = Instant::now();
        let mut clock = Clock::default();
        let mut last = clock.at(5.0, start);
        for tick in 1..60 {
            let elapsed = f64::from(tick) * 0.033;
            let steps = 5.0 + (elapsed / 0.1).floor() * 0.1;
            let time = clock.at(steps, start + Duration::from_secs_f64(elapsed));
            assert!((time - 5.0 - elapsed).abs() < 0.1, "{time} after {elapsed}");
            assert!((0.02..0.05).contains(&(time - last)), "{last} to {time}");
            last = time;
        }
        // A seek is followed at once.
        assert_eq!(clock.at(90.0, start + Duration::from_secs(2)), 90.0);
    }
}
