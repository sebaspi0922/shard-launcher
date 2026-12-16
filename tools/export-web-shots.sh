#!/bin/sh
# Exporta las capturas de la app (escenas de paridad de Slint) a la web, en WebP.
# Uso: tools/export-web-shots.sh ../shard-web
# Pintar antes las escenas (dejan los PNG en target/paridad/slint):
#   tools/paridad.sh all
set -eu
here=$(cd "$(dirname "$0")" && pwd)
escenas="$here/../target/paridad/slint"
out="${1:?falta la carpeta del repo de la web}/public/img"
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
# Sin fondo: la web anima los anillos detrás (conserva la transparencia).
magick "$escenas/web_home_graphite_es.png" -quality 85 -define webp:alpha-quality=100 \
  "$out/home_graphite_live.webp"
echo "capturas en $out"
