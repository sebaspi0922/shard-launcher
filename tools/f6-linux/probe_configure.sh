#!/usr/bin/env bash
# Tamaños impuestos por el compositor (como un WM en mosaico): una serie de
# `resize set` y captura de la barra de título al final.
#   probe_configure.sh NOMBRE SALIDA.png "WxH WxH ..." [ENV=..]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export F6=${F6:-$HOME/f6-tools}
cd "$here"
n=$1 out=$2 sizes=$3 envs=${4:-}
./run.sh "$n" kill
./run.sh "$n" app $envs
sleep 3
./run.sh "$n" msg -q '[title="Shard"] move position 100 100'
for s in $sizes; do
  ./run.sh "$n" msg -q "[title=\"Shard\"] resize set ${s%x*} ${s#*x}"; sleep 1.5
done
sleep 2
read -r x y w h < <(./run.sh "$n" msg -t get_tree | python3 -c '
import json, sys
def f(n):
    if n.get("pid"): r = n["rect"]; print(r["x"], r["y"], r["width"], r["height"])
    for c in n.get("nodes", []) + n.get("floating_nodes", []): f(c)
f(json.load(sys.stdin))' | head -1)
echo "rect $x,$y ${w}x$h"
./run.sh "$n" shot /tmp/f6-conf-full.png
convert /tmp/f6-conf-full.png -crop "$((w+40))x60+$((x-20))+$y" +repage "$out"
