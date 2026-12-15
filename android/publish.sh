#!/bin/sh
# Builds the release app and publishes it on the Pi, where "Update this app" on the
# phones picks it up from any network, once signed in. Needs keystore.properties (the
# signing key; see docs/ANDROID.md).
# Usage: ./publish.sh [user@host]      (run from the home network)
set -eu
HOST="${1:-dietpi@192.168.1.72}"
cd "$(dirname "$0")"
export JAVA_HOME="${JAVA_HOME:-/opt/homebrew/opt/openjdk@21}"
export ANDROID_HOME="${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}"
CODE=$(( $(date +%s) / 60 ))
NAME=$(date "+%Y-%m-%d %H:%M")
./gradlew :app:assembleRelease -q "-PversionCode=$CODE" "-PversionName=$NAME"
OUT=app/build/outputs/apk/release
SHA=$(shasum -a 256 "$OUT/app-release.apk" | cut -d" " -f1)
cp "$OUT/app-release.apk" "$OUT/comedy.apk"
printf '{"code":%s,"name":"%s","sha256":"%s"}\n' "$CODE" "$NAME" "$SHA" > "$OUT/version.json"
# Copied through plain ssh because the Pi has no sftp server. The package goes in
# first, so the phones never see a version.json describing a package not yet there.
COPYFILE_DISABLE=1 tar --no-xattrs -C "$OUT" -cf - comedy.apk version.json | ssh "$HOST" '
  set -eu
  # A directory of our own: fixed names in /tmp could be swapped by anyone on the Pi
  # between being unpacked and being installed as root.
  dir=$(mktemp -d)
  trap "rm -rf \"$dir\"" EXIT
  tar -C "$dir" -xf - comedy.apk version.json
  sudo install -m 0644 "$dir/comedy.apk" /var/www/comedy-update/comedy.apk
  sudo install -m 0644 "$dir/version.json" /var/www/comedy-update/version.json
'
rm -f "$OUT/comedy.apk"
echo "Published version $NAME ($CODE)"
