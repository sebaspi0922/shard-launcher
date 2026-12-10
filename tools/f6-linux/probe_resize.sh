#!/usr/bin/env bash
# Arrastra cada borde/esquina de la ventana sin marco con un puntero virtual
# (eventos reales de wl_pointer) y comprueba que el tamaño cambia.
#   probe_resize.sh NOMBRE [x11]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export F6=${F6:-$HOME/f6-tools}
cd "$here"
n=$1 mode=${2:-wayland}
rect() {
  ./run.sh "$n" msg -t get_tree | python3 -c '
import json, sys
def w(n):
    if n.get("pid"): r = n["rect"]; print(r["x"], r["y"], r["width"], r["height"])
    for c in n.get("nodes", []) + n.get("floating_nodes", []): w(c)
w(json.load(sys.stdin))' | head -1
}
p() { ./run.sh "$n" ptr "$@"; }
./run.sh "$n" ptr-start >/dev/null
for edge in se e s nw w n ne sw; do
  ./run.sh "$n" kill
  if [ "$mode" = x11 ]; then ./run.sh "$n" x11app; else ./run.sh "$n" app; fi
  sleep 3
  ./run.sh "$n" msg -q '[title="Shard"] move position 200 150'
  sleep 0.5
  read -r x y w h < <(rect)
  case $edge in
    se) px=$((x+w-3)) py=$((y+h-3)) dx=150 dy=100 ;;
    e)  px=$((x+w-2)) py=$((y+h/2)) dx=150 dy=0 ;;
    s)  px=$((x+w/2)) py=$((y+h-2)) dx=0 dy=100 ;;
    nw) px=$((x+3)) py=$((y+3)) dx=-150 dy=-100 ;;
    w)  px=$((x+1)) py=$((y+h/2)) dx=-150 dy=0 ;;
    n)  px=$((x+w/2)) py=$((y+1)) dx=0 dy=-100 ;;
    ne) px=$((x+w-3)) py=$((y+3)) dx=150 dy=-100 ;;
    sw) px=$((x+3)) py=$((y+h-3)) dx=-150 dy=100 ;;
  esac
  p abs $((px-10)) $((py-10)); sleep 0.2
  p abs $px $py; sleep 0.3
  p press; sleep 0.3
  for i in 1 2 3 4 5; do p abs $((px+dx*i/5)) $((py+dy*i/5)); sleep 0.1; done
  sleep 0.3; p release; sleep 1
  read -r x2 y2 w2 h2 < <(rect)
  echo "$edge: antes ${x},${y} ${w}x${h} -> después ${x2},${y2} ${w2}x${h2}"
done
