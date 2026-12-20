#!/usr/bin/env bash
# UI screenshots at other window sizes and system scales, with no
# window or GPU (the parity harness with PARIDAD_VIEWPORT).
#
#   tools/capturas-adaptable.sh <dir-salida> <escenas|all> <ANCHOxALTO[@ESCALA]>...
#   tools/capturas-adaptable.sh /tmp/capturas home_es,instance_worlds_es 800x600 3440x1440@1.5
#
# The size is the physical window size; the scale is the system one (100 % = 1).
# Leaves <dir-salida>/<tamaño>/<escena>.png. Scenes: those in ui/tests/paridad.rs.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# -ge 3 ] || { sed -n '2,9p' "$0"; exit 2; }
out=$1; scenes=$2; shift 2
for viewport in "$@"; do
  mkdir -p "$out/$viewport"
  (cd "$root" && PARIDAD_VIEWPORT=$viewport PARIDAD_OUT=$(realpath "$out/$viewport") PARIDAD_SCENES=$scenes \
    cargo test -p shard-ui --locked --test paridad -q)
done
echo "capturas en $out"
