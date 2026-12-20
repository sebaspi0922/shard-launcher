#!/bin/sh
# Exports the app screenshots (Slint parity scenes) to the web, as WebP.
# Usage: tools/export-web-shots.sh ../shard-web
# Render the scenes first (they leave the PNGs in target/paridad/slint):
#   tools/paridad.sh all
set -eu
here=$(cd "$(dirname "$0")" && pwd)
escenas="$here/../target/paridad/slint"
out="${1:?missing the folder of the web repo}/public/img"
mkdir -p "$out"

# escena → nombre en la web
for pair in \
  home_style_graphite_es:home_style_graphite \
  home_style_sebaspi_es:home_style_sebaspi \
  home_style_landscape_es:home_style_landscape \
  home_style_aurora_es:home_style_aurora \
  instance_content_es:instance_content \
  content_search_es:content_search \
  doctor_es:doctor \
  skins_es:skins; do
  magick "$escenas/${pair%%:*}.png" -quality 82 "$out/${pair##*:}.webp"
done
# No background: the web animates the rings behind (keeps the transparency).
magick "$escenas/web_home_graphite_es.png" -quality 85 -define webp:alpha-quality=100 \
  "$out/home_graphite_live.webp"
echo "screenshots in $out"
