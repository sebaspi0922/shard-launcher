#!/usr/bin/env bash
# Tests the .deb on clean Debian and Ubuntu systems (docker), with nothing installed but what
# apt brings for it. On each one, with sample data in the home folder of a normal user:
#   - apt installs an older version and then updates it;
#   - `shard` answers and the app reaches its first frame, on a display from outside;
#   - it can be updated with the app open;
#   - removing and purging it leaves nothing of the package, and the home folder as it was.
# The older version is SMOKE_OLD=<.deb> or, without it, the same package with a lower number.
# SMOKE_SHOTS=DIR saves there a screenshot of each system (needs ImageMagick).
# Usage: smoke-deb.sh <.deb> [image...]
set -euo pipefail
deb=$(realpath "${1:?path to the .deb}")
shift
[[ $# -gt 0 ]] || set -- debian:13 ubuntu:24.04 ubuntu:26.04
version=$(dpkg-deb -f "$deb" Version)
work=$(mktemp -d)
box=
xvfb=
cleanup() {
    [[ -n "$box" ]] && docker rm -f "$box" > /dev/null 2>&1
    [[ -n "$xvfb" ]] && kill "$xvfb" 2> /dev/null
    rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "FAIL: $image: $*" >&2; exit 1; }

chmod 755 "$work"
mkdir "$work/debs"
cp "$deb" "$work/debs/new.deb"
if [[ -n "${SMOKE_OLD-}" ]]; then
    cp "$SMOKE_OLD" "$work/debs/old.deb"
else
    dpkg-deb -R "$deb" "$work/old"
    sed -i 's/^Version: .*/Version: 0.0.1/' "$work/old/DEBIAN/control"
    dpkg-deb --root-owner-group -Zxz -z1 -b "$work/old" "$work/debs/old.deb" > /dev/null
fi
old=$(dpkg-deb -f "$work/debs/old.deb" Version)
chmod 644 "$work"/debs/*

n=99
while [[ -e /tmp/.X11-unix/X$n ]]; do n=$((n + 1)); done
Xvfb ":$n" -nolisten tcp -ac -screen 0 1280x800x24 > "$work/xvfb.log" 2>&1 &
xvfb=$!
for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X$n ]] && break; sleep 0.2; done
[[ -S /tmp/.X11-unix/X$n ]] || { cat "$work/xvfb.log"; echo "Xvfb did not start" >&2; exit 1; }

root() { docker exec -e DEBIAN_FRONTEND=noninteractive "$box" "$@"; }
user() { docker exec -u ana -w /home/ana -e HOME=/home/ana -e DISPLAY=":$n" -e SHARD_TRAY=0 "$box" "$@"; }
# Recommended packages are left out: with the declared dependencies alone it has to work.
apt() { root apt-get -y -qq --no-install-recommends "$@" > "$work/apt.log" 2>&1 || { cat "$work/apt.log" >&2; fail "apt-get $*"; }; }
installed() { root dpkg-query -W -f '${Version}' shard-launcher; }
# Every path of the home folder, with its permissions, its date and its contents.
home() { root sh -c 'cd /home/ana && find . -printf "%p %m %u %T@ %l\n" | sort && find . -type f -exec sha256sum {} + | sort'; }

for image in "$@"; do
    docker pull -q "$image" > /dev/null
    box=$(docker run -d --init -v "$work/debs:/debs:ro" -v /tmp/.X11-unix:/tmp/.X11-unix "$image" sleep infinity)
    root useradd -m ana
    apt update

    apt install /debs/old.deb
    [[ $(installed) == "$old" ]] || fail "the old version is not installed"
    files=$(root dpkg -L shard-launcher)
    user shard-ui --seed /home/ana/.local/share/shard
    [[ $(user shard --json instance list) == *'"id"'* ]] || fail "no sample instances"
    home > "$work/before"
    apt install /debs/new.deb
    [[ $(installed) == "$version" ]] || fail "apt did not update to $version"
    home | diff "$work/before" - || fail "updating changed the home folder"

    user shard --version
    user sh -c 'echo $$ > /tmp/shard.pid; SHARD_TIMING=1 exec shard-ui' > "$work/app.log" 2>&1 &
    for _ in $(seq 60); do grep -q '^SHARD_FIRST_FRAME ' "$work/app.log" && break; sleep 0.5; done
    grep '^SHARD_FIRST_FRAME ' "$work/app.log" || { cat "$work/app.log" >&2; fail "the window did not open"; }
    if [[ -n "${SMOKE_SHOTS-}" ]]; then
        sleep 3
        mkdir -p "$SMOKE_SHOTS"
        import -display ":$n" -window root "$SMOKE_SHOTS/${image//[:\/]/-}.png"
    fi
    apt install --reinstall /debs/new.deb
    user sh -c 'kill -0 "$(cat /tmp/shard.pid)"' || fail "the app closed when it was updated"
    user sh -c 'kill "$(cat /tmp/shard.pid)"'
    wait $! || true

    home > "$work/before"
    for action in remove purge; do
        [[ $action == remove ]] || apt install /debs/new.deb
        apt "$action" shard-launcher
        home | diff "$work/before" - || fail "$action changed the home folder"
        while read -r f; do
            if [[ $f == *[sS]hard* ]] && root test -e "$f"; then fail "$action left $f"; fi
        done <<< "$files"
    done
    echo "$image, $(root ldd --version | sed -n 1p): OK"
    docker rm -f "$box" > /dev/null
    box=
done
echo "smoke-deb: OK"
