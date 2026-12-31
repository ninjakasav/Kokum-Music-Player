#!/usr/bin/env bash
# Builds the trial app: scripts/android/apk.sh x86_64
# The package is in target/android/apk, signed with a key that is only for trying it.
set -euo pipefail

arch=${1:?"Say x86_64 or aarch64"}
root=$(cd "$(dirname "$0")/../.." && pwd)
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
latest() { find "$1" -mindepth 1 -maxdepth 1 | sort -V | tail -1; }
tools=$(latest "$ANDROID_HOME/build-tools")
platform=$(latest "$ANDROID_HOME/platforms")/android.jar
case $arch in
    x86_64) abi=x86_64 ;;
    aarch64) abi=arm64-v8a ;;
    *) echo "Unknown processor: $arch" >&2; exit 1 ;;
esac

out=$root/target/android/apk
work=$out/$arch
rm -rf "$work/lib"
mkdir -p "$work/res/mipmap-xxxhdpi" "$work/lib/$abi"

# Only the finished library goes there; see .cargo/config.toml for the rest.
export CARGO_TARGET_DIR=$root/target/android/build
"$root/scripts/android/cargo.sh" "$arch" build --release --locked --manifest-path "$root/android/Cargo.toml"
cp "$CARGO_TARGET_DIR/$arch-linux-android/release/libkokum_android.so" "$work/lib/$abi/"
cp "$root/target/android/mpv/$abi/libmpv.so" "$work/lib/$abi/"

if grep -qaF "$HOME" "$work/lib/$abi"/*.so; then
    echo "This computer's folders are in the package" >&2
    exit 1
fi

rsvg-convert -w 192 -h 192 "$root/packaging/kokum.svg" -o "$work/res/mipmap-xxxhdpi/icon.png"
"$tools/aapt2" compile --dir "$work/res" -o "$work/res.zip"
"$tools/aapt2" compile --dir "$root/android/res" -o "$work/own.zip"
"$tools/aapt2" link -I "$platform" --java "$work/java" --manifest "$root/android/AndroidManifest.xml" \
    --min-sdk-version 26 --target-sdk-version 37 --version-code 1 --version-name trial \
    -o "$work/bare.apk" "$work/res.zip" "$work/own.zip"

find "$root/android/java" "$work/java" -name '*.java' -print0 |
    xargs -0 javac --release 17 -Xlint:all,-options -classpath "$platform" -d "$work/classes"
find "$work/classes" -name '*.class' -print0 |
    xargs -0 "$tools/d8" --release --min-api 26 --lib "$platform" --output "$work"
(cd "$work" && zip -q bare.apk classes.dex)
# Not compressed, so that Android can use the library right from the package.
(cd "$work" && zip -q -0 bare.apk "lib/$abi"/*.so)
"$tools/zipalign" -f -P 16 4 "$work/bare.apk" "$work/aligned.apk"

key=$root/target/android/trial.keystore
if [[ ! -f $key ]]; then
    keytool -genkeypair -keystore "$key" -storepass android -alias trial -keyalg RSA -keysize 2048 \
        -validity 10000 -dname "CN=Kokum trial"
fi
"$tools/apksigner" sign --ks "$key" --ks-pass pass:android --out "$out/kokum-trial-$arch.apk" "$work/aligned.apk"
ls -l "$out/kokum-trial-$arch.apk"
