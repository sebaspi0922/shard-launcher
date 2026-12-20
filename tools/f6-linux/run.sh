#!/usr/bin/env bash
# Headless sway session NOMBRE, without touching any graphical session or the
# machine's accessibility bus (own XDG_RUNTIME_DIR and session bus).
#   run.sh NOMBRE start ESCALA [ANCHOxALTO]  starts sway
#   run.sh NOMBRE app [ENV=...]       launches shard-ui (Wayland) with the sample data
#   run.sh NOMBRE x11app [ENV=...]    launches shard-ui through Xwayland (X11)
#   run.sh NOMBRE shot ARCHIVO.png    captures with grim
#   run.sh NOMBRE msg ARGS...         swaymsg
#   run.sh NOMBRE in 'comando'        runs a command inside the session
#   run.sh NOMBRE ptr-start | ptr abs X Y | ptr press | ptr release   virtual pointer
#   run.sh NOMBRE kill | stop
# Binary: $SHARD_BIN or target/release/shard-ui. State in $F6/run/NOMBRE.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export F6=${F6:-$HOME/f6-tools}
name=$1 cmd=$2; shift 2
dir=$F6/run/$name
# Own runtime: that way the accessibility bus (XDG_RUNTIME_DIR/at-spi/bus)
# does not overwrite the one of the machine's real session.
export XDG_RUNTIME_DIR=$dir/xdg
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
source "$here/env.sh"
export SWAYSOCK=$XDG_RUNTIME_DIR/f6-$name.swaysock
bin=${SHARD_BIN:-$here/../../target/release/shard-ui}
data=$F6/data
inside() { # runs $1 inside the session and waits for it to finish
  rm -f "$dir/in.done"
  printf '. %s/env.sh
( %s ) > %s/in.log 2>&1
touch %s/in.done
' "$here" "$1" "$dir" "$dir" > "$dir/in.sh"
  swaymsg -q exec "sh $dir/in.sh"
  for _ in $(seq 1 120); do [ -e "$dir/in.done" ] && break; sleep 0.5; done
  cat "$dir/in.log"
}
case $cmd in
  start)
    mkdir -p "$dir"
    (setsid nohup dbus-run-session -- "$here/sway-headless.sh" "$name" "$1" "${2:-1920x1080}" > "$dir/sway.log" 2>&1 &)
    for _ in $(seq 1 40); do [ -S "$SWAYSOCK" ] && swaymsg -q -t get_version 2>/dev/null && break; sleep 0.25; done
    [ -d "$data" ] || "$bin" --seed "$data"
    ;;
  app)
    swaymsg -q exec "env $* SHARD_TRAY=0 SHARD_LOG=info $bin --data-dir $data > $dir/app.log 2>&1"
    ;;
  x11app)
    swaymsg -q exec "env -u WAYLAND_DISPLAY $* SHARD_TRAY=0 SHARD_LOG=info $bin --data-dir $data > $dir/app.log 2>&1"
    ;;
  shot) inside "grim $1" ;;
  msg) swaymsg "$@" ;;
  in) inside "$1" ;;
  pids) swaymsg -t get_tree | python3 -c '
import json, sys
def w(n):
    if n.get("pid"): print(n["pid"])
    for c in n.get("nodes", []) + n.get("floating_nodes", []): w(c)
w(json.load(sys.stdin))' ;;
  kill) # closing the window asks for confirmation: it is killed by pid
    for p in $("$0" "$name" pids); do kill "$p" 2>/dev/null || true; done; sleep 0.5 ;;
  ptr-start) # persistent virtual pointer (vpointer.py), commands through a FIFO
    [ -p "$dir/ptr.fifo" ] || mkfifo "$dir/ptr.fifo"
    pgrep -f "vpointer.py $dir/ptr.fifo" >/dev/null && exit 0
    read -r ow oh < <(swaymsg -t get_outputs | python3 -c 'import json,sys; r=json.load(sys.stdin)[0]["rect"]; print(r["width"], r["height"])')
    swaymsg -q exec "F6_PROTO=$F6/proto python3 $here/vpointer.py $dir/ptr.fifo $ow $oh > $dir/ptr.log 2>&1"
    sleep 1; cat "$dir/ptr.log" ;;
  ptr) echo "$*" > "$dir/ptr.fifo"; sleep 0.05 ;;
  stop) swaymsg -q exit || true ;;
esac
