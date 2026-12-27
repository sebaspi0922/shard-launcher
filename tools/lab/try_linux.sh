#!/bin/bash
# try_linux.sh PYTHON OUT ARGS…: desktop.py with ARGS on an X11 of its own, with a tray and without
# touching the session. OUT is removed first.
set -euo pipefail
here=$(dirname "$(realpath "$0")"); python=$1 out=$2; shift 2
rm -rf "$out"; mkdir -p "$(dirname "$out")"
sock=$(mktemp -d /tmp/lab.XXXX) n=$((RANDOM % 100 + 100))
Xvnc ":$n" -geometry 1280x800 -depth 24 -SecurityTypes None -rfbport -1 -rfbunixpath "$sock/vnc" > "$sock/x.log" 2>&1 & xvnc=$!
trap 'kill $xvnc; rm -rf "$sock"' EXIT
# Without the keyring of the person: only the accessibility starts by itself on this bus.
mkdir "$sock/services"; cp /usr/share/dbus-1/services/org.a11y.*.service "$sock/services"
cat > "$sock/bus.conf" <<XML
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:dir=$sock</listen><servicedir>$sock/services</servicedir>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
XML
sleep 2
env -u WAYLAND_DISPLAY DISPLAY=":$n" SLINT_SCALE_FACTOR=1 dbus-run-session --config-file="$sock/bus.conf" -- bash -c '
  python3 "$0/../slint/sni-watcher.py" & watcher=$!
  gdbus call --session -d org.a11y.Bus -o /org/a11y/bus -m org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled "<true>" > /dev/null || true
  gdbus wait --session --timeout 9 org.kde.StatusNotifierWatcher
  python=$1; shift; r=0; "$python" "$0/desktop.py" "$@" || r=$?; kill $watcher; exit $r' "$here" "$python" "$@" --out "$out"
