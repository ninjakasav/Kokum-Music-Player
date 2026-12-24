#!/usr/bin/env bash
# Builds the AppImage in a Debian 12 container and puts it into dist/. Needs podman, and downloads
# everything else. What was built stays in target/appimage and makes the next time faster.
set -euo pipefail
cd "$(dirname "$0")/.."
command -v podman >/dev/null || { echo "Missing: podman" >&2; exit 1; }

image=localhost/kokum-appimage
podman image exists $image || podman build -t $image -f - packaging/appimage <<'EOF'
FROM docker.io/library/debian:12
COPY build.sh /kokum/packaging/appimage/
RUN /kokum/packaging/appimage/build.sh tools
RUN git config --global --add safe.directory '*'
EOF
mkdir -p dist target/appimage
podman run --rm --security-opt label=disable -v "$PWD:/kokum" -v "$PWD/target/appimage:/work" \
    -e KOKUM_WORK=/work $image /kokum/packaging/appimage/build.sh
