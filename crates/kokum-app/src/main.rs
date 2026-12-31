#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accent;
mod art;
mod autoplay;
mod choice;
mod controller;
mod demo;
mod equalizer;
mod identity;
mod install;
mod latest;
mod listening;
mod media;
mod model;
mod order;
mod outputs;
mod place;
mod playback;
mod pointer;
mod rules;
mod running;
mod saved;
mod secrets;
mod selection;
mod session;
mod sleep;
mod stats;
mod surround;
mod tray;
mod visual;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use kokum_core::db::Db;
use kokum_core::secrets::MemorySecrets;
use kokum_core::{Library, ProviderRegistry};
use slint::{ComponentHandle, LogicalSize};

pub use ui::*;

/// What Slint makes of the files in `ui`.
#[allow(clippy::all, clippy::todo, clippy::unwrap_used, clippy::too_many_lines, unused_qualifications)]
mod ui {
    slint::include_modules!();
}

const HELP: &str = "Kokum, a music player

Usage: kokum [OPTIONS]

  --demo               Try it with sample data; nothing is saved
  --screenshot <FILE>  Save a picture of the demo and quit
  --size <SIZE>        The demo's window, such as 700x640
  --page <PAGE>        Open the demo at home, albums, tracks, sources or mini
  --help               Show this text";

#[derive(Default)]
struct Args {
    demo: bool,
    screenshot: Option<PathBuf>,
    page: Option<String>,
    size: Option<LogicalSize>,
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

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args = parse_args()?;
    if !args.demo && running::show() {
        return Ok(());
    }

    #[cfg(windows)]
    identity::register();

    let mut registry = ProviderRegistry::with_builtin();
    let mut covers = None;
    let library = if args.demo {
        registry.register(demo::descriptor());
        let library = Library::new(Db::in_memory()?, registry, Arc::new(MemorySecrets::default()));
        demo::fill(&library)?;
        library
    } else {
        let dirs = |name| directories::ProjectDirs::from("", "", name).context("there is no home folder");
        let (dirs, old) = (dirs("Kokum")?, dirs("Kokam")?);
        move_data(old.data_dir(), dirs.data_dir())
            .with_context(|| format!("couldn't move the library from {}", old.data_dir().display()))?;
        std::fs::create_dir_all(dirs.data_dir())?;
        covers = Some(dirs.cache_dir().join("covers"));
        let db = Db::open(&dirs.data_dir().join("library.db"))?;
        Library::new(db, registry, secrets::keychain()).with_copies(dirs.data_dir().join("offline"))
    };

    let ui = MainWindow::new()?;
    // The desktop finds the icon through the menu entry of this name.
    slint::set_xdg_app_id(identity::app_id())?;
    controller::start(&ui, Arc::new(library), covers, args.demo)?;
    if args.demo {
        demo::present(args.page.as_deref());
    }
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
    if let Some(size) = args.size.filter(|_| args.demo) {
        ui.window().set_size(size);
    }
    controller::open_window()?;
    #[cfg(windows)]
    running::listen();
    if let Err(e) = session::quit_on_signals() {
        log::warn!("signals end Kokum at once: {e}");
    }
    // Not until the last window closes: it may only be hidden in the tray.
    let result = slint::run_event_loop_until_quit();
    session::exit_soon();
    controller::stop();
    Ok(result?)
}

/// The app was first called Kokam: its data moves to the new name, once.
fn move_data(old: &Path, new: &Path) -> std::io::Result<()> {
    if new.exists() || !old.exists() {
        return Ok(());
    }
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(old, new)
}

fn screenshot(ui: &MainWindow, path: &Path) -> anyhow::Result<()> {
    let picture = ui.window().take_snapshot()?;
    image::save_buffer(path, picture.as_bytes(), picture.width(), picture.height(), image::ColorType::Rgba8)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_moves_once_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("kokum-move-{}", std::process::id()));
        let (old, new) = (dir.join("kokam"), dir.join("share/kokum"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("library.db"), "mine").unwrap();
        move_data(&old, &new).unwrap();
        assert!(!old.exists());
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("library.db"), "other").unwrap();
        move_data(&old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("library.db")).unwrap(), "mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
