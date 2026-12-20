#!/usr/bin/env bash
# Headless Weston (desktop with a real maximize): presses "Maximizar" through
# AT-SPI and captures with weston-screenshooter.
#   weston_max.sh SALIDA_DIR
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export F6=${F6:-$HOME/f6-tools}
out=$1
mkdir -p "$out"
dir=$F6/run/weston
mkdir -p "$dir"
export XDG_RUNTIME_DIR=$dir/xdg
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
source "$here/env.sh"
bin=${SHARD_BIN:-$here/../../target/release/shard-ui}
cat > "$dir/inner.sh" <<EOF
set -x
cd "$out"
weston --backend=headless --renderer=pixman --width=1600 --height=900 --socket=f6w --debug --idle-time=0 > "$dir/weston.log" 2>&1 &
sleep 2
export WAYLAND_DISPLAY=f6w
dbus-send --session --dest=org.a11y.Bus /org/a11y/bus org.freedesktop.DBus.Properties.Set string:org.a11y.Status string:IsEnabled variant:boolean:true
SHARD_TRAY=0 "$bin" --data-dir "$F6/data" > "$dir/app.log" 2>&1 &
app=\$!
sleep 4
weston-screenshooter; ls
python3 - <<'PY'
import time, pyatspi
d = pyatspi.Registry.getDesktop(0)
app = next(d.getChildAtIndex(i) for i in range(d.childCount) if "shard" in (d.getChildAtIndex(i).name or ""))
def find(a, name):
    if a.name == name and a.getRoleName() == "button": return a
    for j in range(a.childCount):
        r = find(a.getChildAtIndex(j), name)
        if r: return r
b = find(app, "Maximizar")
print("Maximizar:", b is not None)
b.queryAction().doAction(0)
time.sleep(2)
print("ahora:", "Restaurar" if find(app, "Restaurar") else "sigue Maximizar")
PY
weston-screenshooter; ls
kill \$app
kill %1
EOF
dbus-run-session -- bash "$dir/inner.sh" 2>&1 | tail -20
