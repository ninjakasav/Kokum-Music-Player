//! The end of the desktop session: Kokum must not hold it up.

use std::time::Duration;

/// Whether the user is logging out or shutting down. Plasma then closes every window and waits until
/// they are gone, so hiding or minimizing one would stop it. Other desktops just end the programs.
#[cfg(target_os = "linux")]
pub fn is_ending() -> bool {
    let ask = || -> Result<(bool,), dbus::Error> {
        dbus::blocking::Connection::new_session()?
            .with_proxy("org.kde.ksmserver", "/KSMServer", Duration::from_millis(500))
            .method_call("org.kde.KSMServerInterface", "isShuttingDown", ())
    };
    ask().is_ok_and(|(ending,)| ending)
}

#[cfg(not(target_os = "linux"))]
pub fn is_ending() -> bool {
    false
}

/// Quits properly when the system or a terminal asks for it.
#[cfg(unix)]
pub fn quit_on_signals() -> std::io::Result<()> {
    use std::io::Read;
    use std::os::fd::IntoRawFd;
    use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

    static PIPE: AtomicI32 = AtomicI32::new(-1);

    /// Hardly anything is allowed in here; the thread below does the rest.
    extern "C" fn signalled(_: libc::c_int) {
        // SAFETY: `write` may be called in a signal handler, and the pipe stays open for good.
        unsafe { libc::write(PIPE.load(Relaxed), [0u8].as_ptr().cast(), 1) };
    }

    let (mut reader, writer) = std::io::pipe()?;
    PIPE.store(writer.into_raw_fd(), Relaxed);
    std::thread::Builder::new().name("signals".into()).spawn(move || {
        if reader.read_exact(&mut [0]).is_ok() {
            exit_soon();
            let _ = slint::quit_event_loop();
        }
    })?;
    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: the handler has the right signature and only does what handlers may do.
        if unsafe { libc::signal(signal, signalled as *const () as libc::sighandler_t) } == libc::SIG_ERR {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn quit_on_signals() -> std::io::Result<()> {
    Ok(())
}

/// Ends the program if quitting takes too long, such as with a server that doesn't answer. The library
/// is safe at any time.
pub fn exit_soon() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        log::warn!("quitting took too long");
        // SAFETY: always allowed. Unlike `std::process::exit` it runs nothing that could wait as well.
        #[cfg(unix)]
        unsafe {
            libc::_exit(0)
        };
        #[cfg(not(unix))]
        std::process::exit(0);
    });
}
