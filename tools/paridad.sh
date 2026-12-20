#!/usr/bin/env bash
# Parity harness: Slint scenes against the references in tools/paridad/ref
# (taken from the Flutter app before the F7 cut).
#
#   tools/paridad.sh <escena|all> [--out DIR] [--no-fail]
#
# 1. Renders the scenes in Slint with the software renderer, without a window.
# 2. Compares: SSIM >= 0.97 per scene and boxes ±2 px; leaves informe.html,
#    informe.md, informe.json and the side-by-side images in --out
#    (default target/paridad/informe).
#
# Scenes: the names of tools/paridad/ref/*.json (e.g. instances_grid_es).
# Needs cargo and python3 with numpy, pillow and scikit-image (PYTHON=... to
# choose the interpreter).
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
