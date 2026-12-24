#!/usr/bin/env python3
"""Lists the libraries in Cargo.lock for flatpak-builder, whose builds have no network access.

    scripts/flatpak-sources.py    writes packaging/flatpak/cargo-sources.json
"""

import json
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
CONFIG = """[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "cargo/vendor"
"""

sources = []
for package in tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]:
    if "source" not in package:
        continue
    name, version, checksum = package["name"], package["version"], package.get("checksum")
    if package["source"] != CRATES_IO:
        sys.exit(f"{name} {version} isn't from crates.io: {package['source']}")
    folder = f"cargo/vendor/{name}-{version}"
    sources += [
        {
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
            "sha256": checksum,
            "dest": folder,
        },
        {
            "type": "inline",
            "contents": json.dumps({"package": checksum, "files": {}}),
            "dest": folder,
            "dest-filename": ".cargo-checksum.json",
        },
    ]
sources.append({"type": "inline", "contents": CONFIG, "dest": "cargo", "dest-filename": "config.toml"})
(ROOT / "packaging/flatpak/cargo-sources.json").write_text(json.dumps(sources, indent=1) + "\n")
