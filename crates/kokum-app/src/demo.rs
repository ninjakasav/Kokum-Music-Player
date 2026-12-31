//! Sample data from the design file, as one more provider. Its tracks are silent.

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use image::{ImageFormat, Rgb, RgbImage};
use kokum_core::db::Db;
use kokum_core::offline::Kept;
use kokum_core::secrets::MemorySecrets;
use kokum_core::smart::{Condition, NumberField, Rules, SmartSort, TextField, TextTest, TimeField};
use kokum_core::update::Release;
use kokum_core::*;
use kokum_player::{Device, Layout, Speakers};

use crate::controller::post;
use crate::install::Install;
use crate::{ArtistTab, Entry, EntryAction, FillMode, Page, SettingsTab, StatsPeriod, ViewMode};

/// Title, artist, seconds, genre, year and cover colours.
type Sample = (&'static str, &'static str, u64, &'static str, i32, u32, u32);

const TRACKS: &[Sample] = &[
    // The queue
    ("Midnight Drive", "Neon Coast", 222, "Synthwave", 2021, 0xff5f8f, 0x7c6cff),
    ("Glass Waves", "Oceanic", 245, "Ambient", 2023, 0x22d3ee, 0x3b82f6),
    ("Electric Bloom", "Circuit Garden", 198, "Electro", 2020, 0xfbbf24, 0xf97316),
    ("Slow Orbit", "Satellite", 311, "Lo-fi", 2022, 0x34d399, 0x0ea5e9),
    // Recently played
    ("Golden Hour", "Ivy Fields", 204, "Indie", 2022, 0xff5f8f, 0x7c6cff),
    ("Static Love", "The Volts", 178, "Rock", 2019, 0x22d3ee, 0x3b82f6),
    ("Paper Planes", "Mellow D", 252, "Hip-hop", 2020, 0xfbbf24, 0xf97316),
    ("Neon Rain", "KODA", 216, "Electro", 2023, 0x34d399, 0x0ea5e9),
    // Most played
    ("Solar Flare", "Nova Kid", 185, "Pop", 2021, 0xa78bfa, 0xf472b6),
    ("Gravity", "Lunar Park", 241, "Indie", 2018, 0xf87171, 0xfbbf24),
    ("Daydream", "Cloud Nine Club", 213, "Pop", 2022, 0x60a5fa, 0x34d399),
    ("Runaway", "The Echoes", 167, "Rock", 2020, 0xc084fc, 0x22d3ee),
    // Recently added
    ("Crystal Skies", "Aurora Lane", 238, "Ambient", 2024, 0xff5f8f, 0x7c6cff),
    ("Low Tide", "Maren", 260, "Ambient", 2024, 0x22d3ee, 0x3b82f6),
    ("Fireflies", "June & The Wave", 195, "Indie", 2024, 0xfbbf24, 0xf97316),
    ("Ultraviolet", "Prism Club", 229, "Electro", 2024, 0x34d399, 0x0ea5e9),
    // Similar
    ("Afterglow", "Velvet Static", 284, "Synthwave", 2020, 0xa78bfa, 0xf472b6),
    ("Slow Motion", "Cassette Hearts", 207, "Synthwave", 2019, 0xf87171, 0xfbbf24),
    ("Satellite Signals", "Orbital", 302, "Synthwave", 2021, 0x60a5fa, 0x34d399),
    ("Midnight Parade", "The Night Owls", 191, "Synthwave", 2022, 0xc084fc, 0x22d3ee),
    // More
    ("Echo Chamber", "Reverb • Neon Coast", 273, "Rock", 2017, 0xff5f8f, 0x7c6cff),
    ("Sugar Rush", "Bubblegum Riot", 161, "Pop", 2023, 0x22d3ee, 0x3b82f6),
    ("Northern Lights", "Neon Coats", 326, "Ambient", 2018, 0xfbbf24, 0xf97316),
    ("Camomile", "Neon-Coast", 236, "Lo-fi", 2021, 0x34d399, 0x0ea5e9),
];

const PLAYLISTS: [(&str, usize); 5] = [
    ("Chill Vibes", 24),
    ("Workout Mix", 31),
    ("Focus Flow", 18),
    ("Late Night Jazz", 12),
    ("Road Trip", 27),
];

/// For the first track, over and over, one every four seconds; the second has them without times.
const LYRICS: [&str; 12] = [
    "Streetlights draw a silver line",
    "Radio hums, the road is mine",
    "Salt on the window, wind in the wheel",
    "Tell me the night isn't meant to be real",
    "",
    "Midnight drive, slow and wide",
    "Every mile a turning tide",
    "Leave the city, leave the noise, leave the clocks that never told us where the coast begins",
    "Midnight drive, side by side",
    "",
    "Morning waits behind the hill",
    "We could be there, standing still",
];

/// The "server" can't be reached.
static AWAY: AtomicBool = AtomicBool::new(false);

/// With the playlists on the "server".
struct Demo(Mutex<Vec<RemotePlaylist>>);

fn descriptor() -> ProviderDescriptor {
    ProviderDescriptor {
        kind: "demo",
        name: "Demo",
        description: "Silent sample tracks",
        note: "Nothing is saved: all changes are gone when Kokum quits.",
        playlists: PlaylistSync::Both,
        remote: true,
        fields: &[],
        build: Arc::new(|_| {
            let playlist = |(i, &(name, count)): (usize, &(&str, usize))| RemotePlaylist {
                remote_id: name.into(),
                name: name.into(),
                track_ids: (0..count).map(|n| ((n + i * 5 + 8) % TRACKS.len()).to_string()).collect(),
                read_only: false,
            };
            Ok(Arc::new(Demo(Mutex::new(PLAYLISTS.iter().enumerate().map(playlist).collect()))))
        }),
    }
}

fn sample(id: &str) -> Result<&'static Sample> {
    id.parse().ok().and_then(|i: usize| TRACKS.get(i)).ok_or(Error::NotFound("track"))
}

impl LibraryProvider for Demo {
    fn check(&self) -> Result<()> {
        if AWAY.load(Relaxed) { Err(Error::Offline("this is a demo".into())) } else { Ok(()) }
    }

    fn scan(&self, _: &KnownTracks, sink: &mut ScanSink) -> Result<Scan> {
        for (i, &(title, artist, seconds, genre, year, ..)) in TRACKS.iter().enumerate() {
            sink(ScanItem::Track(Box::new(Track {
                remote_id: i.to_string(),
                title: title.into(),
                artist: artist.into(),
                album: format!("{title} EP"),
                genre: genre.into(),
                year: Some(year),
                duration_ms: seconds * 1000,
                added_at: if (12..16).contains(&i) { 1000 - i as i64 } else { i as i64 },
                artwork_id: Some(i.to_string()),
                ..Track::default()
            })))?;
        }
        Ok(Scan::Complete)
    }

    fn stream(&self, id: &str) -> Result<StreamSource> {
        let seconds = sample(id)?.2;
        Ok(StreamSource {
            location: format!(
                // Something for the visualizer; the demo has no sound device.
                "av://lavfi:anoisesrc=color=pink:amplitude=0.4:d={seconds},tremolo=f=2.1:d=0.8,\
             equalizer=f=110:t=o:w=1.5:g=14,equalizer=f=900:t=o:w=1:g=9,equalizer=f=4500:t=o:w=1.4:g=10"
            ),
            ..Default::default()
        })
    }

    fn artwork(&self, id: &str, size: u32) -> Result<Option<Vec<u8>>> {
        let &(.., top, bottom) = sample(id)?;
        let mix = |shift: u32, y: u32| {
            let channel = |c: u32| (c >> shift & 0xff) as f32;
            (channel(top) + (channel(bottom) - channel(top)) * y as f32 / size as f32) as u8
        };
        let cover = RgbImage::from_fn(size, size, |_, y| Rgb([mix(16, y), mix(8, y), mix(0, y)]));
        let mut png = Cursor::new(Vec::new());
        cover.write_to(&mut png, ImageFormat::Png).map_err(|e| Error::Remote(e.to_string()))?;
        Ok(Some(png.into_inner()))
    }

    fn lyrics(&self, track: &LibraryTrack) -> Result<Option<Lyrics>> {
        let line = |ms, text: &str| LyricsLine { ms, text: text.into() };
        let lines = match track.remote_id.as_str() {
            "0" => LYRICS.iter().cycle().zip((8000..track.duration_ms).step_by(4000)),
            "1" => return Ok(Lyrics::new(LYRICS.map(|text| line(None, text)).to_vec())),
            _ => return Ok(None),
        };
        Ok(Lyrics::new(lines.map(|(text, ms)| line(Some(ms), text)).collect()))
    }

    fn playlists(&self) -> Result<Vec<RemotePlaylist>> {
        Ok(locked(&self.0).clone())
    }

    fn create_playlist(&self, name: &str) -> Result<String> {
        let mut playlists = locked(&self.0);
        let remote_id = format!("new-{}-{name}", playlists.len());
        playlists.push(RemotePlaylist {
            remote_id: remote_id.clone(),
            name: name.into(),
            ..Default::default()
        });
        Ok(remote_id)
    }

    fn set_playlist_tracks(&self, id: &str, _: &[String], to: &[String]) -> Result<()> {
        self.change(id, |p| p.track_ids = to.to_vec())
    }

    fn rename_playlist(&self, id: &str, name: &str) -> Result<()> {
        self.change(id, |p| p.name = name.into())
    }

    fn delete_playlist(&self, id: &str) -> Result<()> {
        locked(&self.0).retain(|p| p.remote_id != id);
        Ok(())
    }
}

impl Demo {
    fn change(&self, id: &str, change: impl FnOnce(&mut RemotePlaylist)) -> Result<()> {
        let mut playlists = locked(&self.0);
        playlists.iter_mut().find(|p| p.remote_id == id).map(change).ok_or(Error::NotFound("playlist"))
    }
}

/// The sample library, which is only in memory.
pub fn library() -> Result<Library> {
    let mut registry = ProviderRegistry::with_builtin();
    registry.register(descriptor());
    let library = Library::new(Db::in_memory()?, registry, Arc::new(MemorySecrets::default()));
    fill(&library)?;
    Ok(library)
}

/// Adds the demo source, with a listening history that fills the Home sections.
fn fill(library: &Library) -> Result<()> {
    let source = library.add_source("demo", "Demo", &Settings::new())?;
    library.sync(source, &mut |_| {})?;
    let mut db = library.db();
    let mut tracks = db.tracks(&TrackQuery::All, None)?;
    tracks.sort_by_key(|t| t.id);
    for (i, track) in tracks[4..12].iter().enumerate() {
        let (plays, last) = if i < 4 { (1, 1000 - i as i64) } else { (20 - i, 100 - i as i64) };
        for _ in 0..plays {
            db.record_play(track.id, last)?;
        }
        db.set_favorites(&[track.id], i % 3 == 1)?;
    }
    for name in ["Coast FM", "Night Signal", "Radio Fjord"] {
        let host = name.to_lowercase().replace(' ', "-");
        db.add_station(name, &format!("https://{host}.example/live"))?;
    }
    Ok(())
}

fn add_smart(library: &Library) -> Result<i64> {
    let conditions = vec![
        Condition::Text { field: TextField::Genre, test: TextTest::IsNot, text: "Rock".into() },
        Condition::Number { field: NumberField::Year, from: Some(2020), to: Some(2024) },
        Condition::Number { field: NumberField::Length, from: Some(200), to: None },
        Condition::Time { field: TimeField::Played, days: 30, within: false },
    ];
    let (sort, descending, limit) = (SmartSort::Year, true, Some(20));
    let rules = Rules { conditions, sort, descending, limit, ..Rules::default() };
    let db = library.db();
    db.save_smart_playlist(None, "Newer discoveries", &rules)
}

/// Some plays on most days of the last year, more of some tracks than of others.
fn hear_much(library: &Library) -> Result<()> {
    let mut db = library.db();
    db.delete_history()?;
    let tracks = db.tracks(&TrackQuery::All, None)?;
    let now = now();
    for n in 0..900usize {
        let track = &tracks[(n * n + n / 7) % 97 % tracks.len()];
        db.record_play(track.id, now - (900 - n as i64) * 34_567 - (n as i64 * 7919) % 50_000)?;
    }
    Ok(())
}

/// As if some tracks and albums had been copied.
fn keep_some(library: &Library) {
    let mut db = library.db();
    let tracks = db.tracks(&TrackQuery::All, None).unwrap_or_default();
    let wants: Vec<_> = tracks.iter().skip(1).step_by(4).map(|t| Want::Track(t.id)).collect();
    let albums =
        tracks.iter().step_by(5).map(|t| Want::Album { name: t.album.clone(), artist: t.artist.clone() });
    let playlists = db.playlists().unwrap_or_default();
    let playlist = playlists.iter().skip(1).take(1).map(|p| Want::Playlist(p.id));
    let wants: Vec<_> = wants.into_iter().chain(albums).chain(playlist).collect();
    let mut result = db.keep_offline(&wants, true);
    for wanted in db.wanted_offline(&[1]).unwrap_or_default().into_iter().skip(1).take(9) {
        let copy = Kept { key: wanted.key, size: 28_400_000, version: None };
        result = result.and(db.add_copy(&copy));
    }
    if let Err(e) = result {
        log::warn!("no copies in the demo: {e}");
    }
}

/// Shows what the design shows.
#[expect(clippy::too_many_lines, reason = "a list of pages")]
pub fn present(page: Option<&str>) {
    // Such as "artists" or, with something typed into the search, "artists:neon".
    let page = page.unwrap_or("home");
    let (page, typed) = page.split_once(':').unwrap_or((page, ""));
    let (page, typed) = (page.to_owned(), typed.to_owned());
    post(move |c| {
        let mut queue = c.library().db().tracks(&TrackQuery::All, None).unwrap_or_default();
        queue.sort_by_key(|t| t.id);
        queue.truncate(4);
        if page != "empty-queue" {
            let first = match page.as_str() {
                "lyrics-plain" => 1,
                "lyrics-none" => 2,
                _ => 0,
            };
            c.player().play(queue, first);
            c.player().seek(72_000);
        }
        match page.as_str() {
            "albums" => c.navigate(Page::Albums),
            "tracks" => c.navigate(Page::Tracks),
            "genres" => c.navigate(Page::Genres),
            "artists" => c.navigate(Page::Artists),
            "artist" | "artist-albums" | "artist-names" => {
                if let Ok(Some(artist)) = c.library().db().artist_named("Neon Coast") {
                    c.open_artist(artist);
                }
                match page.as_str() {
                    "artist-albums" => c.show_artist(ArtistTab::Albums),
                    "artist-names" => c.edit_artist_names(),
                    _ => {}
                }
            }
            "artist-settings" => c.open_settings(SettingsTab::Artists),
            "playlist" => c.open_playlist(1),
            "favorites" => c.navigate(Page::Favorites),
            "shuffled-albums" | "shuffled-tracks" | "shuffled-artists" | "shuffled-favorites" => {
                c.navigate(match page.as_str() {
                    "shuffled-albums" => Page::Albums,
                    "shuffled-tracks" => Page::Tracks,
                    "shuffled-artists" => Page::Artists,
                    _ => Page::Favorites,
                });
                c.shuffle_list();
            }
            "lyrics" | "lyrics-plain" | "lyrics-none" => c.show_lyrics(true),
            "lyrics-offset" => {
                c.show_lyrics(true);
                // As soon as they are there, as the buttons do it.
                slint::Timer::single_shot(std::time::Duration::from_millis(300), || {
                    post(|c| c.change_offset(-10_500));
                });
            }
            "sources" => c.open_settings(SettingsTab::Sources),
            // A server that isn't there: saving a new address fails.
            "edit-source" => {
                let settings = [("url", "http://127.0.0.1:1"), ("username", "me")];
                let settings = settings.map(|(key, value)| (key.to_owned(), value.to_owned()));
                let added = c.library().db().add_source("navidrome", "Home", &settings.into());
                c.open_settings(SettingsTab::Sources);
                if let Ok(id) = added {
                    c.edit_source(id);
                }
            }
            "settings" => c.open_settings(SettingsTab::General),
            "delete-history" => {
                c.open_settings(SettingsTab::General);
                // Once it knows how many there are.
                let ask = || post(|c| c.ask_to_delete_history());
                slint::Timer::single_shot(std::time::Duration::from_millis(500), ask);
            }
            "about" => c.open_settings(SettingsTab::About),
            // As if a newer one was out, for the Arch package or for a build of one's own.
            "update" | "update-page" => {
                let files = vec!["kokum-9.9.9-1-x86_64.pkg.tar.zst".to_owned()];
                let release = Release { version: "9.9.9".parse().expect("it is a version"), files };
                let install = if page == "update" { Install::Arch } else { Install::Unknown };
                c.show_update(&release, &install);
                c.open_settings(SettingsTab::About);
            }
            "sleep" => c.sleep_after(30),
            "mini-sleep" => {
                c.sleep_after(30);
                c.set_mini(true);
            }
            "muted" | "muted-mini" => {
                c.toggle_mute();
                c.with_app(|app| app.set_mute_notice(true));
                c.set_mini(page == "muted-mini");
            }
            "equalizer" => {
                c.switch_equalizer(true);
                c.choose_preset(6);
                c.open_settings(SettingsTab::Equalizer);
            }
            "sound" | "sound-virtual" => {
                let device = |name: &str| Device { name: name.into(), label: name.into() };
                c.show_devices(
                    ["Built-in Audio Stereo", "HDMI Surround 5.1", "Headphones"].map(device).into(),
                );
                let speakers = Speakers {
                    name: "hdmi".into(),
                    label: "HDMI Surround 5.1".into(),
                    channels: Some(6),
                    subwoofer: true,
                    layout: Some(Layout::Surround51),
                    is_virtual: page == "sound-virtual",
                };
                c.show_speakers(Some(speakers));
                c.set_fill(FillMode::Automatic);
                c.open_settings(SettingsTab::Sound);
            }
            "offline" | "offline-compact" | "offline-grid" | "offline-albums" | "offline-settings" => {
                keep_some(c.library());
                c.library_changed();
                match page.as_str() {
                    "offline-settings" => c.open_settings(SettingsTab::Offline),
                    "offline-albums" => c.navigate(Page::Albums),
                    _ => {
                        // After the first sync, which would find it.
                        slint::Timer::single_shot(std::time::Duration::from_millis(500), || {
                            AWAY.store(true, Relaxed);
                            post(|c| c.look_for(1));
                        });
                        let view = if page == "offline-grid" { ViewMode::Grid } else { ViewMode::Compact };
                        if page != "offline" {
                            c.show_views(view);
                        }
                        c.navigate(Page::Tracks);
                    }
                }
            }
            "appearance" => c.open_settings(SettingsTab::Appearance),
            "some-sections" => [0, 2, 4].into_iter().for_each(|s| c.toggle_section(s)),
            "no-sections" | "empty-queue" => (0..5).for_each(|s| c.toggle_section(s)),
            "hidden-settings" => {
                [0, 3].into_iter().for_each(|s| c.toggle_section(s));
                c.open_settings(SettingsTab::Appearance);
            }
            "new-station" => c.new_station(),
            // The first track of "Recently Played", and its playlists.
            "track-menu" => {
                let click = || post(|c| c.show_track_menu());
                slint::Timer::single_shot(std::time::Duration::from_millis(500), click);
            }
            "new-playlist" => {
                // Once the queue is there.
                let new = || post(|c| c.new_playlist(Vec::new()));
                slint::Timer::single_shot(std::time::Duration::from_millis(500), new);
            }
            // A track on its way up, once the playlist is there.
            "dragging" => {
                c.open_playlist(1);
                let drag = || post(|c| c.show_dragging());
                slint::Timer::single_shot(std::time::Duration::from_millis(500), drag);
            }
            "find" => {
                c.navigate(Page::Tracks);
                c.show_find();
                let search = || post(|c| c.type_to_find("neon"));
                slint::Timer::single_shot(std::time::Duration::from_millis(500), search);
            }
            "smart" | "smart-editor" => {
                let id = add_smart(c.library()).unwrap_or_default();
                c.open_smart(id);
                c.refresh_smart();
                if page == "smart-editor" {
                    let edit = move || post(move |c| c.edit_smart(Some(id)));
                    slint::Timer::single_shot(std::time::Duration::from_millis(500), edit);
                }
            }
            // Some tracks of a playlist, once it is there.
            "selection" => {
                c.open_playlist(1);
                let select = || post(|c| c.select_rows(&[1, 2, 4]));
                slint::Timer::single_shot(std::time::Duration::from_millis(500), select);
            }
            // Once the sidebar has its lists.
            "edit-station" | "rename-playlist" | "remove-playlist" => {
                let (entry, id) =
                    if page == "edit-station" { (Entry::Station, -1) } else { (Entry::Playlist, 1) };
                let action = if page == "remove-playlist" { EntryAction::Remove } else { EntryAction::Edit };
                let edit = move || post(move |c| c.edit(entry, id, action));
                slint::Timer::single_shot(std::time::Duration::from_millis(500), edit);
            }
            "stats" | "stats-year" | "stats-always" => {
                if let Err(e) = hear_much(c.library()) {
                    log::warn!("no statistics in the demo: {e}");
                }
                c.navigate(Page::Stats);
                let period = match page.as_str() {
                    "stats-year" => StatsPeriod::Year,
                    "stats-always" => StatsPeriod::Always,
                    _ => StatsPeriod::Month,
                };
                // Once the page knows this month.
                let choose = move || post(move |c| c.choose_period(period));
                slint::Timer::single_shot(std::time::Duration::from_millis(500), choose);
            }
            "queue" => c.expand("Now Playing Queue"),
            "grid" => {
                c.show_views(ViewMode::Grid);
                c.navigate(Page::Albums);
            }
            "compact" => {
                c.show_views(ViewMode::Compact);
                c.navigate(Page::Tracks);
            }
            "expanded" => {
                c.show_views(ViewMode::Grid);
                // Once Home has its sections.
                let expand = || post(|c| c.expand("Random Tracks"));
                slint::Timer::single_shot(std::time::Duration::from_millis(500), expand);
            }
            "mini" => c.set_mini(true),
            "player" => c.with_app(|app| app.set_player_open(true)),
            "lists" => c.with_app(|app| app.set_lists_open(true)),
            "bars" => c.cycle_visualizer(),
            "mini-bars" => {
                c.cycle_visualizer();
                c.set_mini(true);
            }
            "paused" => c.player().set_paused(true),
            _ => {}
        }
        if !typed.is_empty() {
            // Once the page has its list.
            slint::Timer::single_shot(std::time::Duration::from_millis(500), move || {
                post(move |c| c.type_search(&typed));
            });
        }
    });
}
