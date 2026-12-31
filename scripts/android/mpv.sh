#!/usr/bin/env bash
# Builds libmpv for Android: scripts/android/mpv.sh x86_64
#
# Like the AppImage's, it is for sound only. Everything it needs is inside that one library, which ends up
# in target/android/mpv. Needs Google's NDK, meson, ninja, nasm, pkg-config and Python's jinja2.
set -euo pipefail

arch=${1:?"Say x86_64 or aarch64"}
case $arch in
    x86_64) abi=x86_64 cpu=x86_64 ;;
    aarch64) abi=arm64-v8a cpu=armv8-a ;;
    *) echo "Unknown processor: $arch" >&2; exit 1 ;;
esac
root=$(cd "$(dirname "$0")/../.." && pwd)

# The same versions as in the AppImage, and the libraries that a Linux system would have.
pin() { sed -nE "s/.*\b$1=([^ ]+).*/\1/p" "$root/packaging/appimage/build.sh" | head -1; }
mbedtls=3.6.8 mbedtls_sha256=bc54b818e87f49c0b3281dd85d24adaede0e63b4e822e3fbd49c005a38b9595b
freetype=2.15.0 freetype_sha256=93cd47eb719c325107f2d3cf087d06299e944c3b48a40b55537302304dea1dd5
fribidi=1.0.18 fribidi_sha256=1de5e8073d035388b71d0b2d452b1da1f8caeea8a7702997b401fe1b6250727f
harfbuzz=15.2.0 harfbuzz_sha256=e2ec49090744383cdbe7df808c1cedaafba06a97be8dc4211fe546ba585f12cb
libass=0.17.5 libass_sha256=2dca25c0e0c837ddf00b52011b3f82cac1e4ddd3ad018227806b0c2288864acc

export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
ndk=${ANDROID_NDK_HOME:-$(find "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 | sort -V | tail -1)}
bin=$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin
# Android 8, whose AAudio mpv plays through.
clang=$bin/$arch-linux-android26-clang

sources=$root/target/android/sources
work=$sources/$arch
libraries=$work/libraries
mkdir -p "$libraries/lib/pkgconfig"
flags="-O2 -fPIC -ffunction-sections -fdata-sections -fvisibility=hidden -ffile-prefix-map=$sources=/build"
# Only what was built here, nothing of this computer's.
export PKG_CONFIG_LIBDIR=$libraries/lib/pkgconfig
unset PKG_CONFIG_PATH CFLAGS CXXFLAGS CPPFLAGS LDFLAGS

cat >"$work/cross.ini" <<END
[binaries]
c = '$clang'
cpp = '$clang++'
ar = '$bin/llvm-ar'
strip = '$bin/llvm-strip'
pkg-config = 'pkg-config'
[built-in options]
c_args = [$(printf "'%s'," $flags)]
cpp_args = [$(printf "'%s'," $flags)]
[host_machine]
system = 'android'
cpu_family = '$arch'
cpu = '$cpu'
endian = 'little'
END

unpack() { # URL SHA256; prints the folder
    local file=$sources/${1##*/}
    [[ -f $file ]] || curl --proto '=https' -sSfL "$1" -o "$file"
    sha256sum --check --quiet <<<"$2  $file" >&2
    rm -rf "$work/${file##*/}"
    mkdir "$work/${file##*/}"
    tar -xf "$file" --no-same-owner --strip-components=1 -C "$work/${file##*/}"
    echo "$work/${file##*/}"
}

checkout() { # URL TAG COMMIT; prints the folder
    local folder=$sources/${1##*/}
    [[ -d $folder ]] || git -c advice.detachedHead=false clone -q --depth 1 \
        --recurse-submodules --shallow-submodules -b "$2" "$1" "$folder" >&2
    [[ $(git -C "$folder" rev-parse HEAD) == "$3" ]] || { echo "$1: $2 isn't $3" >&2; exit 1; }
    echo "$folder"
}

logged() { # NAME COMMAND…
    local log=$work/$1.log
    shift
    "$@" >"$log" 2>&1 || { tail -30 "$log" >&2; exit 1; }
}

meson_install() { # FOLDER OPTIONS…
    local folder=$1 build
    shift
    build=$work/build-${folder##*/}
    rm -rf "$build"
    meson setup "$build" "$folder" --cross-file="$work/cross.ini" --prefix="$libraries" --libdir=lib \
        --buildtype=release --default-library=static --wrap-mode=nofallback -Dauto_features=disabled "$@"
    # mpv keeps its options, and with them this computer's folders.
    [[ ! -f $build/config.h ]] || sed -i 's/^#define CONFIGURATION .*/#define CONFIGURATION ""/' "$build/config.h"
    meson install -C "$build"
}

build_mbedtls() {
    make -C "$1/library" -j"$(nproc)" static CC="$clang" AR="$bin/llvm-ar" CFLAGS="$flags"
    cp "$1"/library/*.a "$libraries/lib"
    mkdir -p "$libraries/include"
    cp -r "$1/include/." "$libraries/include"
    cat >"$libraries/lib/pkgconfig/mbedtls.pc" <<END
Name: mbedtls
Description: Secure connections
Version: $mbedtls
Libs: -L$libraries/lib -lmbedtls -lmbedx509 -lmbedcrypto
Cflags: -I$libraries/include
END
}

# FFmpeg sorts its list of decoders under headings.
audio_decoders() {
    sed -n '/\/\* audio codecs \*\//,/\/\* subtitles \*\//s/^extern const FFCodec ff_\(.*\)_decoder;/\1/p' \
        "$1/libavcodec/allcodecs.c" | paste -sd,
}

build_ffmpeg() {
    local decoders filters
    decoders=$(audio_decoders "$1")
    [[ $decoders == *flac*opus* ]] || { echo "FFmpeg's list of decoders has changed" >&2; return 1; }
    # Those that kokum-player uses.
    filters=acrossover,aformat,ametadata,amerge,anullsink,aresample,asetnsamples,asplit,astats
    filters=$filters,equalizer,lowpass,pan,volume
    cd "$1"
    ./configure --prefix="$libraries" --enable-cross-compile --target-os=android --arch="$arch" --cpu="$2" \
        --cc="$clang" --cxx="$clang++" --ar="$bin/llvm-ar" --nm="$bin/llvm-nm" --ranlib="$bin/llvm-ranlib" \
        --strip="$bin/llvm-strip" --pkg-config=pkg-config --pkg-config-flags=--static \
        --extra-cflags="$flags" --enable-pic --disable-autodetect --disable-debug --disable-programs \
        --disable-doc --disable-avdevice --disable-encoders --disable-muxers --disable-hwaccels \
        --disable-decoders --enable-decoder="$decoders" --disable-filters --enable-filter="$filters" \
        --enable-version3 --enable-mbedtls --enable-zlib
    # They would end up in the library, with this computer's folders.
    sed -i 's/^#define FFMPEG_CONFIGURATION .*/#define FFMPEG_CONFIGURATION ""/' config.h
    make -j"$(nproc)" install
}

if [[ ! -f $libraries/lib/libass.a ]]; then
    folder=$(unpack "https://github.com/Mbed-TLS/mbedtls/releases/download/mbedtls-$mbedtls/mbedtls-$mbedtls.tar.bz2" $mbedtls_sha256)
    logged mbedtls build_mbedtls "$folder"
    folder=$(unpack "https://ffmpeg.org/releases/ffmpeg-$(pin ffmpeg).tar.xz" "$(pin ffmpeg_sha256)")
    logged ffmpeg build_ffmpeg "$folder" "$([[ $arch == x86_64 ]] && echo x86-64 || echo armv8-a)"
    # mpv can't be built without subtitles.
    folder=$(unpack "https://download.savannah.gnu.org/releases/freetype/freetype-$freetype.tar.xz" $freetype_sha256)
    logged freetype meson_install "$folder"
    folder=$(unpack "https://github.com/fribidi/fribidi/releases/download/v$fribidi/fribidi-$fribidi.tar.xz" $fribidi_sha256)
    logged fribidi meson_install "$folder" -Dbin=false -Ddocs=false -Dtests=false
    folder=$(unpack "https://github.com/harfbuzz/harfbuzz/releases/download/$harfbuzz/harfbuzz-$harfbuzz.tar.xz" $harfbuzz_sha256)
    logged harfbuzz meson_install "$folder"
    folder=$(unpack "https://github.com/libass/libass/releases/download/$libass/libass-$libass.tar.xz" $libass_sha256)
    logged libass meson_install "$folder" -Drequire-system-font-provider=false
fi

folder=$(checkout https://github.com/haasn/libplacebo.git "$(pin libplacebo)" "$(pin libplacebo_commit)")
logged libplacebo meson_install "$folder" -Ddemos=false
# What else is C++ in there comes from the NDK, and goes into libmpv too.
sed -i 's/^Libs:.*/& -lc++_static -lc++abi/' "$libraries/lib/pkgconfig/libplacebo.pc"

# Programs see mpv's functions, and the one that kokum-player quiets FFmpeg with.
echo '{ global: mpv_*; av_log_set_level; local: *; };' >"$work/exports"
folder=$(checkout https://github.com/mpv-player/mpv.git "$(pin mpv)" "$(pin mpv_commit)")
logged mpv meson_install "$folder" --default-library=shared --sysconfdir=/etc -Dcplayer=false -Dlibmpv=true -Dbuild-date=false \
    -Dgl=disabled -Daaudio=enabled -Dopensles=enabled -Diconv=disabled -Dzlib=enabled \
    -Dc_link_args="-Wl,-Bsymbolic,--gc-sections,--version-script=$work/exports,--undefined-version,-z,max-page-size=16384"

files=$root/target/android/mpv/$abi
mkdir -p "$files"
"$bin/llvm-strip" --strip-unneeded -o "$files/libmpv.so" "$libraries/lib/libmpv.so"
if grep -qaF "$HOME" "$files/libmpv.so"; then
    echo "This computer's folders are in libmpv" >&2
    exit 1
fi
ls -l "$files/libmpv.so"
