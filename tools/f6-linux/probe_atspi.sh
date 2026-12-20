#!/usr/bin/env bash
# AT-SPI tree of Shard in session NOMBRE (as Orca would see it).
#   probe_atspi.sh NOMBRE SALIDA.json
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export F6=${F6:-$HOME/f6-tools}
cd "$here"
n=$1 out=$2
# What a screen reader does on startup: enable accessibility.
./run.sh "$n" in "dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus org.freedesktop.DBus.Properties.Set string:org.a11y.Status string:IsEnabled variant:boolean:true; dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus org.freedesktop.DBus.Properties.Set string:org.a11y.Status string:ScreenReaderEnabled variant:boolean:true" >/dev/null
./run.sh "$n" kill
./run.sh "$n" app
sleep 4
./run.sh "$n" in "python3 $here/atspi_dump.py $out shard"
