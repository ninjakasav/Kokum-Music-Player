# Kokum requirements

A lightweight, fast, cross-platform desktop music player. The visual design is
`Music Player.figcraft` ("Aurora Player"). Stack: Rust core, Slint UI, libmpv playback.

Status: **done** = in the code and covered by a test or a run, **partial** = see the note, **todo** = not started.

## 1. Pluggable music library

The library is a set of **sources**. Each source is one configured instance of a **provider**.

| ID | Requirement | Status |
|---|---|---|
| L1 | Every provider implements one interface (`LibraryProvider`). Nothing outside a provider's own module may depend on which kind it is. | done |
| L2 | A provider registers a descriptor: kind, name, description, settings fields and constructor. The "Add source" form is generated from it, so a new provider needs no UI work. | done |
| L3 | Any number of sources can be active at once, including several of the same kind. | done |
| L4 | All sources feed one SQLite index. Browsing and search work across sources, and keep working while a source is offline. | done |
| L5 | A sync that fails or is incomplete never removes tracks from the index. | done |
| L6 | Optional features (favorites, playlists, playback reports) are declared by the provider. Favorites fall back to local storage. | done |
| L7 | Secrets go to the operating system's keychain, never to the database, logs or error messages. | done |
| L8 | Providers are compiled in. Loading third-party providers at run time (WASM or a subprocess) can come later behind the same interface. | todo |

### Providers

| Kind | Provider | Notes | Status |
|---|---|---|---|
| `local-folder` | Local folder | Reads tags; rescans only re-read changed files. A folder without any music left, such as a mount point without its drive, means "offline". | done |
| `network-folder` | Network folder | An SMB/NFS/WebDAV share **mounted by the OS** (a mount point or UNC path). An empty or missing mount means "offline", not "everything was deleted". | done |
| `navidrome` | Navidrome | Subsonic API; fetches the whole library in pages through `search3`. | done |
| `subsonic` | Subsonic | Any Subsonic-compatible server (Gonic, Airsonic, ...); walks the album list. | done |
| `jellyfin` | Jellyfin | Own REST API; user name and password sign-in. | done |

Tested with real servers: Navidrome (sign-in, a sync of 14,378 tracks, and playback), Subsonic (sign-in, and part of a
sync) and Jellyfin (sign-in only: that server had no music). Everything else about them is tested with mocks.

| ID | Later | Status |
|---|---|---|
| L9 | Watch local folders for changes (today: sync at start-up and on demand). | todo |
| L10 | Connect to SMB shares directly, without an OS mount. | todo |
| L11 | Edit a source's settings in place (today: remove and add again). | todo |
| L12 | Keep artwork on disk (up to 300 MB), so that covers show at once, also while a server is offline. | done |
| L13 | Favorites and play counts follow the server both ways. Favorites are fetched every minute, play counts with each sync. | done; tried with a real Navidrome server |
| L14 | Artists are single: a track or album by several appears under each of them. Lists from the server or the tags are used where there are any. Commas, slashes and "&" only separate names when the rest of the library supports it, so AC/DC stays whole. Can be turned off. | done |
| L15 | Spellings of one name (case, accents, spaces, dots, hyphens, "&"/"and") are one artist. Can be turned off. Other names are merged or kept separate by hand; that is remembered and can be undone. Files and servers are never changed. | done |
| L16 | Playlists are kept in Kokum and can have tracks of any source. Each source has a version of its own with only its tracks. | done |
| L17 | Playlists sync for each source on its own: both ways, only from the server, or not at all. Changes on both sides are merged; one server's failure doesn't affect the others. Tracks that the library misses for a while are never taken out of a playlist. | done; making and filling one tried on a real Navidrome, the rest with mock servers |
| L18 | Providers report tempo, mood, language, ISRC, loudness, all genres and the first release, where they have them. No feature needs them. | done |
| L19 | A history of when each track was played, for statistics. It stays on the computer and can be deleted in Settings. Radio isn't in it. | done |
| L20 | Tracks, albums and playlists can be kept offline: Kokum copies them to this computer, one at a time, and goes on after a restart or a failure. The original by default, or up to 320, 192 or 128 kbit/s. Copies need at most 20 GB unless the user chooses otherwise; what was marked last waits. A track that is added to such an album or playlist is copied, too, and one that leaves loses its copy unless something else keeps it. Changed files are copied again. Half-finished files never count, and removing a source deletes its copies. Local folders need no copies. | done; tested with a real Jellyfin and Navidrome, a mock server and a network folder |
| L21 | Servers hear of every play, with its time. What one misses, because it is offline or refuses it, is told with the next play or sync, oldest first; a track that it no longer has is given up. Deleting the history also forgets the plays that a server hasn't heard of. | done; tested with a real Jellyfin and Navidrome |

## 2. Playback

| ID | Requirement | Status |
|---|---|---|
| P1 | Common formats: FLAC, ALAC, MP3, AAC, Opus, Vorbis, WAV (through libmpv). | done |
| P2 | Gapless playback: the next track is always preloaded. | done |
| P3 | ReplayGain by track, by album or off, from the stream or else from the library. The library's value only makes tracks quieter, as their peak isn't known. Settings shows how many tracks have one. | done; levels measured |
| P4 | Queue, shuffle, repeat off/all/one, seek, ±10 s, volume. A click on the volume icon mutes and unmutes; moving the slider unmutes. The icon is red while muted, and a message with "Unmute" says so after a start until ten seconds have played. | done |
| P5 | A track that fails is skipped; a queue where everything fails stops. | done |
| P6 | Media keys and system media controls. | done on Linux; on Windows only tried by automated tests; not tried on macOS |
| P7 | The output device can be chosen. While it isn't there, the music goes to the system's default, and returns when it is back. | done; tried with PipeWire and PulseAudio, not on Windows and macOS |
| P8 | Internet radio: stations are added by address (a stream, HLS, or an M3U/PLS file). They play live, without seeking, show the song they announce, and never count as plays. | done; tried with a local test station |
| P9 | The queue, the track and the place in it, volume, muting, shuffle and repeat are the same after a restart. Kokum starts paused, and opens nothing until play is pressed. | done |
| P10 | Surround fill plays stereo music from all speakers of a 4.0, 5.1 or 7.1 set: rear and side repeat the front of their side, the center gets half of each. Off by default and set for each output, with the level of the added speakers and bass for the subwoofer. Automatic takes the layout that the system reports, does nothing on stereo, and asks before it fills a virtual output. Music in surround stays as it is. When the music moves to other speakers, the fill ends first, or within the moment that the system needs. Settings says that it isn't advised for stereo setups. | done; measured with pretend outputs on PipeWire, and heard on a real 5.1 set; detection on Linux only |
| P11 | An equalizer with ten bands from 31 Hz to 16 kHz, ±12 dB, with presets, the user's own setting and a switch to compare. Boosts lower the whole by as much as the bands reach together, so that nothing is distorted. Sliders are heard while they move, without clicks. | done; measured |
| P12 | A sleep timer: 15, 30, 45 or 60 minutes with a fade over the last ten seconds, or the end of the track or album. The next track then waits at its beginning. The volume on the screen stays, and the timer isn't kept over a restart. | done; measured |

## 3. Interface

| ID | Requirement | Status |
|---|---|---|
| U1 | Full window (1440x900) and mini player (359x513) per the design, frameless. | done |
| U2 | Home: queue, recently played, most played, recently added, similar, random. | done |
| U3 | Tracks, albums, artists, genres, favorites, playlists and search, in virtualised lists. | done |
| U4 | Settings page with tabs: general, appearance, artists, library sources (add, edit, sync, remove, status), and about (version, license, links). Not in the design file; follows its style. | done |
| U5 | Backdrop from the current cover, blurred once per track rather than live. | done |
| U6 | Visualizer behind the player: waves, bars or off, in the cover's colors and in time with the sound. Remembered. Costs nothing while paused or off. | done, tried on Linux; on Windows only by automated tests |
| U7 | Lists show as a list, a compact list or a grid; remembered separately for tracks and for albums, artists and genres. | done |
| U8 | Every Home section, the queue included, expands to fill the page. | done |
| U9 | Collapsible sidebar lists: playlists, radio stations and recent albums. Remembered. | done |
| U10 | Accent color: automatic (the default), presets or any hex value. Automatic takes the color of the current cover that stands out most from the window, and browns only if there is hardly anything else; without a cover or colors it is violet. Text and icons are lightened or darkened as needed to stay readable. | done |
| U11 | Closing the window quits, minimizes, or keeps Kokum in the tray; it starts in a window, minimized, or in the tray. Without a tray it minimizes instead. When the session ends it always quits, so it never holds up a logout. | done, tried on KDE |
| U12 | Tray icon, which shows whether Kokum plays, is paused or stopped, or is muted: a click shows or hides the window; the menu has the song, play/pause, next, previous, settings and quit. | done, tried on KDE; GNOME needs an extension; not tried on Windows and macOS |
| U13 | Starting Kokum again shows the running one. | done on Linux; on Windows only tried by automated tests |
| U14 | An artist's page has the tracks that credit the artist, and the albums they are credited or appear on. | done |
| U15 | Search looks through the current page: artists, albums, genres, favorites, a playlist, or one artist's tracks or albums. Elsewhere it searches all tracks. Spelling differences as in L15 don't matter for names. | done |
| U16 | Each Home section can be hidden. With all of them hidden, the queue fills the page. Remembered. | done |
| U17 | In lists of tracks, each artist and the album are links to their pages. So are the cover (album) and the artists in Now Playing; from the mini player they open the full window. | done |
| U18 | Playlists and radio stations have a menu on the right mouse button: rename or edit, choose or remove artwork, remove. Artwork stays in Kokum. What was removed only in Kokum can be brought back in the settings. | done; file dialog tried on KDE |
| U19 | Tracks have a menu on the right mouse button, in every list: favorite, play next, play last, add to a new or existing playlist, and remove from the open playlist. | done |
| U20 | A new playlist can be made at any time, empty, with the queue, or with one track. | done |
| U21 | Library sources shows for each source how its playlists sync, the result of the last playlist sync, and a note about its limits. | done |
| U22 | Albums, playlists, artists, genres and favorites play in their own order, then end. A track played from any other list begins a queue made by Autoplay, which goes on: tracks of the same language, style and era, and of the same tempo and mood where tags tell. The user's own additions come first. | done |
| U23 | Tracks, favorites, albums and artists can be sorted from a menu that shows the direction of each choice; choosing the same again turns it around. Shuffle gives them a new random order with every click, until a sorting is chosen. Each page has its own, until Kokum restarts. A search in Tracks has the best matches first, unless another sorting than by title is chosen. | done |
| U24 | Tracks in a playlist and in the queue can be put in another order, by dragging or from the menu. Servers get a playlist's new order 2 seconds after the last move, and it survives tracks being added or removed there meanwhile. | done; tried with made-up pointer events and mock servers |
| U25 | A source's address, user, password, folder and name can be changed. Nothing is saved unless it works, and unless some of the source's tracks and playlists are there: with other music, the next sync would remove what Kokum knows. The saved password never reaches the window. | done; tried with mock servers and local folders |
| U26 | Lyrics of the current track in place of the page: from an `.lrc` file, tags, or the server, never from a website. With times, the current line is marked and stays in the middle, and a click on a line jumps to it. If the times are off, − and + shift them by half a second for this track, which is remembered until the lyrics change: the times of the first and the last line tell. Settings exports these offsets as JSON for other programs. | done; tested with files and a real Jellyfin and Navidrome |
| U27 | Several tracks can be selected with Ctrl, Shift, Ctrl + A or the menu, in every list of tracks and every view: play next or last, add to a playlist, favorite, remove and move. A plain click still plays. | done; tried with sample data and mock servers |
| U28 | Ctrl + K opens one search over any page: up to 5 artists, albums, playlists and stations, and 10 tracks. What starts with the text comes first, then words that do, then the rest; the kind with the best match is on top. Usable with the keyboard alone, in under 50 ms with 15,000 tracks. | done; measured at 10 to 21 ms with 14,630 tracks |
| U29 | Smart playlists are made of rules (text, language, year, length, plays, dates, favorites, source), of which all or any must match, with an order and an optional limit. They are up to date after every play, favorite and sync, play in their own order and then end, and stay in Kokum; "Save as playlist" makes a normal one. Rules of a newer version are kept. In under 200 ms with 15,000 tracks. | done; measured at 32 to 73 ms with 14,630 tracks |
| U30 | Before a new version changes the library's tables, a copy of it is kept beside it. | done |
| U31 | Local folders are watched: once nothing has changed for five seconds (after a minute at the latest), Kokum syncs them by itself. A drive that comes back is noticed within half a minute. If the system can't watch a folder, its source says so. Network folders aren't watched. | done; measured |
| U32 | An arrow marks what is kept offline. When a source can't be reached, one message says so and its tracks without a copy are grey; lists play the others. Kokum looks for the source every half minute, and syncs it when it is back. | done; tested by taking a folder away while Kokum runs |
| U33 | A page shows what was heard in a month, a year or always: plays, hours, different tracks and artists, a chart by day, month or year, and the ten most heard artists, albums, tracks and genres, which open or play with a click. Days begin at midnight in the computer's time zone. A track by several artists counts for each of them. "Always" also counts the plays that servers report from before; the page says since when the chart counts, and how many plays are of tracks that are gone. | done; tried with sample data and a copy of a real library |
| U34 | The full window adapts to its width, down to 600 px: below 1080 the sidebar shows only icons and its lists open beside them; below 910 the player is a bar at the bottom, which opens as a page. Settings scroll when the window is too low for them. | done; tried with sample data |

## 4. Quality

- Light: no web view, no async runtime, no background polling while idle.
- Linux, Windows and macOS. Linux is in use; Windows is built, packaged and tested automatically, but not yet tried by a person; macOS was never built.
- Network and disk work never runs on the UI thread.
