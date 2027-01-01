#!/usr/bin/env bash
# Signs Kokum for Android. Only the owner of the key can do that.
#
#     scripts/android/sign.sh key         makes the key, once and for all
#     scripts/android/sign.sh FILE.apk    signs a package that apk.sh has built
#     scripts/android/sign.sh v0.10.0     signs what GitHub has built for a release, and adds it to the draft
#
# Android installs an update only if the same key has signed it. Whoever loses the key or its password can
# never update Kokum on anybody's phone again; whoever steals both can. So keep copies of the key in two safe
# places, and the password apart from them. This asks for the password and doesn't save it.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
# shellcheck source=scripts/android/versions.sh
source "$root/scripts/android/versions.sh"
key=${KOKUM_KEY:-${XDG_DATA_HOME:-$HOME/.local/share}/kokum-signing/kokum.keystore}

# Newer versions of Java warn about what apksigner does.
quiet=(-J-enable-native-access=ALL-UNNAMED)

sign() { # FILE; prints the signed one's name
    local signed=${1%-unsigned.apk}
    signed=${signed%.apk}.apk
    [[ $signed != "$1" ]] || { echo "$1 should end in -unsigned.apk" >&2; exit 1; }
    "$tools/apksigner" "${quiet[@]}" sign --ks "$key" --ks-key-alias kokum --out "$signed" "$1" >&2
    # It makes another file for Android's quick installs, which nobody needs.
    rm -f "$signed.idsig"
    "$tools/apksigner" "${quiet[@]}" verify --print-certs "$signed" | grep SHA-256 >&2
    echo "$signed"
}

case ${1:-} in
    key)
        [[ ! -e $key ]] || { echo "There is a key already: $key" >&2; exit 1; }
        (umask 077 && mkdir -p "$(dirname "$key")")
        # The name is in every package, for everybody to see.
        (umask 077 && keytool -genkeypair -keystore "$key" -storetype PKCS12 -alias kokum \
            -keyalg RSA -keysize 4096 -validity 36500 -dname "CN=ninjakasav")
        echo "The key is in $key. Make two copies now."
        ;;
    *.apk)
        sign "$1"
        ;;
    v*)
        cd "$root"
        work=$(mktemp -d)
        trap 'rm -rf "$work"' EXIT
        [[ $(gh release view "$1" --json isDraft --jq .isDraft) == true ]] ||
            { echo "$1 is published already" >&2; exit 1; }
        run=$(gh run list --workflow release.yml --branch "$1" --status success --limit 1 \
            --json databaseId --jq '.[0].databaseId')
        gh run download "${run:?"GitHub has no finished build of $1"}" --name android --dir "$work"
        gh release download "$1" --pattern SHA256SUMS --dir "$work"
        signed=$(sign "$work/kokum-${1#v}-android-aarch64-unsigned.apk")
        (cd "$work" && sed -i '/-android-/d' SHA256SUMS && sha256sum "$(basename "$signed")" >>SHA256SUMS)
        gh release upload "$1" "$signed" "$work/SHA256SUMS" --clobber
        ;;
    *)
        sed -n '4,6s/^# *//p' "$0" >&2
        exit 1
        ;;
esac
