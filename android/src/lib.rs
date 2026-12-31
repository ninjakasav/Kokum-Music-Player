//! Kokum on Android: what the system wants from an app. Everything else is in `kokum-app`.

#![cfg(target_os = "android")]

mod background;
mod certificates;
mod frames;
mod permission;
mod session;

use std::ffi::{c_int, c_void};
use std::time::Instant;

use slint::android::AndroidApp;

#[link(name = "avcodec")]
unsafe extern "C" {
    fn av_jni_set_java_vm(vm: *mut c_void, log: *mut c_void) -> c_int;
}

/// Android calls this on a new thread for every new screen, possibly several times in a process.
#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    let started = Instant::now();
    android_logger::init_once(
        android_logger::Config::default().with_tag("kokum").with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
    if let Err(e) = run(app, started) {
        log::error!("{e}");
    }
    log::info!("the screen is gone");
}

fn run(app: AndroidApp, started: Instant) -> anyhow::Result<()> {
    // One of mpv's ways to play sound is a class of Java's.
    // SAFETY: the pointer is the process's virtual machine, which stays.
    unsafe { av_jni_set_java_vm(app.vm_as_ptr(), std::ptr::null_mut()) };
    let folder = app.internal_data_path().ok_or_else(|| anyhow::anyhow!("Android gives no folder"))?;
    slint::android::init(app.clone())?;
    background::begin(&app);
    let session = session::open(&folder)?;
    kokum_app::phone::on_connecting(move || permission::wait_for_local_network(&app));
    kokum_app::phone::run_screen(session.playback.clone(), session.covers.clone(), |window| {
        frames::measure(window, started);
    })
}
