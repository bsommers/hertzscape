#!/usr/bin/env bash
# Web-optimized copies of the screenshots for the Pages gallery (originals stay in docs/assets/).
# Needs ImageMagick 7. Output: docs/assets/gallery/<name>.webp (≤1600 px) and <name>-thumb.webp (≤720 px).
set -euo pipefail
assets="$(cd "$(dirname "$0")/../docs/assets" && pwd)"
mkdir -p "$assets/gallery"
magick "$assets/showcase.png" -resize '1600x>' -quality 82 -strip "$assets/gallery/showcase.webp"
for n in web-dashboard iced-client gpui-app; do
  magick "$assets/$n.png" -resize '1600x>' -quality 82 -strip "$assets/gallery/$n.webp"
  magick "$assets/$n.png" -resize '720x>' -quality 78 -strip "$assets/gallery/$n-thumb.webp"
done
echo "wrote $assets/gallery"
