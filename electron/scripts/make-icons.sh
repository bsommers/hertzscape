#!/usr/bin/env bash
# Regenerate the desktop app icons in build/ from build/icon.svg (needs inkscape + ImageMagick 7).
set -euo pipefail
cd "$(dirname "$0")/.."
svg=build/icon.svg
tmp=$(mktemp -d -p "${TMPDIR:-.}")
trap 'rm -rf "$tmp"' EXIT
render() { inkscape "$svg" -w "$1" -h "$1" -o "$2" >/dev/null 2>&1; }
render 1024 build/icon.png
render 824 "$tmp/mac.png"
magick -size 1024x1024 xc:none "$tmp/mac.png" -gravity center -composite build/icon-mac.png
sizes=(16 24 32 48 64 128 256)
pngs=()
for s in "${sizes[@]}"; do render "$s" "$tmp/$s.png"; pngs+=("$tmp/$s.png"); done
magick "${pngs[@]}" build/icon.ico
mkdir -p build/icons
for s in 16 32 48 64 128 256 512; do render "$s" "build/icons/${s}x${s}.png"; done
echo "wrote build/icon.png build/icon-mac.png build/icon.ico build/icons/"
