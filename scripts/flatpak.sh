#!/usr/bin/env bash
# Builds the Flatpak and puts it into dist/. Needs flatpak, Python, and flatpak-builder or its
# Flatpak (org.flatpak.Builder), which also gets this script's options. Downloads what is missing:
# the runtime, Rust, and all sources.
set -euo pipefail
cd "$(dirname "$0")/.."

id=io.github.ninjakasav.Kokum
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
machine=$(uname -m)
if command -v flatpak-builder >/dev/null; then
    builder=(flatpak-builder)
elif flatpak info org.flatpak.Builder >/dev/null 2>&1; then
    builder=(flatpak run org.flatpak.Builder)
else
    echo "Missing: flatpak-builder" >&2
    exit 1
fi

scripts/flatpak-sources.py
mkdir -p dist target/flatpak
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
"${builder[@]}" --user --install-deps-from=flathub --force-clean --disable-updates --default-branch=stable \
    --state-dir=target/flatpak/state --repo=target/flatpak/repo "$@" \
    target/flatpak/app "packaging/flatpak/$id.yml"
flatpak build-bundle target/flatpak/repo "dist/kokum-$version-$machine.flatpak" "$id" stable \
    --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo

echo
du -h "dist/kokum-$version-$machine.flatpak"
