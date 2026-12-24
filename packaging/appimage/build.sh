#!/usr/bin/env bash
# Builds the AppImage. Runs as root in a fresh Debian 12, whose old glibc lets the program start on
# older systems too; use scripts/appimage.sh to get there. Debian 12's mpv is too old for Kokum and
# would bring along hundreds of libraries, so mpv and FFmpeg are built here, for sound only.
#
#   build.sh tools    installs the compilers and libraries
#   build.sh          builds, and puts the AppImage into dist/
set -euo pipefail
cd "$(dirname "$0")/../.."

ffmpeg=8.1.4 ffmpeg_sha256=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac
libplacebo=v7.387.0 libplacebo_commit=275f7dea27924cdd34ab2e6c20e448b6bc4fab65
mpv=v0.42.0 mpv_commit=b0841e8c4d156b8403dc1876c4cbd9011eb583f3
# The program in front of the image that mounts it.
runtime=20251108 runtime_sha256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

if [[ ${1:-} == tools ]]; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -q
    apt-get install -qy --no-install-recommends \
        build-essential ca-certificates cmake curl git libass-dev libdbus-1-dev libfontconfig-dev \
        libpulse-dev libssl-dev nasm ninja-build patchelf pkg-config python3-venv squashfs-tools \
        xz-utils zlib1g-dev
    # Debian's is too old for mpv.
    python3 -m venv /opt/meson
    /opt/meson/bin/pip install --quiet meson==1.9.1
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    exit
fi

[[ $(uname -m) == x86_64 ]] || { echo "Only for x86_64 so far." >&2; exit 1; }
export PATH=$HOME/.cargo/bin:/opt/meson/bin:$PATH
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH
source=$PWD
work=${KOKUM_WORK:-/tmp/kokum-appimage}
libraries=$work/libraries
mkdir -p "$work" dist
export PKG_CONFIG_PATH=$libraries/lib/pkgconfig LIBRARY_PATH=$libraries/lib
export CFLAGS="-O2 -ffile-prefix-map=$work=/build"

download() { # URL FILE SHA256
    [[ -f $2 ]] || curl --proto '=https' -sSfL "$1" -o "$2"
    sha256sum --check --quiet <<<"$3  $2"
}

checkout() { # URL TAG COMMIT FOLDER
    [[ -d $4 ]] || git -c advice.detachedHead=false clone -q --depth 1 --recurse-submodules --shallow-submodules -b "$2" "$1" "$4"
    [[ $(git -C "$4" rev-parse HEAD) == "$3" ]] || { echo "$1: $2 isn't $3" >&2; exit 1; }
}

# Static, so that they end up inside libmpv, without the parts that it doesn't use.
if [[ ! -f $libraries/lib/libavcodec.a ]]; then
    download "https://ffmpeg.org/releases/ffmpeg-$ffmpeg.tar.xz" "$work/ffmpeg.tar.xz" $ffmpeg_sha256
    tar -xf "$work/ffmpeg.tar.xz" --no-same-owner -C "$work"
    (
        cd "$work/ffmpeg-$ffmpeg"
        ./configure --prefix="$libraries" --enable-pic --disable-autodetect --disable-debug \
            --disable-programs --disable-doc --disable-encoders --disable-muxers --disable-outdevs \
            --disable-indevs --enable-indev=lavfi \
            --enable-version3 --enable-openssl --enable-zlib
        make -j"$(nproc)" install
    ) >"$work/ffmpeg.log" 2>&1 || { tail -30 "$work/ffmpeg.log" >&2; exit 1; }
fi

meson_install() { # FOLDER OPTIONS…
    local folder=$1
    shift
    rm -rf "$folder/build"
    meson setup "$folder/build" "$folder" --prefix="$libraries" --libdir=lib --buildtype=release \
        -Dauto_features=disabled "$@"
    meson install -C "$folder/build"
}
if [[ ! -f $libraries/lib/libmpv.so.2 ]]; then
    checkout https://github.com/haasn/libplacebo.git $libplacebo $libplacebo_commit "$work/libplacebo"
    checkout https://github.com/mpv-player/mpv.git $mpv $mpv_commit "$work/mpv"
    meson_install "$work/libplacebo" --default-library=static -Ddemos=false
    # Parts of it are C++, which mpv's linker doesn't expect.
    sed -i 's/^Libs:.*/& -l:libstdc++.a/' "$libraries/lib/pkgconfig/libplacebo.pc"
    # libavdevice plays the sounds of the demo.
    meson_install "$work/mpv" -Dcplayer=false -Dlibmpv=true -Dbuild-date=false \
        -Dgl=disabled -Dlibavdevice=enabled -Db_lundef=true -Diconv=enabled -Dzlib=enabled -Dpulse=enabled \
        -Dc_link_args=-Wl,-Bsymbolic,--exclude-libs,ALL,--gc-sections
fi

export CARGO_TARGET_DIR=$work/kokum CARGO_ENCODED_RUSTFLAGS
CARGO_ENCODED_RUSTFLAGS=$(printf '%s\x1f' "--remap-path-prefix=$HOME/.cargo=/cargo" "--remap-path-prefix=$source=/kokum")
CARGO_ENCODED_RUSTFLAGS=${CARGO_ENCODED_RUSTFLAGS%$'\x1f'}
CFLAGS="$CFLAGS -ffile-prefix-map=$HOME/.cargo=/cargo" cargo build --release --locked --package kokum-app

app=$work/Kokum.AppDir
rm -rf "$app"
files=$work/files
rm -rf "$files" && mkdir "$files"
cp "$CARGO_TARGET_DIR/release/kokum" packaging/{install.sh,kokum.svg,kokum.desktop} LICENSE THIRD-PARTY-LICENSES.txt "$files"
DESTDIR=$app PREFIX=/usr "$files/install.sh"

# Every library that a desktop may lack. The others belong to the system: glibc, the graphics
# drivers and what they share with programs, and the fonts' libraries, which read its settings.
system='^(ld-linux.*|lib(c|m|dl|rt|pthread|resolv|gcc_s|stdc\+\+|z|expat|fontconfig|freetype|png16|brotli.*|X11|X11-xcb|xcb|Xau|Xdmcp|bsd|md))\.so'
mkdir -p "$app/usr/lib"
LD_LIBRARY_PATH=$libraries/lib ldd "$app/usr/bin/kokum" | awk '$2 == "=>" { print $1, $3 }' >"$work/needed"
if grep 'not found\|not$' "$work/needed"; then exit 1; fi
rm -f "$work/sources"
notices=$app/usr/share/licenses/kokum/libraries
mkdir -p "$notices"
while read -r name path; do
    if [[ $name =~ $system ]]; then continue; fi
    install -m644 "$path" "$app/usr/lib/$name"
    [[ $path != "$libraries"/* ]] || continue
    package=$(dpkg -S "$(realpath "$path")" 2>/dev/null || dpkg -S "$path")
    package=${package%%:*}
    install -m644 "/usr/share/doc/$package/copyright" "$notices/$package.txt"
    dpkg-query -W -f '${source:Package} ${source:Version}\n' "$package" >>"$work/sources"
done <"$work/needed"
strip --strip-unneeded "$app"/usr/lib/*
patchelf --set-rpath "\$ORIGIN" "$app"/usr/lib/*
patchelf --set-rpath "\$ORIGIN/../lib" "$app/usr/bin/kokum"

install -m644 "$work/ffmpeg-$ffmpeg/COPYING.LGPLv3" "$notices/ffmpeg.txt"
install -m644 "$work/libplacebo/LICENSE" "$notices/libplacebo.txt"
cat "$work/mpv/Copyright" "$work/mpv/LICENSE.GPL" >"$notices/mpv.txt"
{
    echo "The sources of the libraries in this AppImage, which packaging/appimage/build.sh in"
    echo "https://github.com/ninjakasav/Kokum-Music-Player puts together:"
    echo
    echo "https://ffmpeg.org/releases/ffmpeg-$ffmpeg.tar.xz"
    echo "https://github.com/haasn/libplacebo, $libplacebo"
    echo "https://github.com/mpv-player/mpv, $mpv"
    echo
    echo "From Debian 12, at https://snapshot.debian.org:"
    sort -u "$work/sources"
} >"$notices/SOURCES.txt"

ln -s usr/bin/kokum "$app/AppRun"
ln -s usr/share/applications/kokum.desktop "$app/kokum.desktop"
ln -s usr/share/icons/hicolor/scalable/apps/kokum.svg "$app/kokum.svg"
ln -s kokum.svg "$app/.DirIcon"

download "https://github.com/AppImage/type2-runtime/releases/download/$runtime/runtime-x86_64" "$work/runtime" $runtime_sha256
image=dist/kokum-$version-x86_64.AppImage
rm -f "$work/image"
mksquashfs "$app" "$work/image" -root-owned -noappend -no-progress -quiet -comp zstd -Xcompression-level 19
cat "$work/runtime" "$work/image" >"$image"
chmod 755 "$image"

echo
du -h "$image"
echo "Needs glibc $(objdump -T "$app/usr/bin/kokum" "$app"/usr/lib/* | grep -oP 'GLIBC_\K[0-9.]+' | sort -uV | tail -1) or newer"
