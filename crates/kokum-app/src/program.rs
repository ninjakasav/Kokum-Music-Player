//! Kokum as a program that is started with arguments.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use kokum_core::Library;
use kokum_player::Options;
use slint::{ComponentHandle, LogicalSize};

use crate::copying::Copier;
use crate::playback::Playback;
use crate::{MainWindow, Theme, controller, demo, platform};

const HELP: &str = "Kokum, a music player

Usage: kokum [OPTIONS]

  --demo               Try it with sample data; nothing is saved
  --screenshot <FILE>  Save a picture of the demo and quit
  --size <SIZE>        The demo's window, such as 700x640
  --text-size <SIZE>   The demo's text as a phone's settings would have it, such as 1.3
  --page <PAGE>        Open the demo at home, albums, tracks, sources or mini
  --help               Show this text";

#[derive(Default)]
struct Args {
    demo: bool,
    screenshot: Option<PathBuf>,
    page: Option<String>,
    size: Option<LogicalSize>,
    text_size: Option<f32>,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = Args::default();
    let mut rest = std::env::args().skip(1);
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--demo" => args.demo = true,
            "--screenshot" => {
                args.demo = true;
                args.screenshot = Some(rest.next().context("--screenshot needs a file")?.into());
            }
            "--size" => {
                let size = rest.next().and_then(|size| {
                    let (width, height) = size.split_once('x')?;
                    Some(LogicalSize::new(width.parse().ok()?, height.parse().ok()?))
                });
                args.size = Some(size.context("--size needs a size, such as 700x640")?);
            }
            "--text-size" => {
                let size = rest.next().and_then(|size| size.parse().ok()).filter(|size| *size > 0.0);
                args.text_size = Some(size.context("--text-size needs a number, such as 1.3")?);
            }
            "--page" => args.page = Some(rest.next().context("--page needs a page")?),
            "--help" | "-h" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            other => bail!("unknown option {other}; see --help"),
        }
    }
    Ok(args)
}

pub fn run() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args = parse_args()?;
    if !args.demo && platform::show_running() {
        return Ok(());
    }
    platform::begin();
    let (library, covers) = open_library(args.demo)?;
    let ui = MainWindow::new()?;
    platform::name_window()?;
    let options = Options { silent: args.demo, ..Options::default() };
    let playback = Playback::new(Arc::new(library), &options, controller::show)?;
    let copier = (!args.demo)
        .then(|| Copier::new(playback.library().clone(), covers.clone(), controller::show_copying));
    controller::start(&ui, playback, copier, covers, args.demo)?;
    if args.demo {
        present(&ui, args);
    }
    controller::open_window()?;
    let result = platform::run_until_quit();
    controller::stop();
    Ok(result?)
}

/// The library, and the folder for artwork if it is to be kept.
fn open_library(demo: bool) -> anyhow::Result<(Library, Option<PathBuf>)> {
    if demo {
        return Ok((demo::library()?, None));
    }
    let (library, covers) = platform::open_library()?;
    Ok((library, Some(covers)))
}

/// Shows what the arguments ask for in the demo.
fn present(ui: &MainWindow, args: Args) {
    demo::present(args.page.as_deref());
    if let Some(path) = args.screenshot {
        let window = ui.as_weak();
        // Long enough for the artwork and the resize to the mini player.
        slint::Timer::single_shot(Duration::from_millis(1800), move || {
            if let Err(e) = screenshot(&window.unwrap(), &path) {
                eprintln!("no screenshot: {e:#}");
            }
            let _ = slint::quit_event_loop();
        });
    }
    if let Some(size) = args.text_size {
        ui.global::<Theme>().set_zoom(size);
    }
    if let Some(size) = args.size {
        ui.window().set_size(size);
    }
}

fn screenshot(ui: &MainWindow, path: &Path) -> anyhow::Result<()> {
    let picture = ui.window().take_snapshot()?;
    image::save_buffer(path, picture.as_bytes(), picture.width(), picture.height(), image::ColorType::Rgba8)?;
    Ok(())
}
