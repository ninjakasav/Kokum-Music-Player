#!/usr/bin/env bash
# Installs on GitHub's Ubuntu what the other scripts here need, except Rust.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
# shellcheck source=scripts/android/versions.sh
source "$root/scripts/android/versions.sh"
sudo apt-get update
sudo apt-get install -y --no-install-recommends librsvg2-bin meson nasm ninja-build pkg-config python3-jinja2 zip
if [[ ! -d $ANDROID_NDK_HOME || ! -d $tools || ! -f $platform ]]; then
    "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --install \
        "ndk;$ndk_version" "build-tools;$tools_version" "platforms;$platform_version"
fi
