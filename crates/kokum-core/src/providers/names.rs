//! Remembers server addresses. The HTTP client looks them up for every request, even on an open
//! connection, and a single lost DNS packet makes a lookup take five seconds.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

use crate::locked;

/// After this, an address is still used, but looked up again in the background.
const FRESH: Duration = Duration::from_secs(60);
/// A lookup normally takes milliseconds. After this long, another try is likely to be faster.
const PATIENCE: Duration = Duration::from_millis(400);
const TRIES: u32 = 4;
const LIMIT: Duration = Duration::from_secs(10);

/// When each address was looked up, and what it is.
type Known = HashMap<String, (Instant, Vec<SocketAddr>)>;
type Lookup = Arc<dyn Fn(&str) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

struct Names {
    known: Arc<Mutex<Known>>,
    lookup: Lookup,
}

/// Shared by all sources.
static NAMES: LazyLock<Names> =
    LazyLock::new(|| Names::new(Arc::new(|h| Ok(h.to_socket_addrs()?.collect()))));

impl Names {
    fn new(lookup: Lookup) -> Self {
        Self { known: Arc::default(), lookup }
    }

    /// `host` includes the port.
    fn get(&self, host: &str, limit: Duration) -> io::Result<Vec<SocketAddr>> {
        if let Some((since, addresses)) = locked(&self.known).get_mut(host) {
            if since.elapsed() > FRESH {
                // Only one request refreshes it.
                *since = Instant::now();
                self.start(host, |_| {});
            }
            return Ok(addresses.clone());
        }
        let begin = Instant::now();
        let (sender, results) = channel();
        let mut running = 0;
        let mut started = 0;
        loop {
            if started < TRIES {
                let sender = sender.clone();
                self.start(host, move |result| drop(sender.send(result)));
                started += 1;
                running += 1;
            }
            let left = limit.saturating_sub(begin.elapsed());
            let wait = if started < TRIES { PATIENCE.min(left) } else { left };
            match results.recv_timeout(wait) {
                Ok(Ok(addresses)) => return Ok(addresses),
                Ok(Err(e)) => {
                    running -= 1;
                    // A quick refusal is an answer; asking more often doesn't change it.
                    if running == 0 {
                        return Err(e);
                    }
                    started = TRIES;
                }
                Err(RecvTimeoutError::Timeout) if begin.elapsed() < limit => {}
                Err(_) => return Err(io::ErrorKind::TimedOut.into()),
            }
        }
    }

    fn start(&self, host: &str, done: impl FnOnce(io::Result<Vec<SocketAddr>>) + Send + 'static) {
        let (host, known, lookup) = (host.to_owned(), self.known.clone(), self.lookup.clone());
        std::thread::spawn(move || {
            let result = lookup(&host);
            if let Ok(addresses) = &result
                && !addresses.is_empty()
            {
                locked(&known).insert(host, (Instant::now(), addresses.clone()));
            }
            done(result);
        });
    }
}

/// Whether a server's address leads to the local network, such as the one at home. Android asks the user
/// before an app may go there. May take a while, as the name has to be looked up.
pub fn in_local_network(url: &str) -> bool {
    let Ok(uri) = url.trim().parse::<Uri>() else { return false };
    let (Some(scheme), Some(authority)) = (uri.scheme(), uri.authority()) else { return false };
    // Only the local network itself knows these names, and Android doesn't look them up without asking.
    if authority.host().trim_end_matches('.').to_ascii_lowercase().ends_with(".local") {
        return true;
    }
    DefaultResolver::host_and_port(scheme, authority)
        .and_then(|host| NAMES.get(&host, LIMIT).ok())
        .is_some_and(|addresses| addresses.iter().any(|a| is_local(a.ip())))
}

/// The ranges that no server on the internet has, other than this device itself.
fn is_local(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            // The last one is for networks behind a provider's or a VPN's shared address.
            v4.is_private() || v4.is_link_local() || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

#[derive(Debug)]
pub struct Remembering;

impl Resolver for Remembering {
    fn resolve(
        &self,
        uri: &Uri,
        _: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let host = match (uri.scheme(), uri.authority()) {
            (Some(scheme), Some(authority)) => DefaultResolver::host_and_port(scheme, authority),
            _ => None,
        };
        let host = host.ok_or(ureq::Error::HostNotFound)?;
        let addresses = NAMES.get(&host, LIMIT.min(*timeout.after)).map_err(|e| match e.kind() {
            io::ErrorKind::TimedOut => ureq::Error::Timeout(timeout.reason),
            _ => ureq::Error::HostNotFound,
        })?;
        let mut result = self.empty();
        addresses.into_iter().take(16).for_each(|a| result.push(a));
        if result.is_empty() { Err(ureq::Error::HostNotFound) } else { Ok(result) }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    use super::*;

    const LONG: Duration = Duration::from_secs(5);

    /// Answers the nth lookup as `answer` says.
    fn names(answer: impl Fn(u32) -> io::Result<u8> + Send + Sync + 'static) -> (Names, Arc<AtomicU32>) {
        let count = Arc::new(AtomicU32::new(0));
        let counter = count.clone();
        let lookup = move |_: &str| {
            let n = counter.fetch_add(1, SeqCst);
            answer(n).map(|last| vec![SocketAddr::from(([10, 0, 0, last], 80))])
        };
        (Names::new(Arc::new(lookup)), count)
    }

    #[test]
    fn a_stalled_lookup_is_overtaken_and_the_answer_is_remembered() {
        let (names, count) = names(|n| {
            if n == 0 {
                std::thread::sleep(LONG);
            }
            Ok(1)
        });
        let begin = Instant::now();
        assert_eq!(names.get("a:80", LONG).unwrap()[0].to_string(), "10.0.0.1:80");
        assert!(begin.elapsed() < Duration::from_secs(1), "{:?}", begin.elapsed());
        names.get("a:80", LONG).unwrap();
        assert_eq!(count.load(SeqCst), 2);
    }

    #[test]
    fn an_old_address_is_used_while_it_is_refreshed() {
        let (names, _) = names(|n| Ok(n as u8));
        names.get("a:80", LONG).unwrap();
        let Some(old) = Instant::now().checked_sub(FRESH * 2) else { return };
        names.known.lock().unwrap().get_mut("a:80").unwrap().0 = old;
        assert_eq!(names.get("a:80", LONG).unwrap()[0].to_string(), "10.0.0.0:80");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(names.get("a:80", LONG).unwrap()[0].to_string(), "10.0.0.1:80");
    }

    #[test]
    fn local_servers_are_told_from_others() {
        for url in [
            "http://192.168.1.5:4533",
            "https://10.0.2.2",
            "http://172.31.0.1/music",
            "http://100.100.1.1",
            "http://[fd00::5]:4533",
            "http://[fe80::1]",
            "https://Music.local:4533",
        ] {
            assert!(in_local_network(url), "{url}");
        }
        for url in [
            "https://1.1.1.1",
            "http://172.32.0.1",
            "http://[2606:4700::1111]",
            "http://127.0.0.1:80",
            "nonsense",
            "",
        ] {
            assert!(!in_local_network(url), "{url}");
        }
    }

    #[test]
    fn unknown_names_fail_at_once_and_are_not_remembered() {
        let (names, count) = names(|n| if n == 0 { Err(io::ErrorKind::NotFound.into()) } else { Ok(1) });
        assert!(names.get("a:80", LONG).is_err());
        assert_eq!(count.load(SeqCst), 1);
        assert!(names.get("a:80", LONG).is_ok());
    }
}
