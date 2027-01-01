//! Kokum on Android: what the system wants from an app. Everything else is in `kokum-app`.

#![cfg(target_os = "android")]

mod about;
mod background;
mod bars;
mod certificates;
mod copies;
mod frames;
mod java;
mod motion;
mod network;
mod permission;
mod secrets;
mod session;

use std::time::Instant;

use kokum_app::phone::Wish;
use slint::android::AndroidApp;

/// Android calls this on a new thread for every new screen, possibly several times in a process.
#[unsafe(no_mangle)]
#[expect(clippy::needless_pass_by_value, reason = "Android's side gives it away")]
fn android_main(app: AndroidApp) {
    let started = Instant::now();
    begin_logging();
    if let Err(e) = run(&app, started) {
        log::error!("{e}");
    }
    log::info!("the screen is gone");
}

/// For every way in which Android starts Kokum.
fn begin_logging() {
    android_logger::init_once(
        android_logger::Config::default().with_tag("kokum").with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
}

fn run(app: &AndroidApp, started: Instant) -> anyhow::Result<()> {
    let folder = app.internal_data_path().ok_or_else(|| anyhow::anyhow!("Android gives no folder"))?;
    let screen = app.clone();
    slint::android::init_with_event_listener(app.clone(), move |event| {
        motion::follow(event);
        bars::follow(&screen, event);
    })?;
    java::begin(app);
    let session = session::open(&folder)?;
    kokum_app::phone::on_wish(|wish| match wish {
        Wish::LocalNetwork { in_settings } => permission::ask_for_local_network(in_settings),
        Wish::Licenses => about::show_licenses(),
        Wish::Website => about::open_website(),
    });
    let (playback, copier) = (session.playback.clone(), session.copier.clone());
    kokum_app::phone::run_screen(playback, copier, session.covers.clone(), |window| {
        frames::measure(window, started);
    })
}
