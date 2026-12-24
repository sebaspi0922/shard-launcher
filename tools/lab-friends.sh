#!/usr/bin/env bash
# LAB: two Shards on this computer, Ana's and Beto's, to try the friends prototype.
#
#   tools/lab-friends.sh [a|b] [es|en]     a = list (default), b = table
#
# Each one has its own data folder, keyring and D-Bus session, all inside a temporary folder that
# is deleted when both windows close: nothing of yours is read or changed. The accounts are
# invented and the game is simulated (a script), so it opens no Minecraft. The relay runs here too,
# so what the friends send does not go out (LAB_PUBLIC_RELAYS=1 uses the public ones); Shard itself
# still asks Modrinth about the mods of the instance.
#
# Linux only. It needs dbus-run-session, gnome-keyring-daemon and, to see the simulated game,
# xmessage.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
design=${1:-a}; lang=${2:-es}
case $design/$lang in [ab]/es | [ab]/en) ;; *) sed -n '2,14p' "$0"; exit 2 ;; esac
for c in dbus-run-session gnome-keyring-daemon; do
  command -v $c >/dev/null || { echo "missing: $c" >&2; exit 1; }
done

if [ -z "${LAB_BIN:-}" ]; then
  (cd "$root" && cargo build --locked -p shard-ui --bin shard-ui \
    && cargo build --locked -p lcore --example lab_friends_seed \
    && cargo build --locked -p shard-friends --example lab_relay)
fi
bin=${LAB_BIN:-${CARGO_TARGET_DIR:-$root/target}/debug}
lab=$(mktemp -d "${TMPDIR:-/tmp}/shard-friends.XXXXXX")
relay=
trap '[ -z "$relay" ] || kill "$relay" 2>/dev/null; rm -rf "$lab"' EXIT
echo "data in $lab"

if [ -z "${LAB_PUBLIC_RELAYS:-}" ]; then
  "$bin/examples/lab_relay" 3340 >"$lab/relay.log" 2>&1 & relay=$!
  export SHARD_FRIENDS_RELAY=http://127.0.0.1:3340
fi
export SHARD_FRIENDS_DESIGN=$design
# Absolute, because each Shard gets a runtime folder of its own.
if [ -n "${WAYLAND_DISPLAY:-}" ] && [ "${WAYLAND_DISPLAY#/}" = "$WAYLAND_DISPLAY" ]; then
  export WAYLAND_DISPLAY=$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY
fi
export XAUTHORITY=${XAUTHORITY:-$HOME/.Xauthority}

open_shard() { # name, instance
  local home=$lab/$1
  mkdir -p "$home/run" && chmod 700 "$home/run"
  env -u DBUS_SESSION_BUS_ADDRESS HOME="$home" XDG_RUNTIME_DIR="$home/run" \
    XDG_DATA_HOME="$home/share" XDG_CONFIG_HOME="$home/config" XDG_CACHE_HOME="$home/cache" \
    dbus-run-session -- bash -c '
      set -e
      printf lab | gnome-keyring-daemon --unlock --components=secrets >/dev/null 2>&1
      "$1/examples/lab_friends_seed" "$HOME/data" "$2" "$3" "$4" >"$HOME/instance"
      "$1/shard-ui" --data-dir "$HOME/data"
    ' lab "$bin" "$1" "$2" "$lang" >"$home/log" 2>&1
}
[ "$lang" = es ] && worlds=("Survival del finde" "Fabric tranquilo") \
  || worlds=("Weekend survival" "Quiet Fabric")
open_shard Ana "${worlds[0]}" & a=$!
open_shard Beto "${worlds[1]}" & b=$!
wait $a || tail -5 "$lab/Ana/log"
wait $b || tail -5 "$lab/Beto/log"
