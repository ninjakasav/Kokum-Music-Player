//! Secure connections on Android: Kokum's own, and libmpv's. Needs the internet, so only by hand:
//! `scripts/android/cargo.sh x86_64 test --manifest-path android/Cargo.toml --test internet -- --ignored`

#![cfg(target_os = "android")]
#![allow(clippy::unwrap_used, reason = "these are tests")]

#[path = "../src/certificates.rs"]
mod certificates;

use std::sync::mpsc::channel;
use std::time::Duration;

use kokum_core::{LibraryTrack, StreamSource, update};
use kokum_player::{Event, Options, Player};

#[test]
#[ignore = "needs the internet"]
fn kokum_connects_securely() {
    let release = update::latest().unwrap();
    println!("the latest release: {}", release.page());
}

#[test]
#[ignore = "needs the internet"]
fn libmpv_connects_securely() {
    let (sender, events) = channel();
    let location = "https://ice1.somafm.com/groovesalad-128-mp3";
    let player = Player::new(
        &Options { silent: true, certificates: certificates::bundle(&std::env::temp_dir()) },
        move |_| Ok(StreamSource { location: location.into(), ..Default::default() }),
        move |event| drop(sender.send(event)),
    )
    .unwrap();
    player.play(vec![LibraryTrack { title: "Radio".into(), ..Default::default() }], 0);
    loop {
        match events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::Position { ms, .. } if ms > 2000 => break,
            Event::Failed { reason, .. } => panic!("{reason}"),
            _ => {}
        }
    }
}
