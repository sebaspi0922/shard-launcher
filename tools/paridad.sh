#!/usr/bin/env bash
# Arnés de paridad: escenas de Slint contra las referencias de tools/paridad/ref
# (sacadas de la app Flutter antes del corte F7).
#
#   tools/paridad.sh <escena|all> [--out DIR] [--no-fail]
#
# 1. Pinta las escenas en Slint con el renderer por software, sin ventana.
# 2. Compara: SSIM >= 0.97 por escena y cajas ±2 px; deja informe.html,
#    informe.md, informe.json y las imágenes lado a lado en --out
#    (por defecto target/paridad/informe).
#
# Escenas: los nombres de tools/paridad/ref/*.json (p. ej. instances_grid_es).
# Necesita cargo y python3 con numpy, pillow y scikit-image (PYTHON=… para
# elegir intérprete).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
scene=${1:-}
[ -n "$scene" ] || { sed -n '2,14p' "$0"; exit 2; }
shift
out="$root/target/paridad/informe"; fail=1
while [ $# -gt 0 ]; do
  case $1 in
    --out) out=$2; shift 2 ;;
    --no-fail) fail=0; shift ;;
    *) echo "argumento desconocido: $1" >&2; exit 2 ;;
  esac
done
py=${PYTHON:-python3}

slint_out="$root/target/paridad/slint"
rm -rf "$slint_out" && mkdir -p "$slint_out"
PARIDAD_OUT="$slint_out" PARIDAD_SCENES="$scene" \
  cargo test -p shard-ui --test paridad --quiet -- --nocapture

set +e
"$py" "$root/tools/paridad/compare.py" --ref "$root/tools/paridad/ref" --slint "$slint_out" \
  --out "$out" --scenes "$scene"
status=$?
set -e
echo "informe: $out/informe.html"
[ "$fail" = 1 ] && exit $status || exit 0
