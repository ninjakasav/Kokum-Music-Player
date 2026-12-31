#!/usr/bin/env python3
"""A stand-in for a Subsonic server, to try the Android app with: 14,700 made-up tracks with covers.

server.py FOLDER [PORT]. User "trial", password "trial". Its music and covers are made in the folder, with
ffmpeg and ImageMagick. The emulator reaches it at http://10.0.2.2:PORT."""

import hashlib
import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

COUNT, PER_ALBUM, COVERS = 14_700, 12, 48
WORDS = "River Monsoon Lantern Harbor Velvet Echo Mango Orbit Paper Saffron Winter Copper Garden Signal".split()
TYPES = {"flac": "audio/flac", "mp3": "audio/mpeg", "opus": "audio/ogg", "ogg": "audio/ogg", "m4a": "audio/mp4"}
FORMATS = list(TYPES)


def run(*command):
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)


def make(folder):
    """One tone in five formats, one tone cut into four files without a gap, and the covers."""
    folder.mkdir(parents=True, exist_ok=True)
    if (folder / "done").exists():
        return
    tone = ["ffmpeg", "-y", "-v", "error", "-f", "lavfi", "-i"]
    jobs = [[*tone, f"sine=frequency={330 + 55 * i}:duration=20:sample_rate=44100", "-ac", "2", folder / f"tone.{f}"]
            for i, f in enumerate(FORMATS)]
    # 440 Hz goes through whole periods in 5 seconds.
    jobs += [[*tone, "sine=frequency=440:duration=20:sample_rate=48000", "-af",
              f"atrim=start={5 * i}:duration=5,asetpts=PTS-STARTPTS", "-ac", "2", folder / f"part{i}.flac"]
             for i in range(4)]
    jobs += [["magick", "-seed", str(i), "-size", "600x600", "plasma:", "-modulate", "100,140", "-quality", "90",
              folder / f"cover{i}.jpg"] for i in range(COVERS)]
    with ThreadPoolExecutor(8) as pool:
        list(pool.map(lambda job: run(*map(str, job)), jobs))
    (folder / "done").touch()


def song(i):
    album = i // PER_ALBUM
    if album == 0 and i < 4:
        kind, title, length = "flac", f"Gapless Part {i + 1}", 5
    else:
        kind = FORMATS[i % len(FORMATS)]
        title, length = f"{WORDS[i % len(WORDS)]} {WORDS[i // 14 % len(WORDS)]} {i + 1} ({kind})", 20
    artist = f"Artist {album // 3 + 1}"
    return {"id": f"t{i}", "title": title, "artist": artist, "displayAlbumArtist": artist, "track": i % PER_ALBUM + 1,
            "album": f"{WORDS[album % len(WORDS)]} Album {album + 1}", "duration": length, "coverArt": f"a{album}",
            "genre": "Test", "year": 1970 + album % 56, "created": "2026-12-30T12:00:00Z"}


class Server(ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        # A player that skips closes its connection.
        if not isinstance(sys.exception(), ConnectionError):
            super().handle_error(request, client_address)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    folder = Path()

    def do_GET(self):
        url = urlsplit(self.path)
        ask = {k: v[0] for k, v in parse_qs(url.query).items()}
        method = url.path.removeprefix("/rest/").removesuffix(".view")
        if method != "getCoverArt":
            print(method, ask.get("id", ""), ask.get("maxBitRate", ""), self.headers.get("Range", ""), flush=True)
        token = hashlib.md5(("trial" + ask.get("s", "")).encode()).hexdigest()
        if (ask.get("u"), ask.get("t")) != ("trial", token):
            self.answer({"error": {"code": 40, "message": "Wrong username or password"}}, "failed")
        elif method == "search3":
            first = int(ask["songOffset"])
            songs = [song(i) for i in range(first, min(first + int(ask["songCount"]), COUNT))]
            self.answer({"searchResult3": {"song": songs}})
        elif method == "stream":
            i = int(ask["id"][1:])
            name = f"part{i}.flac" if i < 4 else f"tone.{FORMATS[i % len(FORMATS)]}"
            self.file(self.folder / name, TYPES[name.rsplit(".")[-1]])
        elif method == "getCoverArt":
            self.file(self.folder / f"cover{int(ask['id'][1:]) % COVERS}.jpg", "image/jpeg")
        elif method == "getPlaylists":
            self.answer({"playlists": {"playlist": []}})
        else:
            self.answer({})

    def answer(self, content, status="ok"):
        body = json.dumps({"subsonic-response": {"status": status, "version": "1.16.1", **content}}).encode()
        self.send(200, body, "application/json")

    def file(self, path, kind):
        data = path.read_bytes()
        wanted = self.headers.get("Range", "")
        if not wanted.startswith("bytes="):
            return self.send(200, data, kind)
        first, last = wanted[6:].split("-")
        first, last = int(first), int(last or len(data) - 1)
        self.send(206, data[first:last + 1], kind, f"bytes {first}-{last}/{len(data)}")

    def send(self, code, body, kind, part=None):
        try:
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Accept-Ranges", "bytes")
            if part:
                self.send_header("Content-Range", part)
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            self.close_connection = True

    def log_message(self, *_):
        pass


if __name__ == "__main__":
    Handler.folder = Path(sys.argv[1])
    make(Handler.folder)
    port = int(sys.argv[2]) if len(sys.argv) > 2 else 4599
    print("ready", flush=True)
    Server(("127.0.0.1", port), Handler).serve_forever()
