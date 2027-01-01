#!/usr/bin/env bash
# Builds the Android app: scripts/android/apk.sh aarch64 [release]
#
# Without "release" it is the trial, which can be installed beside the real one. It ends up in
# target/android/apk, signed with a key that is only for trying it. The release ends up in dist, for
# scripts/android/sign.sh. Needs what cargo.sh needs, a JDK, rsvg-convert and zip.
set -euo pipefail

arch=${1:?"Say x86_64 or aarch64"}
kind=${2:-trial}
root=$(cd "$(dirname "$0")/../.." && pwd)
# shellcheck source=scripts/android/versions.sh
source "$root/scripts/android/versions.sh"
case $arch in
    x86_64) abi=x86_64 ;;
    aarch64) abi=arm64-v8a ;;
    *) echo "Unknown processor: $arch" >&2; exit 1 ;;
esac
case $kind in
    trial) id=io.github.ninjakasav.kokum.trial name="Kokum trial" ;;
    release) id=io.github.ninjakasav.kokum name=Kokum ;;
    *) echo "Unknown kind: $kind" >&2; exit 1 ;;
esac
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$root/Cargo.toml")
IFS=. read -r major minor patch <<<"$version"
# Android only installs a higher one over an older one.
code=$((major * 1000000 + minor * 1000 + patch))

out=$root/target/android/apk
work=$out/$arch-$kind
rm -rf "$work"
mkdir -p "$work/res/drawable-xxxhdpi" "$work/res/values" "$work/lib/$abi" "$work/assets"

# Only the finished library goes there; see .cargo/config.toml for the rest.
export CARGO_TARGET_DIR=$root/target/android/build
"$root/scripts/android/cargo.sh" "$arch" build --release --locked --manifest-path "$root/android/Cargo.toml"
cp "$CARGO_TARGET_DIR/$arch-linux-android/release/libkokum_android.so" "$work/lib/$abi/"
cp "$root/target/android/mpv/$abi/libmpv.so" "$work/lib/$abi/"
line=$(printf '=%.0s' {1..80})
{
    cat "$root/android/THIRD-PARTY-LICENSES.txt"
    printf '\n%s\n\n' "$line"
    cat "$root/target/android/mpv/$abi/licenses.txt"
    printf '\n%s\n\nKokum\n\n%s\n\n' "$line" "$line"
    cat "$root/LICENSE"
} >"$work/assets/licenses.txt"

if grep -qaF "$HOME" "$work/lib/$abi"/*.so "$work/assets"/*; then
    echo "This computer's folders are in the package" >&2
    exit 1
fi

# The middle of the picture is what every phone shows.
rsvg-convert -w 256 -h 256 --page-width 432 --page-height 432 --left 88 --top 82 "$root/packaging/kokum.svg" \
    -o "$work/res/drawable-xxxhdpi/icon_foreground.png"
cat >"$work/res/values/names.xml" <<END
<resources>
    <string name="name">$name</string>
    <string name="licenses">Licenses</string>
</resources>
END
"$tools/aapt2" compile --dir "$work/res" -o "$work/res.zip"
"$tools/aapt2" compile --dir "$root/android/res" -o "$work/own.zip"
"$tools/aapt2" link -I "$platform" --java "$work/java" --manifest "$root/android/AndroidManifest.xml" \
    --rename-manifest-package "$id" -A "$work/assets" \
    --min-sdk-version 26 --target-sdk-version 37 --version-code "$code" --version-name "$version" \
    -o "$work/bare.apk" "$work/res.zip" "$work/own.zip"

find "$root/android/java" "$work/java" -name '*.java' -print0 |
    xargs -0 javac --release 17 -Xlint:all,-options -classpath "$platform" -d "$work/classes"
find "$work/classes" -name '*.class' -print0 |
    xargs -0 "$tools/d8" --release --min-api 26 --lib "$platform" --output "$work"
(cd "$work" && zip -q -X bare.apk classes.dex)
# Not compressed, so that Android can use the library right from the package.
(cd "$work" && zip -q -X -0 bare.apk "lib/$abi"/*.so)
"$tools/zipalign" -f -P 16 4 "$work/bare.apk" "$work/aligned.apk"

if [[ $kind == release ]]; then
    mkdir -p "$root/dist"
    package=$root/dist/kokum-$version-android-$arch-unsigned.apk
    cp "$work/aligned.apk" "$package"
else
    package=$out/kokum-trial-$arch.apk
    key=$root/target/android/trial.keystore
    if [[ ! -f $key ]]; then
        keytool -genkeypair -keystore "$key" -storepass android -alias trial -keyalg RSA -keysize 2048 \
            -validity 10000 -dname "CN=Kokum trial"
    fi
    "$tools/apksigner" sign --ks "$key" --ks-pass pass:android --out "$package" "$work/aligned.apk"
fi
ls -l "$package"
