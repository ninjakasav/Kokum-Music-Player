# Kokum

A lightweight desktop music player with a pluggable library: local folders, network folders,
Navidrome, Subsonic and Jellyfin, all in one index. Rust, [Slint](https://slint.dev) and libmpv.

- [Requirements and status](docs/REQUIREMENTS.md)
- Design: `Music Player.figcraft` ("Aurora Player")

## Run

Needs Rust 1.92, libmpv 0.38 or newer with its headers, and on Linux the D-Bus and fontconfig headers.

```sh
cargo run --release             # the player
cargo run -- --demo             # sample data, nothing is saved, no sound
cargo test --workspace          # the format test also needs ffmpeg
```

The interface uses the Inter typeface when it is installed, else the system's default.

## Build packages

```sh
scripts/build.sh                # into dist/: an archive with an installer, and an Arch package
scripts/build.sh --check        # the same, after the linter and all tests
```

Install the Arch package with `sudo pacman -U dist/kokum-*.pkg.tar.zst`, or unpack the archive and run
`./install.sh` (for you only; `./install.sh --uninstall` removes it). A build runs on distributions
whose glibc is at least as new as the one it was built with. Windows and macOS have no script yet.

## Layout

| Crate | What it does |
|---|---|
| `kokum-core` | Provider interface and registry, the five providers, the SQLite index, syncing |
| `kokum-player` | Queue and gapless playback on libmpv |
| `kokum-app` | The Slint interface (`ui/`), the controller, artwork, keychain and media keys |

## Adding a provider

1. Implement `LibraryProvider` (`crates/kokum-core/src/provider.rs`). `check`, `scan`, `stream` and
   `artwork` are required; favorites, playlists and playback reports are optional capabilities.
2. Describe it with a `ProviderDescriptor`: kind, name, settings fields and constructor.
3. List the descriptor in `crates/kokum-core/src/providers/mod.rs`, or call
   `ProviderRegistry::register` from another crate, as `crates/kokum-app/src/demo.rs` does.

The "Add source" form, password storage, syncing, search and playback then work without more code.

A scan returns `Complete` only when it saw everything: tracks that a complete scan didn't report are
removed from the index. Return `Partial` or an error otherwise.

## License

Copyright (C) 2026 ninjakasav

Kokum is free software: you can redistribute it and change it under the terms of version 3 of the
[GNU General Public License](LICENSE). It comes without any warranty.
