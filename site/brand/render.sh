#!/usr/bin/env bash
# Regenerates docs/assets/{icon.svg,logo.svg,logo.png} from the sources in this folder.
# Needs inkscape (text → paths, so the wordmark renders without the font) and ImageMagick 7.
# logo.png is a 1200×630 social card (og:image): the logo on the obsidian grid.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out="$here/../../docs/assets"
tmp=$(mktemp -d "${TMPDIR:-/var/tmp}/hzlogo.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
cp "$here/icon.svg" "$out/icon.svg"
inkscape "$here/logo.src.svg" --export-text-to-path --export-plain-svg --export-filename="$out/logo.svg"
inkscape "$out/logo.svg" --export-type=png --export-width=1280 --export-filename="$tmp/logo.png"
grid_h=""; grid_v=""
for y in $(seq 60 60 600); do grid_h+="M0,$y H1200 "; done
for x in $(seq 60 60 1140); do grid_v+="M$x,0 V630 "; done
magick -size 1200x630 'xc:#050811' \
  \( -size 1200x630 xc:none -stroke 'rgba(24,224,255,0.10)' -strokewidth 1 -draw "path '$grid_h'" -draw "path '$grid_v'" \) -composite \
  \( "$tmp/logo.png" -resize 1080x \) -gravity center -composite \
  -depth 8 -strip -define png:compression-level=9 "$out/logo.png"
echo "wrote $out/{icon.svg,logo.svg,logo.png}"
