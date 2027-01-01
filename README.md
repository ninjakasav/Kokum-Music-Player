<p align="center">
  <img src="packaging/kokum.svg" width="96" alt="">
</p>

<h1 align="center">Kokum</h1>

<p align="center">
  A light, fast music player for your own music:<br>
  local folders, network folders, Navidrome, Subsonic and Jellyfin, all in one library.
</p>

![Kokum's Home page, with the queue, recent and most played tracks, and the player](docs/screenshot.png)

Kokum is a native program written in Rust, with [Slint](https://slint.dev) for the interface and
[mpv](https://mpv.io)'s library for playback. There is no web view inside. It runs on Linux, and
on Windows and Android as a preview; see [Platforms](#platforms).

**Contents:** [Features](#features) · [Install](#install) · [First steps](#first-steps) ·
[Keyboard](#keyboard) · [Your data](#your-data) · [Platforms](#platforms) ·
[Known limits](#known-limits) · [Development](#development) · [License](#license)

## Features

### One library from many places

| Source | What you need |
|---|---|
| Local folder | A folder with music files. A rescan reads only the files that changed. |
| Network folder | An SMB, NFS or WebDAV share that your system has mounted |
| Navidrome | The server's address, your user name and password |
| Subsonic | The same, for any Subsonic-compatible server |
| Jellyfin | The same |

- Add as many sources as you like, also several of one kind. You browse and search them together.
- Browsing and search keep working while a server is offline, and a failed sync never removes tracks.
- **Keep offline**: tracks, albums and playlists that you mark are copied to this computer and play without the server.
  You choose how much space they may take, and their quality.
- **Statistics**: your plays, hours and most heard artists, albums, tracks and genres for a month, a year or
  always, with a chart. Everything is counted on your computer.
- Favorites go both ways between Kokum and your server, and your plays are reported to it. What you play while
  the server can't be reached is reported later, with the time when you played it.
- One playlist can have tracks from all your sources. Each Navidrome or Subsonic server gets its own
  version, with only its tracks, and you choose for each server how playlists sync.
- Navidrome and Subsonic can send a lower bitrate for slow connections.
- A server with a certificate of its own works, too: Kokum shows the certificate's fingerprint, and you allow it once.

### Playback

- FLAC, ALAC, MP3, AAC, Opus, Vorbis, WAV and more, without gaps between tracks
- **Autoplay**: play any track, and similar ones from all your sources follow
- Queue, shuffle, repeat, 10-second jumps, media keys and your desktop's media controls, with the album art
- Picks up where you left off: the queue, the track and the volume survive a restart
- Choose the output device; while it is unplugged, your system's default takes its place
- **Equalizer** with ten bands, presets and your own setting; it doesn't distort when you turn something up
- **Watches local folders**: new, changed and deleted files show up by themselves after a few seconds
- **Sleep timer**: after some minutes with a fade, or at the end of the track or album
- **Surround fill**: stereo music from all speakers of a 4.0, 5.1 or 7.1 set, also without an AV receiver
- ReplayGain by track or by album, for tracks that have it
- Lyrics from your files or your server; with times they scroll along, and a click on a line jumps there
- Internet radio: add a station by its address (a stream, HLS, or an M3U or PLS file) and see the song
  it announces

### Tidy artists

- A track by several artists appears under each of them, not under one long combined name.
- Different spellings of a name, such as "Ajay Atul" and "Ajay - Atul", become one artist.
- You can merge or separate names by hand, or turn both rules off. Your files and servers are never
  changed by this.

### An interface that gets out of the way

- A mini player, and a visualizer with waves or bars that moves with the music
- Tracks, albums, artists and genres as a list, a compact list or a grid
- Tracks, albums, artists and favorites sorted your way, or shuffled for when you can't decide
- Smart playlists: say what you want, such as Hindi songs from the 90s that you haven't played for a month
- Playlists and stations with your own artwork, from a right click
- An accent color that follows the album art, or any color you like
- Home sections you can expand or hide, and a tray icon that shows if Kokum plays, is paused or is muted
- Looks for updates when you ask, or once a day if you turn that on in Settings, under About, and links to
  the file for the way you installed it

![Albums as a grid](docs/albums.png)

<p align="center">
  <img src="docs/mini.png" width="300" alt="The mini player with the waves visualizer">
  &nbsp;&nbsp;
  <img src="docs/mini-bars.png" width="300" alt="The mini player with the bars visualizer">
</p>

<sub>The pictures show Kokum's built-in sample data.</sub>

## Install

Get the files from the [Releases](https://github.com/ninjakasav/Kokum-Music-Player/releases) page, or
[build them yourself](#build-from-source).

The ones for computers are for 64-bit Intel and AMD. Pick the one for your system:

| System | File | Tested on |
|---|---|---|
| Debian, Ubuntu and relatives | `.deb` | Debian 13, Ubuntu 26.04 |
| Fedora, openSUSE | `.rpm` | The current Fedora, openSUSE Tumbleweed |
| Arch Linux | `.pkg.tar.zst` | Arch Linux |
| Older systems, or without installing | `.AppImage` | Debian 12, Ubuntu 24.04, the current Fedora |
| Any system with Flatpak | `.flatpak` | Arch Linux |
| Any other Linux | `.tar.gz` | |
| Windows 10 (1809) or newer, as a preview | `-setup.exe`, or `.zip` | Only by automated tests |
| Android 8 or newer, as a preview | `-android-aarch64.apk` | A phone with Android 16, and the emulator with Android 17 |

> [!NOTE]
> The `.deb`, `.rpm` and `.tar.gz` need glibc 2.39 and **mpv 0.38**, or newer. Debian 12 and Ubuntu
> 24.04 are too old for them: use the AppImage or the Flatpak there, which bring their own mpv.

### Debian and Ubuntu

```sh
sudo apt install ./kokum_0.9.0-1_amd64.deb
```

To remove it: `sudo apt remove kokum`

### Fedora

```sh
sudo dnf install ./kokum-0.9.0-1.x86_64.rpm
```

To remove it: `sudo dnf remove kokum`

### openSUSE

```sh
sudo zypper install --allow-unsigned-rpm ./kokum-0.9.0-1.x86_64.rpm
```

To remove it: `sudo zypper remove kokum`

### Arch Linux

```sh
sudo pacman -U kokum-0.9.0-1-x86_64.pkg.tar.zst
```

To remove it: `sudo pacman -R kokum`

### AppImage

One file that runs without being installed, on systems with glibc 2.36 or newer:

```sh
chmod +x kokum-0.9.0-x86_64.AppImage
./kokum-0.9.0-x86_64.AppImage
```

It uses the same library and settings as the packages above. It adds no menu entry; tools such as
Gear Lever can do that. To remove it, delete the file.

### Flatpak

```sh
flatpak install --user ./kokum-0.9.0-x86_64.flatpak
flatpak run io.github.ninjakasav.Kokum
```

Flatpak downloads the runtime from [Flathub](https://flathub.org) if you don't have it. Kokum itself isn't
on Flathub, so install new versions the same way.

The Flatpak runs in a sandbox, so some things are different:

- It has its own library and settings, in `~/.var/app/io.github.ninjakasav.Kokum`.
- It can only read your Music folder and drives under `/media`, `/run/media` and `/mnt`. To allow
  another folder: `flatpak override --user --filesystem=/your/folder:ro io.github.ninjakasav.Kokum`

To remove it: `flatpak uninstall --user io.github.ninjakasav.Kokum`

### Other distributions

Install mpv's library (libmpv, from mpv 0.38 or newer) with your package manager, then:

```sh
tar -xzf kokum-0.9.0-linux-x86_64.tar.gz
cd kokum-0.9.0-linux-x86_64
./install.sh
```

This installs Kokum for you only, in `~/.local`. For everyone, use
`sudo PREFIX=/usr/local ./install.sh`. To remove it, run the same command with `--uninstall` at the end.

### Windows (preview)

> [!NOTE]
> Kokum for Windows is a preview: only automated tests have tried it so far, and nobody has used it on a real
> computer. Please say in the [issues](https://github.com/ninjakasav/Kokum-Music-Player/issues) how it works
> for you.

- **Installer:** open `kokum-0.9.0-windows-x86_64-setup.exe`. It installs Kokum for you only and needs no
  administrator. To update Kokum, open the newer one. To remove it, use Windows' settings, under Apps.
- **Without installing:** unpack `kokum-0.9.0-windows-x86_64.zip` and open `kokum.exe` in its folder. It uses
  the same library and settings.

The files aren't signed, so Windows warns that it doesn't know the publisher: choose **More info**, then
**Run anyway**. `SHA256SUMS` on the release's page tells if a download is intact.

Kokum draws its window with OpenGL. If it doesn't open, such as in a virtual machine, set the environment
variable `SLINT_BACKEND` to `winit-software`.

### Android (preview)

Kokum for Android comes with 0.10.0. It plays from Navidrome, Subsonic and Jellyfin, needs a 64-bit ARM
processor, which nearly every phone has, and has pages of its own, made for a phone.

1. Download `kokum-…-android-aarch64.apk` on your phone and open it.
2. Android asks whether your browser or file manager may install apps. Allow it, and go back.
3. Open Kokum and enter your server's address, user name and password.

- Google is beginning to let phones install only apps whose developers have registered with it: since
  September 2026 in Brazil, Indonesia, Singapore and Thailand, and in 2027 everywhere. Kokum isn't registered.
  Where that applies, Android's developer options have a way to install such apps, which takes a day once. From a
  computer, `adb install` works without it.
- Kokum doesn't look for updates there. Open the newer file to update; your library and settings stay.
- If your server is in your home network, Android 17 asks whether Kokum may connect to nearby devices. Kokum
  explains that first, and looks for nothing but your server.

To remove it, uninstall it as any other app. That deletes its library, settings and offline copies, too.

### Optional

- A keychain such as GNOME Keyring or KWallet, to remember the passwords of your servers
- The [Inter](https://rsms.me/inter/) typeface, which Kokum was designed with. Without it, Kokum uses
  your system's font.

### Build from source

You need:

- Rust 1.95 or newer ([rustup.rs](https://rustup.rs)) and a C compiler
- pkg-config
- libmpv from mpv 0.38 or newer, D-Bus and fontconfig, each with its headers

On Arch Linux, that is `sudo pacman -S --needed rust base-devel mpv dbus fontconfig`. Other
distributions often have the headers in separate packages that end in `-dev` or `-devel`.

```sh
git clone https://github.com/ninjakasav/Kokum-Music-Player.git
cd Kokum-Music-Player
scripts/build.sh
```

The results are in `dist/`: the archive with its installer, and the packages that your system has the
tools for (`makepkg`, `dpkg-dev` or `rpmbuild`). Install them as above.

Two more scripts download all they need and build in a container or sandbox: `scripts/appimage.sh` (needs
podman) and `scripts/flatpak.sh` (needs flatpak and flatpak-builder). For Android, run `scripts/android/mpv.sh aarch64`
and then `scripts/android/apk.sh aarch64`; both say what they need. The files for Windows are built there, by
`packaging/windows/build.sh`, which says what it needs.

## First steps

To look around first, start `kokum --demo`. It has sample data, makes no sound and saves nothing.

1. Open **Settings > Library sources**.
2. Choose a kind of source, fill in the form and add it. Kokum checks the connection first.
3. Wait for the first sync. After that, Kokum syncs when it starts and when you press **Sync**.

If a server moves or its password changes, press **Edit** at the source. That is for the same music only;
for another server, user or folder, add a new source.

Some things that are easy to miss:

- **Right-click** a track to add it to your favorites, to a playlist, or to the queue: next or last.
- **Right-click** a track, an album or a playlist and choose **Keep offline** to have a copy on this computer.
  What you add to the playlist later is copied, too. An arrow marks what is kept, faint until a track's copy is there. The space, the quality and all copies are in Settings, under Offline.
- **Ctrl + K** searches everything, on any page: artists, albums, playlists, stations and tracks. The arrow keys
  and Enter are enough.
- **Ctrl + click** and **Shift + click** select several tracks, Ctrl + A selects all of the list, and Esc ends
  it. The bar below the list, the right-click menu and dragging are then for all of them.
- **Drag** a track in a playlist or in the expanded queue to move it. The right-click menu also has
  **Move to top**, **Move up** and **Move down**.
- **Lyrics**, above the cover, shows the words of the current track in place of the page. They come from an
  `.lrc` file beside the track, from its tags, or from your server. Kokum asks no lyrics websites, because
  they would learn what you listen to. If the words come too early or too late, **+** shows them half a second
  later and **−** half a second earlier. Kokum remembers this for the track; a click on the number resets it.
  When the lyrics themselves change, it starts at zero again. **Export**, in Settings under General, saves these
  offsets [for other programs](#lyrics-offsets-for-other-programs).
- The **+** next to Playlists makes a new one, empty or with the tracks in the queue.
- **Right-click** a playlist or radio station to rename, edit or remove it, or to choose its artwork.
- **Click** the cover in the player to open its album, or an artist's name to open the artist.
- **Random order** gives a page a new order each time you turn it on. Favorites also play in that order.
- **Search** looks through the page you are on: artists on Artists, albums on Albums, and so on.
- The **arrow** at the top of the player switches to the mini player and back.
- The window can be made as narrow as 600 pixels. Below 1080 the sidebar shows only icons, with the playlists and
  radio stations behind the last one; below 910 the player becomes a bar at the bottom, and its **arrow** opens the
  whole player.
- **Click** the volume icon to mute, and again to get the volume back. Moving the slider also ends muting.
  The icon is red while muted, and Kokum reminds you if it was still muted when it started.
- The **wave button** below the play controls changes the visualizer or turns it off.

### Autoplay

An album, a playlist, an artist, a genre and your favorites play in the order you see, and then the music ends.
Anywhere else (in Tracks, on Home or in the search) the track you play is only the beginning: Kokum makes a
queue of tracks that go with it, and adds more before it ends. It looks at:

| Quality | Where it comes from |
|---|---|
| Language | The language tag, the country in the ISRC, the genre or the title's letters. Without them, the album's or the artists' other tracks. |
| Style | The genres of the artists' whole work, and the artists they work with |
| Era | The year. An older release of the same song counts more than a compilation's year. |
| Tempo, mood, loudness | Their tags, if the tracks have any |

Tracks with little information aren't left out, and wrong tags on single tracks matter little. What you
skip within 20 seconds, Autoplay no longer follows, and it avoids what you heard lately. It works on your
computer: nothing is sent anywhere, and Kokum doesn't analyze the sound.

### Smart playlists

Click the **+** next to Playlists, then **Smart playlist…**. Its rules can ask for a title, artist, album, genre,
language, year, length, play count, when a track was added or last played, your favorites, or a source. All of
them must match, or any one of them. Choose an order and, if you like, a limit.

- It is always up to date: what you play, add or favorite changes it at once.
- It stays in Kokum, because servers can't hold such rules. **Save as playlist** makes a normal playlist of the
  tracks that are in it now, and that one syncs.
- The language is the one that Autoplay finds. The year is when a song came out, and stays unknown if only a
  compilation tells it.

### Playlists and servers

Your playlists belong to Kokum. Under **Settings > Library sources**, each source has a note about what it
can't do, and each server has a choice for its playlists:

| Choice | What it does |
|---|---|
| Both ways | Changes go to the server, and the server's changes come to Kokum. A new playlist is made on every server that has tracks in it. |
| From server only | Kokum takes over the server's changes and never writes to it. |
| Off | Nothing is synced. The playlists stay as they are. |

Each server syncs by itself, so one that is offline doesn't hold up the others: it catches up with the next
sync. If you delete a playlist on a server, only that server's tracks leave the playlist in Kokum.

> [!WARNING]
> **Both ways** is the default for Navidrome and Subsonic. Removing a playlist in Kokum then deletes it on
> the server, too, for good. Kokum tells you before it does.

## Keyboard

| Key | Action |
|---|---|
| Space | Play or pause |
| Left, Right | 10 seconds back or forward |
| Ctrl + Left, Ctrl + Right | Previous or next track |
| Ctrl + K | Search everything |
| Ctrl + A | Select all tracks of the list |
| Esc | Close the search or the lyrics, or end the selection |

## Your data

- Kokum has no account, no ads and no telemetry. It connects only to the servers and radio stations you
  add, and to GitHub if you let it look for updates.
- Passwords are kept in your system's keychain, never in Kokum's files. On Android they are encrypted with a key
  from Android's keystore, which never leaves the phone.
- Kokum never changes your music files.
- Kokum remembers when you played each track. This history stays on your computer, and you can delete it
  in Settings, under General. Radio isn't in it.

| What | On Linux | On Windows |
|---|---|---|
| Library, playlists, stations and settings | `~/.local/share/kokum` | `%APPDATA%\Kokum\data` |
| Saved covers, up to 300 MB | `~/.cache/kokum` | `%LOCALAPPDATA%\Kokum\cache` |

Uninstalling keeps both folders; delete them if you don't need them. An older version of Kokum may not
open a library that a newer one has used. Before a new version changes the library, Kokum keeps a copy beside it,
such as `library.db.v8`. To go back, close Kokum, move `library.db` and any `library.db-wal` and
`library.db-shm` away, and give the copy the name `library.db`. What you did since then is not in it.

### Lyrics offsets for other programs

The export is a JSON file for programs that correct the lyrics themselves:

```json
{
  "format": "kokum-lyrics-offsets",
  "version": 1,
  "exported_at": 1798570800,
  "offsets": [
    {
      "offset_ms": 1500,
      "first_line_ms": 12340,
      "last_line_ms": 201500,
      "source": "Home server",
      "source_kind": "navidrome",
      "id": "4uLU6hMCjMI75M1A2tKUQC",
      "path": null,
      "title": "Midnight Drive",
      "artist": "Neon Coast",
      "album": "Midnight Drive EP",
      "album_artist": "Neon Coast",
      "disc": 1,
      "track": 1,
      "year": 2021,
      "duration_ms": 222000
    }
  ]
}
```

- Add `offset_ms` to every time in the lyrics. It is negative if they should begin earlier. The `[offset:]` tag
  of LRC files counts the other way around.
- `first_line_ms` and `last_line_ms` are when the first and the last line begin now, with an `[offset:]` tag
  already counted in. Leave a file alone if its times are others: it was changed since. A line can be empty.
  Both are `null` if the lyrics weren't shown since Kokum keeps these times.
- `id` is the server's own id for the track, or the path in the folder; `path` is the music file, if the source
  is a folder. `disc`, `track` and `year` can be `null`.
- Kokum forgets an offset when it next shows the changed lyrics. Until then it is still in the export.

## Platforms

| System | State |
|---|---|
| Linux | Works. Developed and used on Arch Linux with KDE Plasma on Wayland. |
| GNOME | Not tested. The tray icon needs an extension there. |
| Windows | Preview. Built, installed and tested automatically, but nobody has reported using it yet. |
| Android | Preview. Used every day on one phone with a Navidrome server, and tried in the emulator with Jellyfin. |
| macOS | Never built or tested. The code is meant to support it, but there are no packages. |

Kokum has been used with a real Navidrome library of over 14,000 tracks. On real servers, Subsonic was
only tried for signing in and part of a sync, and Jellyfin only for signing in; the rest is covered by
automated tests. Reports about either are welcome in the
[issues](https://github.com/ninjakasav/Kokum-Music-Player/issues).

## Known limits

- Network folders aren't watched: press **Sync** to see new files, or restart Kokum.
- Kokum detects surround speakers on Linux only. Elsewhere, choose the output device and the number of speakers
  yourself to use surround fill. It isn't advised for stereo speakers or headphones.
- An output device that is unplugged while music plays was tried on Linux with PipeWire and PulseAudio only.
- Jellyfin converts to at most 256 kbit/s in stereo, also for offline copies of up to 320.
- Jellyfin's dashboard doesn't show what Kokum is playing: Jellyfin would count that as another play.
- Playlists come from Jellyfin to Kokum, but not back: what you change about them stays in Kokum.

On Android:

- TalkBack can't read Kokum's pages, because Slint can't describe them to Android yet.
- Folders on the phone can't be a source. Smart playlists can't be made there, and there is no mini player and no
  visualizer.
- It is made for phones, and wasn't tried on tablets.

The full list of features and their state is in [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md).

## Development

```sh
cargo run --release             # the player, with your real library
cargo run -- --demo             # sample data, nothing is saved, no sound
cargo test --workspace          # one test also needs ffmpeg
scripts/build.sh --check        # formatting, linter, tests, then the packages
```

Quit a running Kokum before `cargo run`; otherwise it only shows the one that runs already. The demo
isn't affected.

| Crate | What it does |
|---|---|
| `kokum-core` | Provider interface and registry, the five providers, the SQLite index, syncing |
| `kokum-player` | Queue and gapless playback on libmpv |
| `kokum-app` | The Slint interface (`ui/`), the controller, artwork, keychain and media keys |
| `android/` | What only Android needs: its screen, service and permissions. A workspace of its own. |

After changing a dependency, run `scripts/notices.py`. It updates both `THIRD-PARTY-LICENSES.txt`, and says so
if a library comes without a license text.

`crates/kokum-core/tests/servers.rs` tests Kokum with a real Jellyfin and Navidrome. Those tests are only run by
hand, with servers made for it: they change play counts and playlists. The file says what they need.

GitHub checks every push, and builds all packages when something about packaging changes.

### Making a release

1. Raise `version` in `Cargo.toml`, and in the file names in this README. Run `cargo update --workspace`,
   and add the version to the Flatpak's `metainfo.xml` in `packaging/flatpak`.
2. Commit, then push a tag with the same version: `git tag -a v0.9.0 -m "Kokum 0.9.0"` and
   `git push origin main v0.9.0`.
3. GitHub builds the packages and makes a **draft** release.
4. Run `scripts/android/sign.sh v0.9.0`. It signs the app for Android with your key and adds it to the draft.
5. Write the release's notes and publish it.

The key for Android is made once, with `scripts/android/sign.sh key`. Keep copies of it in two safe places:
without it, nobody who has Kokum on a phone can ever update it.

### Adding a provider

1. Implement `LibraryProvider` (`crates/kokum-core/src/provider.rs`). `check`, `scan`, `stream` and
   `artwork` are required; favorites, playlists and playback reports are optional.
2. Describe it with a `ProviderDescriptor`: kind, name, settings fields, what it can do for playlists,
   a note about what doesn't work, and constructor.
3. List the descriptor in `crates/kokum-core/src/providers/mod.rs`, or call
   `ProviderRegistry::register` from another crate, as `crates/kokum-app/src/demo.rs` does.

The "Add source" form, password storage, syncing, search and playback then work without more code.

A scan returns `Complete` only when it saw everything: tracks that a complete scan didn't report are
removed from the index. Return `Partial` or an error otherwise.

## License

Copyright (C) 2026 ninjakasav

Kokum is free software: you can redistribute it and change it under the terms of version 3 of the
[GNU General Public License](LICENSE). It comes without any warranty.

The libraries that Kokum contains, and their licenses, are in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
