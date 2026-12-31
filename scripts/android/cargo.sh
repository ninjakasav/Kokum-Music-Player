#!/usr/bin/env bash
# Runs cargo for Android: scripts/android/cargo.sh x86_64 test -p kokum-core
#
# x86_64 is for the emulator, aarch64 for phones. Needs Google's SDK with the NDK, Rust with Android's
# standard libraries in target/android/rust, and libmpv from mpv.sh.
set -euo pipefail

arch=${1:?"Say x86_64 or aarch64"}
shift
case $arch in
    x86_64) abi=x86_64 ;;
    aarch64) abi=arm64-v8a ;;
    *) echo "Unknown processor: $arch" >&2; exit 1 ;;
esac

root=$(cd "$(dirname "$0")/../.." && pwd)
tools=$root/target/android
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
export ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-$(find "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 | sort -V | tail -1)}
# Android 8, as for libmpv.
api=26
target=$arch-linux-android
bin=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin
libs=$tools/mpv/$abi
[[ -f $libs/libmpv.so ]] || { echo "scripts/android/mpv.sh $arch comes first" >&2; exit 1; }

export CC_${arch}_linux_android="$bin/$target$api-clang"
export CXX_${arch}_linux_android="$bin/$target$api-clang++"
export AR_${arch}_linux_android="$bin/llvm-ar"
upper=${arch^^}
# Messages about errors would name this computer's folders.
remap="--remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$root=/kokum"
export CFLAGS_${arch}_linux_android="-ffile-prefix-map=$HOME/.cargo=/cargo"
export CARGO_TARGET_${upper}_LINUX_ANDROID_LINKER="$bin/$target$api-clang"
export CARGO_TARGET_${upper}_LINUX_ANDROID_RUSTFLAGS="-L native=$libs $remap"
export CARGO_TARGET_${upper}_LINUX_ANDROID_RUNNER="$root/scripts/android/run.sh $libs"
export PATH="$tools/rust/bin:$PATH"

command=$1
shift
exec cargo "$command" --target "$target" "$@"
