#!/usr/bin/env bash
# Builds Kokum for this computer's kind of Linux and puts the packages into dist/.
#
#   scripts/build.sh            everything that this computer has the tools for
#   scripts/build.sh KIND …     only these: archive (the program with an installer), arch, deb, rpm
#   scripts/build.sh --check …  first runs the formatter's check, the linter and all tests,
#                               and checks that THIRD-PARTY-LICENSES.txt is current (needs Python)
#
# The packages need makepkg (arch), dpkg-dev (deb, on Debian or Ubuntu) and rpmbuild (rpm).
set -euo pipefail
cd "$(dirname "$0")/.."

check='' kinds=()
for arg in "$@"; do
    case $arg in
    --check) check=1 ;;
    archive | arch | deb | rpm) kinds+=("$arg") ;;
    *)
        sed -n '2,10s/^# \{0,1\}//p' "$0" >&2
        exit 2
        ;;
    esac
done
[[ $(uname -s) == Linux ]] || { echo "This script builds for Linux only." >&2; exit 1; }

declare -A tools=([archive]=tar [arch]=makepkg [deb]=dpkg-shlibdeps [rpm]=rpmbuild)
if [[ ${#kinds[@]} == 0 ]]; then
    for kind in archive arch deb rpm; do
        if command -v "${tools[$kind]}" >/dev/null; then kinds+=("$kind"); fi
    done
fi
for kind in "${kinds[@]}"; do
    command -v "${tools[$kind]}" >/dev/null || { echo "Missing: ${tools[$kind]}, for $kind" >&2; exit 1; }
done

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
# Also the folders of older versions.
rm -rf "$CARGO_TARGET_DIR"/kokum-*-linux-"$machine"
mkdir -p "$files" dist
install -m755 "$CARGO_TARGET_DIR/release/kokum" packaging/install.sh "$files"
install -m644 packaging/kokum.svg packaging/kokum.desktop README.md LICENSE THIRD-PARTY-LICENSES.txt "$files"

# Elsewhere, because packages record the folder they were made in.
work=$(mktemp -d /tmp/kokum-package.XXXXXX)
trap 'rm -rf "$work"' EXIT

archive() {
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" \
        -C "$CARGO_TARGET_DIR" -c "$name" | gzip -9n >"dist/$name.tar.gz"
}

arch() {
    cp packaging/arch/PKGBUILD "$work"
    # makepkg writes every program on this computer into the package; that is nobody's business.
    cat >"$work/pacman" <<'EOF'
#!/bin/sh
[ "$1" = -Qi ] || exec pacman "$@"
EOF
    chmod +x "$work/pacman"
    (
        export KOKUM_VERSION=$version KOKUM_FILES=$files PACMAN=$work/pacman
        export PKGDEST=$PWD/dist BUILDDIR=$work PKGEXT=.pkg.tar.zst
        cd "$work"
        makepkg --force --clean --noconfirm
    )
}

deb() {
    local root=$work/deb libraries architecture
    architecture=$(dpkg --print-architecture)
    DESTDIR=$root PREFIX=/usr "$files/install.sh"
    install -Dm644 packaging/deb/copyright "$root/usr/share/doc/kokum/copyright"
    # It wants a source package around it, however empty.
    mkdir -p "$work/source/debian"
    echo "Source: kokum" >"$work/source/debian/control"
    libraries=$(cd "$work/source" && dpkg-shlibdeps -O "$root/usr/bin/kokum" | sed -n 's/^shlibs:Depends=//p')
    [[ $libraries == *libmpv2* ]] || { echo "libmpv is missing among: $libraries" >&2; exit 1; }
    # Older ones have the same functions, but not all commands that Kokum uses.
    libraries=$(sed -E 's/libmpv2( \([^)]*\))?/libmpv2 (>= 0.38)/' <<<"$libraries")
    mkdir "$root/DEBIAN"
    sed -e "s/@VERSION@/$version/; s/@ARCH@/$architecture/; s/@LIBRARIES@/$libraries/" \
        -e "s/@SIZE@/$(du -sk --exclude=DEBIAN "$root" | cut -f1)/" \
        packaging/deb/control >"$root/DEBIAN/control"
    find "$root" -newermt "@$SOURCE_DATE_EPOCH" -exec touch -hd "@$SOURCE_DATE_EPOCH" {} +
    dpkg-deb --root-owner-group --build "$root" "dist/kokum_$version-1_$architecture.deb"
}

rpm() {
    # Not this computer's name, and the same files give the same package.
    rpmbuild -bb packaging/rpm/kokum.spec \
        --define "kokum_version $version" --define "kokum_files $files" \
        --define "_topdir $work/rpm" --define "_rpmdir $PWD/dist" \
        --define "_rpmfilename kokum-%{VERSION}-%{RELEASE}.%{ARCH}.rpm" \
        --define "_buildhost localhost" --define "use_source_date_epoch_as_buildtime 1" \
        --define "clamp_mtime_to_source_date_epoch 1"
}

for kind in "${kinds[@]}"; do "$kind"; done

echo
echo "Built Kokum $version:"
(cd dist && sha256sum "kokum"[-_]"$version"* | tee SHA256SUMS && du -h "kokum"[-_]"$version"*)
