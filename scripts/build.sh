#!/usr/bin/env bash
# Builds Kokum for this computer's kind of Linux and puts the packages into dist/.
#
#   scripts/build.sh            the archive, and the Arch package where makepkg exists
#   scripts/build.sh archive    only the archive: the program with an installer
#   scripts/build.sh arch       only the Arch package
#   scripts/build.sh --check …  first runs the formatter's check, the linter and all tests,
#                               and checks that THIRD-PARTY-LICENSES.txt is current (needs Python)
set -euo pipefail
cd "$(dirname "$0")/.."

check= what=
for arg in "$@"; do
    case $arg in
    --check) check=1 ;;
    archive | arch) what=$arg ;;
    *)
        sed -n '2,9s/^# \{0,1\}//p' "$0" >&2
        exit 2
        ;;
    esac
done
[[ $(uname -s) == Linux ]] || { echo "This script builds for Linux only." >&2; exit 1; }
if [[ $what == arch ]] && ! command -v makepkg >/dev/null; then
    echo "The Arch package needs makepkg." >&2
    exit 1
fi

need() { pkg-config --atleast-version="$2" "$1" || { echo "Missing: $3" >&2; exit 1; }; }
command -v cargo >/dev/null || { echo "Missing: Rust (https://rustup.rs)" >&2; exit 1; }
command -v pkg-config >/dev/null || { echo "Missing: pkg-config" >&2; exit 1; }
# The version of libmpv's interface that came with mpv 0.38.
need mpv 2.3 "libmpv from mpv 0.38 or newer, with its headers"
need dbus-1 1.6 "the D-Bus headers"
need fontconfig 2.12 "the fontconfig headers"

if [[ $check ]]; then
    cargo fmt --check
    scripts/notices.py --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo test --locked --workspace
fi

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
machine=$(uname -m)
# The same sources give the same archive.
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct 2>/dev/null || date +%s)
export SOURCE_DATE_EPOCH

# Its own folder, because these flags would make every `cargo run` build anew. They keep this
# computer's folder names out of the program.
export CARGO_TARGET_DIR=$PWD/target/package
cargo_home=${CARGO_HOME:-$HOME/.cargo}
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/home"$'\x1f'"--remap-path-prefix=$cargo_home=/cargo"$'\x1f'"--remap-path-prefix=$PWD=/kokum"
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$cargo_home=/cargo"
cargo build --release --locked --package kokum-app

name=kokum-$version-linux-$machine
files=$CARGO_TARGET_DIR/$name
rm -rf "$files"
mkdir -p "$files" dist
install -m755 "$CARGO_TARGET_DIR/release/kokum" packaging/install.sh "$files"
install -m644 packaging/kokum.svg packaging/kokum.desktop README.md LICENSE THIRD-PARTY-LICENSES.txt "$files"

if [[ $what != arch ]]; then
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" \
        -C "$CARGO_TARGET_DIR" -c "$name" | gzip -9n >"dist/$name.tar.gz"
fi
if [[ $what == arch ]] || { [[ -z $what ]] && command -v makepkg >/dev/null; }; then
    # Elsewhere, because the package records the folder it was made in.
    work=$(mktemp -d /tmp/kokum-package.XXXXXX)
    trap 'rm -rf "$work"' EXIT
    cp packaging/arch/PKGBUILD "$work"
    # makepkg writes every program on this computer into the package; that is nobody's business.
    cat >"$work/pacman" <<'EOF'
#!/bin/sh
[ "$1" = -Qi ] || exec pacman "$@"
EOF
    chmod +x "$work/pacman"
    (
        export KOKUM_VERSION=$version KOKUM_FILES=$files
        export PACMAN=$work/pacman
        export PKGDEST=$PWD/dist BUILDDIR=$work PKGEXT=.pkg.tar.zst
        cd "$work"
        makepkg --force --clean --noconfirm
    )
fi

echo
echo "Built Kokum $version:"
(cd dist && sha256sum "kokum-$version"* | tee SHA256SUMS && du -h "kokum-$version"*)
