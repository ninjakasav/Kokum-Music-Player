//! Makes the copies of music that is kept offline.
//!
//! Like [`Playback`](crate::playback::Playback), this needs no window and belongs to the whole program. It
//! tells what happens as [`News`], from its own thread.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kokum_core::{CopyEnd, CopyNews, Library, locked};

use crate::art::{self, Disk};
use crate::platform::RETRIES_COPIES;

/// After copies failed, they are tried again after so many minutes, then after the next number.
const TRY_AGAIN: [u64; 5] = [1, 2, 5, 15, 30];

/// What there is to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// This track is being copied, the `number`th of `total` in this round.
    Copying { title: String, number: usize, total: usize },
    /// A round is over, or something went wrong. Every one ends with this.
    Ended(Result<CopyEnd, String>),
    /// These tracks have a copy now, or none any more.
    Changed(Vec<i64>),
}

/// Every clone is the same one. Its thread ends with the last of them.
#[derive(Clone)]
pub struct Copier {
    library: Arc<Library>,
    wake: Sender<()>,
    now: Arc<Mutex<Now>>,
}

#[derive(Default)]
struct Now {
    /// A round is going on, or about to begin.
    busy: bool,
    /// The last news about a round.
    news: Option<News>,
}

impl Copier {
    /// `covers` is the folder that keeps artwork. `tell` must not wait for anything.
    pub fn new(library: Arc<Library>, covers: Option<PathBuf>, tell: impl Fn(News) + Send + 'static) -> Self {
        let (wake, woken) = channel();
        let now = Arc::new(Mutex::new(Now::default()));
        let worker = Worker {
            library: library.clone(),
            covers: Disk::new(covers),
            now: now.clone(),
            tell: Box::new(tell),
        };
        let thread = std::thread::Builder::new().name("copying".into());
        thread.spawn(move || worker.run(&woken)).expect("a thread starts");
        Self { library, wake, now }
    }

    /// There may be something to copy or to delete.
    pub fn wake(&self) {
        locked(&self.now).busy = true;
        let _ = self.wake.send(());
    }

    /// The same, unless a round is going on already.
    pub fn wake_if_idle(&self) {
        let mut now = locked(&self.now);
        if !now.busy {
            now.busy = true;
            let _ = self.wake.send(());
        }
    }

    /// Makes no more copies until the user wants some again.
    pub fn stop(&self) {
        self.set_stopped(true);
    }

    /// Goes on after [`stop`](Self::stop).
    pub fn go_on(&self) {
        self.set_stopped(false);
    }

    fn set_stopped(&self, stop: bool) {
        if let Err(e) = self.library.stop_copying(stop) {
            log::warn!("whether to copy wasn't saved: {e}");
        }
        // Also to stop: then there is news.
        self.wake();
    }

    /// The last [`News::Copying`] or [`News::Ended`], for a new window.
    pub fn news(&self) -> Option<News> {
        locked(&self.now).news.clone()
    }
}

struct Worker {
    library: Arc<Library>,
    covers: Disk,
    now: Arc<Mutex<Now>>,
    tell: Box<dyn Fn(News) + Send>,
}

impl Worker {
    fn run(&self, woken: &Receiver<()>) {
        if let Err(e) = self.library.check_copies() {
            log::warn!("the copies weren't checked: {e}");
        }
        let mut failures = 0;
        let mut pause = None;
        loop {
            failures = match wait(woken, pause) {
                Wait::Woken => 0,
                Wait::Over => failures + 1,
                Wait::Gone => return,
            };
            // One round is enough for all that was asked meanwhile.
            while woken.try_recv().is_ok() {}
            let again = self.round();
            let minutes = TRY_AGAIN[failures.min(TRY_AGAIN.len() - 1)];
            pause = (again && RETRIES_COPIES).then(|| Duration::from_secs(minutes * 60));
        }
    }

    /// Copies whatever is missing. Returns whether to try again later.
    fn round(&self) -> bool {
        locked(&self.now).busy = true;
        let mut copied = 0;
        let end = self.library.copy_offline(&mut |news| match news {
            CopyNews::Copying(track, left) => {
                self.tell_now(News::Copying {
                    title: track.title.clone(),
                    number: copied + 1,
                    total: copied + left,
                });
                copied += 1;
                // The cover should be there without the server, too.
                art::prepare(&self.library, &self.covers, &track);
            }
            CopyNews::Changed(ids) => (self.tell)(News::Changed(ids)),
        });
        let end = end.map_err(|e| {
            log::warn!("copying stopped: {e}");
            e.to_string()
        });
        let again = matches!(end, Err(_) | Ok(CopyEnd::Later(..)));
        locked(&self.now).busy = false;
        self.tell_now(News::Ended(end));
        again
    }

    fn tell_now(&self, news: News) {
        locked(&self.now).news = Some(news.clone());
        (self.tell)(news);
    }
}

#[derive(Debug, PartialEq)]
enum Wait {
    Woken,
    Over,
    /// Nobody will wake it any more.
    Gone,
}

/// Waits until it is woken, but no longer than `limit`.
fn wait(woken: &Receiver<()>, limit: Option<Duration>) -> Wait {
    let result = match limit {
        Some(limit) => woken.recv_timeout(limit),
        None => woken.recv().map_err(|_| RecvTimeoutError::Disconnected),
    };
    match result {
        Ok(()) => Wait::Woken,
        Err(RecvTimeoutError::Timeout) => Wait::Over,
        Err(RecvTimeoutError::Disconnected) => Wait::Gone,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use kokum_core::db::Db;
    use kokum_core::secrets::MemorySecrets;
    use kokum_core::{ProviderRegistry, Settings, TrackQuery, Want};

    use super::*;

    /// More than anything here takes, even on a busy computer.
    const PATIENCE: Duration = Duration::from_secs(20);

    /// With tracks from a folder that counts as one in the network, all to be kept offline.
    fn library(folder: &Path, count: usize) -> Arc<Library> {
        let music = folder.join("music");
        std::fs::create_dir(&music).unwrap();
        for i in 1..=count {
            std::fs::write(music.join(format!("{i}.mp3")), "no music").unwrap();
        }
        let secrets = Arc::new(MemorySecrets::default());
        let library = Library::new(Db::in_memory().unwrap(), ProviderRegistry::with_builtin(), secrets)
            .with_copies(folder.join("offline"));
        let settings = Settings::from([("path".into(), music.to_str().unwrap().into())]);
        let id = library.add_source("network-folder", "", &settings).unwrap();
        library.sync(id, &mut |_| {}).unwrap();
        let tracks = library.db().tracks(&TrackQuery::All, None).unwrap();
        let wants: Vec<_> = tracks.iter().map(|t| Want::Track(t.id)).collect();
        library.keep_offline(&wants, true).unwrap();
        Arc::new(library)
    }

    fn start(library: &Arc<Library>) -> (Copier, Receiver<News>) {
        let (sender, news) = channel();
        let copier = Copier::new(library.clone(), None, move |news| drop(sender.send(news)));
        (copier, news)
    }

    /// The numbers of the tracks in the next round, and its end.
    fn round(news: &Receiver<News>) -> (Vec<(usize, usize)>, CopyEnd) {
        let mut numbers = Vec::new();
        loop {
            match news.recv_timeout(PATIENCE).expect("it happens in time") {
                News::Copying { number, total, .. } => numbers.push((number, total)),
                News::Ended(end) => return (numbers, end.unwrap()),
                News::Changed(_) => {}
            }
        }
    }

    #[test]
    fn copies_are_made_without_a_window() {
        let folder = tempfile::tempdir().unwrap();
        let library = library(folder.path(), 3);
        let (copier, news) = start(&library);
        assert_eq!(copier.news(), None);
        copier.wake();
        assert_eq!(round(&news), (vec![(1, 3), (2, 3), (3, 3)], CopyEnd::Done));
        assert_eq!(copier.news(), Some(News::Ended(Ok(CopyEnd::Done))));
        assert_eq!(library.db().offline_numbers().unwrap().copies, 3);
    }

    #[test]
    fn it_can_be_stopped_and_goes_on() {
        let folder = tempfile::tempdir().unwrap();
        let library = library(folder.path(), 2);
        let (copier, news) = start(&library);
        copier.stop();
        assert_eq!(round(&news), (Vec::new(), CopyEnd::Stopped(2)));
        copier.wake_if_idle();
        assert_eq!(round(&news), (Vec::new(), CopyEnd::Stopped(2)));
        copier.go_on();
        assert_eq!(round(&news), (vec![(1, 2), (2, 2)], CopyEnd::Done));
    }

    #[test]
    fn it_ends_with_its_last_owner() {
        let (sender, woken) = channel();
        let soon = Some(Duration::from_millis(1));
        assert_eq!(wait(&woken, soon), Wait::Over);
        sender.send(()).unwrap();
        assert_eq!(wait(&woken, None), Wait::Woken);
        drop(sender);
        assert_eq!(wait(&woken, None), Wait::Gone);
        assert_eq!(wait(&woken, soon), Wait::Gone);
    }
}
