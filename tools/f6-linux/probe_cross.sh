#!/usr/bin/env bash
# Agranda arrastrando la esquina por encima de 1280 × 800 (escala de UI 1) y
# vuelve a achicar por debajo (0,8). Captura la barra de título.
#   probe_cross.sh NOMBRE SALIDA.png [ENV=..]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export F6=${F6:-$HOME/f6-tools}
cd "$here"
n=$1 out=$2 envs=${3:-}
rect() {
  ./run.sh "$n" msg -t get_tree | python3 -c '
import json, sys
def w(n):
    if n.get("pid"): r = n["rect"]; print(r["x"], r["y"], r["width"], r["height"])
    for c in n.get("nodes", []) + n.get("floating_nodes", []): w(c)
w(json.load(sys.stdin))' | head -1
}
for p in $(pgrep -f "vpointer.py $F6/run/$n/ptr.fifo" || true); do kill "$p"; done
./run.sh "$n" ptr-start >/dev/null
./run.sh "$n" kill
./run.sh "$n" app $envs
sleep 3
./run.sh "$n" msg -q '[title="Shard"] move position 100 100'; sleep 0.5
p() { timeout 5 ./run.sh "$n" ptr "$@"; }
drag() {
  read -r x y w h < <(rect)
  local px=$((x+w-3)) py=$((y+h-3))
  p abs $px $py; sleep 0.3; p press; sleep 0.3
  for i in 1 2 3 4 5; do p abs $((px+$1*i/5)) $((py+$2*i/5)); sleep 0.15; done
  sleep 0.3; p release; sleep 1.5
  rect
}
drag 260 220
drag -300 -230
sleep 2
read -r x y w h < <(rect)
./run.sh "$n" shot /tmp/f6-cross-full.png
convert /tmp/f6-cross-full.png -crop "${w}x60+${x}+${y}" +repage "$out"
