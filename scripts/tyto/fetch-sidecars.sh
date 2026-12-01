#!/usr/bin/env bash
# Put the engine and ffmpeg beside the app: fetch-sidecars.sh <target triple>
#
# Both come from our own release, made by tyto-engine.yml. engine.sums names the release on its first
# line and then the SHA-256 of every file, so a replaced file stops the build instead of shipping.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
sums=$root/scripts/tyto/engine.sums
bin=$root/desktop/src-tauri/binaries
tag=$(head -1 "$sums" | tr -d '\r')
exe=""
case "$1" in *windows*) exe=.exe ;; esac

sum() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | sed 's/^\//' | cut -d' ' -f1; }

mkdir -p "$bin"
for file in "tyto-engine-$1$exe" "ffmpeg-$1$exe"; do
    want=$(tr -d '\r' < "$sums" | awk -v f="$file" '$2 == f { print $1 }')
    [ -n "$want" ] || { echo "engine.sums has no $file: there is no build for $1" >&2; exit 1; }
    if [ -f "$bin/$file" ] && [ "$(sum "$bin/$file")" = "$want" ]; then
        echo "$file is already in place"
        continue
    fi
    curl -fSL --retry 5 -o "$bin/$file.part" "https://github.com/des-e/tyto/releases/download/$tag/$file"
    got=$(sum "$bin/$file.part")
    [ "$got" = "$want" ] || { rm -f "$bin/$file.part"; echo "$file: SHA-256 is $got, expected $want" >&2; exit 1; }
    mv -f "$bin/$file.part" "$bin/$file"
    chmod 755 "$bin/$file"
    echo "installed $file from $tag"
done
