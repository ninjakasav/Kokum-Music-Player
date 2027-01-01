#!/usr/bin/env python3
"""Collects the license notices of everything that is compiled into Kokum.

    scripts/notices.py            writes THIRD-PARTY-LICENSES.txt, and android/THIRD-PARTY-LICENSES.txt
    scripts/notices.py --check    fails if one of them is out of date

Run it after changing Cargo.lock or android/Cargo.lock. It fails when a library comes without a license text: look the text
up at the library's source then, and add it to MISSING.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NOTICES = ROOT / "packaging/notices"
# The file is beside the Cargo.lock that it is for. The targets are everything the packages are for.
DESKTOP = (
    ROOT,
    "kokum-app",
    ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "x86_64-pc-windows-msvc"],
    [
        "License, version 3; see LICENSE. Libraries of your system, such as libmpv, aren't",
        "part of Kokum. Some of these are only in Kokum for Linux, or only for Windows.",
    ],
)
ANDROID = (
    ROOT / "android",
    "kokum-android",
    ["aarch64-linux-android"],
    ["License, version 3. What libmpv contains comes after this list."],
)
LICENSE_FILE = re.compile(r"^(un)?licen[sc]e|^copying|^notice|^copyright", re.I)
# Not compiled in, or not a license Kokum uses.
SKIP = re.compile(r"(^|/)(tests?|examples|benches|vendor/dbus|LICENSES)/|\.(rs|py|go|html)$")

MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""


def mit(*holders):
    return "\n".join(holders) + "\n\n" + MIT


def stored(name):
    return (NOTICES / name).read_text()


ACCESSKIT = [
    mit("Copyright (c) The AccessKit contributors:", "Matt Campbell, Arnold Loubriat, Google LLC, Leonard de Ruijter"),
    "Parts are derived from Chromium:\n\n" + stored("accesskit-chromium.txt"),
]
LOFTY = [mit("Copyright (c) 2020 Serial <69764315+Serial-ATA@users.noreply.github.com>")]
LYON = [mit("Copyright (c) 2013 Nicolas Silva")]
NDK = [mit("Copyright (c) The Rust Mobile contributors")]
SKIA = [mit("Copyright (c) 2019 LongYinan & Armin Sander", "Copyright (c) 2019 rust-skia Contributors")]
SLINT = "Copyright © SixtyFPS GmbH <info@slint.dev>"
# Libraries whose packages lack the license text. These are from their repositories.
MISSING = {
    "accesskit": ACCESSKIT,
    "accesskit_atspi_common": ACCESSKIT,
    "accesskit_consumer": ACCESSKIT,
    "accesskit_unix": ACCESSKIT,
    "accesskit_windows": ACCESSKIT,
    # Under the Apache License 2.0 only, which is in the file already.
    "accesskit_winit": ACCESSKIT[1:],
    "clipboard-win": [stored("BSL-1.0.txt")],
    "const-field-offset": [mit(SLINT)],
    "vtable": [mit(SLINT)],
    "lofty": LOFTY,
    "ogg_pager": LOFTY,
    "lyon_algorithms": LYON,
    "lyon_extra": LYON,
    "lyon_geom": LYON,
    "lyon_path": LYON,
    "jni": [mit("Copyright (c) 2016 Prevoty, Inc. and jni-rs contributors")],
    "ndk": NDK,
    "ndk-context": [mit("Copyright (c) The Rust Windowing contributors")],
    "ndk-sys": NDK,
    "skia-bindings": [*SKIA, stored("skia.txt")],
    "skia-safe": SKIA,
    "rspolib": [mit("Copyright (c) 2023-2025 Álvaro Mondéjar Rubio")],
    "taffy": [mit("Copyright (c) 2018 Visly Inc.", "Copyright (c) 2026 Taffy Authors")],
}
# Parts that aren't libraries of their own.
EXTRA = {
    "Rust's standard library": (
        "MIT OR Apache-2.0",
        [mit("Copyright (c) The Rust Project Contributors")],
    ),
    "SQLite (in libsqlite3-sys)": (
        "public domain",
        ["The author disclaims copyright to this source code. See https://sqlite.org/copyright.html"],
    ),
    "Cantarell typeface (in sctk-adwaita)": (
        "OFL-1.1",
        [
            "Copyright (c) 2009-2011, Understanding Limited (dave@understandinglimited.com),\n"
            "Copyright (c) 2010-2011, Jakub Steiner (jimmac@gmail.com).\n\n" + stored("OFL-1.1.txt")
        ],
    ),
}


def cargo(folder, *args):
    return subprocess.run(["cargo", *args, "--locked"], cwd=folder, check=True, capture_output=True, text=True).stdout


def linked(folder, program, targets):
    """The name and version of every library in the program, without build tools and macros."""
    found = set()
    for target in targets:
        tree = cargo(folder, "tree", "-p", program, "-e", "normal,no-proc-macro", "--target", target, "--prefix", "none")
        found |= {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    return sorted((name, version.lstrip("v")) for name, version in found if not name.startswith("kokum-"))


def texts(folder):
    paths = (p for p in sorted(folder.rglob("*")) if LICENSE_FILE.match(p.name) and p.is_file())
    return [p.read_text(errors="replace") for p in paths if not SKIP.search(str(p.relative_to(folder)))]


def tidy(text):
    return "\n".join(line.rstrip() for line in text.replace("\r", "").replace("\f", "").strip().splitlines())


def build(folder, program, targets, about):
    metadata = json.loads(cargo(folder, "metadata", "--format-version", "1"))
    packages = {(p["name"], p["version"]): p for p in metadata["packages"]}
    parts, without = [], []
    for name, version in linked(folder, program, targets):
        package = packages[name, version]
        found = texts(Path(package["manifest_path"]).parent)
        license = package["license"] or "see the text"
        if "LicenseRef-Slint" in license:
            # Of the three on offer, the one that Kokum is under itself.
            license, found = "GPL-3.0-only, see Kokum's LICENSE", found or [SLINT]
        found = found or MISSING.get(name, [])
        if not found:
            without.append(f"{name} {version} ({license}) {package['repository']}")
        parts.append((f"{name} {version}", license, found))
    if without:
        sys.exit("No license text for:\n  " + "\n  ".join(without))
    names = [name for name, _, _ in parts]
    for name, (license, found) in EXTRA.items():
        library = re.search(r"\(in (.*)\)", name)
        if not library or any(part.startswith(library[1] + " ") for part in names):
            parts.append((name, license, found))

    # Most of the texts are the same: each is written once, with everything it applies to.
    users, shown = {}, {}
    for part, _, found in parts:
        for text in map(tidy, found):
            key = " ".join(text.split())
            shown.setdefault(key, text)
            names = users.setdefault(key, [])
            if part not in names:
                names.append(part)
    if not any("apache license version 2.0" in key.lower() for key in shown):
        sys.exit("The text of the Apache License is missing")

    line = "=" * 80
    out = [
        "Kokum contains the software below. Kokum itself is under the GNU General Public",
        *about,
        "The source code of each library is at https://crates.io/crates/NAME.",
        "This file is made by scripts/notices.py.",
        "",
        *(f"  {part}: {license}" for part, license, _ in parts),
    ]
    for key, names in users.items():
        out += ["", line, "", *names, "", line, "", shown[key]]
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    if sys.argv[1:] not in ([], ["--check"]):
        sys.exit(__doc__.strip())
    for kind in (DESKTOP, ANDROID):
        text, output = build(*kind), kind[0] / "THIRD-PARTY-LICENSES.txt"
        if not sys.argv[1:]:
            output.write_text(text)
        elif not output.exists() or output.read_text() != text:
            sys.exit(f"{output.relative_to(ROOT)} is out of date: run scripts/notices.py")
