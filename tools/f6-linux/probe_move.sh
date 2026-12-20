#!/usr/bin/env bash
# Move the window by dragging the title area and maximize with a double click.
#   probe_move.sh NOMBRE [x11]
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
./run.sh "$n" kill
if [ "$mode" = x11 ]; then ./run.sh "$n" x11app; else ./run.sh "$n" app; fi
sleep 3
./run.sh "$n" msg -q '[title="Shard"] move position 200 150'
sleep 0.5
read -r x y w h < <(rect)
px=$((x+w/2)) py=$((y+14))
p abs $px $py; sleep 0.3; p press; sleep 0.3
for i in 1 2 3 4 5; do p abs $((px+20*i)) $((py+10*i)); sleep 0.1; done
sleep 0.3; p release; sleep 1
read -r x2 y2 w2 h2 < <(rect)
echo "move: ${x},${y} -> ${x2},${y2} (${w2}x${h2})"
px=$((x2+w2/2)) py=$((y2+14))
p abs $px $py; sleep 0.3
p press; p release; sleep 0.05; p press; p release; sleep 1.5
read -r x3 y3 w3 h3 < <(rect)
echo "double click: ${x2},${y2} ${w2}x${h2} -> ${x3},${y3} ${w3}x${h3}"
