#!/usr/bin/env bash
# Builds the installer and the zip for Windows, on Windows. Like the AppImage, they bring an mpv for sound
# only, built here with MSYS2; its usual one would come with about a hundred libraries.
#
#   build.sh tools      installs the compilers and libraries; in MSYS2's UCRT64 shell
#   build.sh mpv        builds mpv; in the same shell
#   build.sh package    builds Kokum and puts the files into dist/; in Git's shell, which finds Microsoft's
#                       tools. Needs Rust, Visual Studio's C++ tools, Inno Setup and 7-Zip
set -euo pipefail
cd "$(dirname "$0")/../.."

# The same versions as in packaging/appimage/build.sh.
pin() { sed -nE "s/.*\b$1=([^ ]+).*/\1/p" packaging/appimage/build.sh | head -1; }
ffmpeg=$(pin ffmpeg) ffmpeg_sha256=$(pin ffmpeg_sha256)
libplacebo=$(pin libplacebo) libplacebo_commit=$(pin libplacebo_commit)
mpv=$(pin mpv) mpv_commit=$(pin mpv_commit)

work=$PWD/target/windows
libraries=$work/libraries files=$work/files
mkdir -p "$work" dist

tools() {
    local package=mingw-w64-ucrt-x86_64
    pacman -Sy --noconfirm --needed diffutils git make tar xz \
        $package-{gcc,libass,meson,nasm,ninja,pkgconf,tools,zlib}
}

checkout() { # URL TAG COMMIT FOLDER
    [[ -d $4 ]] || git -c advice.detachedHead=false -c core.autocrlf=false clone -q --depth 1 \
        --recurse-submodules --shallow-submodules -b "$2" "$1" "$4"
    [[ $(git -C "$4" rev-parse HEAD) == "$3" ]] || { echo "$1: $2 isn't $3" >&2; exit 1; }
}

meson_install() { # FOLDER OPTIONS…
    local folder=$1
    shift
    rm -rf "$folder/build"
    meson setup "$folder/build" "$folder" --prefix="$(cygpath -m "$libraries")" --libdir=lib \
        --buildtype=release -Dauto_features=disabled "$@"
    meson install -C "$folder/build"
}

mpv() {
    export PKG_CONFIG_PATH=$libraries/lib/pkgconfig CFLAGS=-O2
    if [[ ! -f $libraries/lib/libavcodec.a ]]; then
        curl --proto '=https' -sSfL "https://ffmpeg.org/releases/ffmpeg-$ffmpeg.tar.xz" -o "$work/ffmpeg.tar.xz"
        sha256sum --check --quiet <<<"$ffmpeg_sha256  $work/ffmpeg.tar.xz"
        tar -xf "$work/ffmpeg.tar.xz" --no-same-owner -C "$work"
        # Static, so that it ends up inside libmpv, without the parts that mpv doesn't use. For https it
        # takes Windows' own library and certificates.
        (
            cd "$work/ffmpeg-$ffmpeg"
            ./configure --prefix="$libraries" --target-os=mingw32 --arch=x86_64 --disable-autodetect \
                --disable-debug --disable-programs --disable-doc --disable-encoders --disable-muxers \
                --disable-outdevs --disable-indevs --enable-indev=lavfi \
                --enable-version3 --enable-schannel --enable-w32threads --enable-zlib
            make -j"$(nproc)" install
        ) >"$work/ffmpeg.log" 2>&1 || { tail -30 "$work/ffmpeg.log" >&2; exit 1; }
    fi
    checkout https://github.com/haasn/libplacebo.git "$libplacebo" "$libplacebo_commit" "$work/libplacebo"
    checkout https://github.com/mpv-player/mpv.git "$mpv" "$mpv_commit" "$work/mpv"
    meson_install "$work/libplacebo" --default-library=static -Ddemos=false
    # Parts of it are C++, which mpv's linker doesn't expect.
    sed -i 's/^Libs:.*/& -lstdc++/' "$libraries/lib/pkgconfig/libplacebo.pc"
    # libavdevice plays the sounds of the demo.
    meson_install "$work/mpv" -Dcplayer=false -Dlibmpv=true -Dbuild-date=false \
        -Dgl=disabled -Dlibavdevice=enabled -Diconv=enabled -Dwasapi=enabled -Dwin32-threads=enabled \
        -Dzlib=enabled

    rm -rf "$files"
    mkdir -p "$files/licenses"
    cp "$libraries/bin/libmpv-2.dll" "$files"
    (cd "$work" && gendef "$files/libmpv-2.dll")
    # Everything that isn't part of Windows, with its license.
    ldd "$files/libmpv-2.dll" | awk 'tolower($3) ~ /^\/ucrt64\// { print $3 }' | sort -u >"$work/needed"
    rm -f "$work/sources"
    local path package version name
    while read -r path; do
        cp "$path" "$files"
        read -r package version < <(pacman -Qo "$path" | sed -E 's/.* is owned by //')
        name=${package#mingw-w64-ucrt-x86_64-}
        if [[ -d /ucrt64/share/licenses/$name ]]; then
            cp -rLT "/ucrt64/share/licenses/$name" "$files/licenses/$name"
        else
            cp "packaging/notices/$name.txt" "$files/licenses/"
        fi
        echo "$package $version" >>"$work/sources"
    done <"$work/needed"
    strip --strip-unneeded "$files"/*.dll

    cp "$work/ffmpeg-$ffmpeg/COPYING.LGPLv3" "$files/licenses/ffmpeg.txt"
    cp "$work/libplacebo/LICENSE" "$files/licenses/libplacebo.txt"
    cat "$work/mpv/Copyright" "$work/mpv/LICENSE.GPL" >"$files/licenses/mpv.txt"
    {
        echo "The sources of the libraries beside Kokum, which packaging/windows/build.sh in"
        echo "https://github.com/ninjakasav/Kokum-Music-Player puts together:"
        echo
        echo "https://ffmpeg.org/releases/ffmpeg-$ffmpeg.tar.xz"
        echo "https://github.com/haasn/libplacebo, $libplacebo"
        echo "https://github.com/mpv-player/mpv, $mpv"
        echo
        echo "From MSYS2, at https://repo.msys2.org/mingw/sources/:"
        sort -u "$work/sources"
    } >"$files/licenses/SOURCES.txt"
    cat "$files/licenses/SOURCES.txt"
}

package() {
    local version lib name objdump=/c/msys64/ucrt64/bin/objdump.exe
    version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
    # What Microsoft's linker needs to find the functions in the library.
    lib=$('/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe' -latest -products '*' \
        -find 'VC/Tools/MSVC/**/bin/Hostx64/x64/lib.exe' | head -1)
    (cd "$work" && "$(cygpath "$lib")" -nologo -machine:x64 -def:libmpv-2.def -out:mpv.lib)

    # Visual Studio's own library goes into the program, because many computers lack it. The C library stays
    # Windows' own: the visualizer needs the same one as mpv.
    CARGO_ENCODED_RUSTFLAGS=$(printf '%s\x1f' -Ctarget-feature=+crt-static \
        -Clink-arg=/NODEFAULTLIB:libucrt.lib -Clink-arg=/DEFAULTLIB:ucrt.lib \
        "-Lnative=$(cygpath -m "$work")" \
        "--remap-path-prefix=$(cygpath -w "${CARGO_HOME:-$HOME/.cargo}")=/cargo" \
        "--remap-path-prefix=$(cygpath -w "$PWD")=/kokum")
    export CARGO_ENCODED_RUSTFLAGS=${CARGO_ENCODED_RUSTFLAGS%$'\x1f'} CARGO_TARGET_DIR=$work/kokum
    # They aren't paths, although some look like it.
    export MSYS2_ENV_CONV_EXCL=CARGO_ENCODED_RUSTFLAGS
    # This mpv has fewer parts than the one that the other tests use.
    PATH=$files:$PATH cargo test --locked --package kokum-player
    cargo build --release --locked --package kokum-app
    cp "$CARGO_TARGET_DIR/release/kokum.exe" THIRD-PARTY-LICENSES.txt "$files"
    cp LICENSE "$files/LICENSE.txt"

    # Whatever isn't here has to be part of Windows.
    "$objdump" -p "$files"/*.exe "$files"/*.dll | sed -n 's/.*DLL Name: //p' | sort -fu | while read -r name; do
        [[ -f $files/$name || -f /c/Windows/System32/$name || $name == api-ms-win-* ]] ||
            { echo "Missing: $name" >&2; exit 1; }
        [[ ${name,,} != @(vcruntime|msvcp)* ]] || { echo "Not on every computer: $name" >&2; exit 1; }
    done

    rm -rf "$work/zip" "dist/kokum-$version-windows"*
    mkdir "$work/zip"
    cp -r "$files" "$work/zip/Kokum"
    (cd "$work/zip" && 7z a -bso0 -mx=9 "$(cygpath -w "$OLDPWD/dist/kokum-$version-windows-x86_64.zip")" Kokum)
    KOKUM_VERSION=$version KOKUM_FILES=$(cygpath -w "$files") \
        '/c/Program Files (x86)/Inno Setup 6/ISCC.exe' -Qp "$(cygpath -w packaging/windows/kokum.iss)"
    du -h "dist/kokum-$version-windows"*
}

case ${1:-} in
tools | mpv | package) "$1" ;;
*)
    sed -n '2,9s/^# \{0,1\}//p' "$0" >&2
    exit 2
    ;;
esac
