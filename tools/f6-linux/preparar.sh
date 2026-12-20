#!/usr/bin/env bash
# Downloads and extracts without sudo (Debian 13) what the phase 6 tests use on
# Linux: sway/Xwayland headless, grim, wtype, pyatspi and pywayland, and generates
# the virtual pointer protocol. Everything stays in $F6 (default ~/f6-tools).
#
#   tools/f6-linux/preparar.sh
#
# weston, xdotool, ImageMagick and the accessibility bus (at-spi2-core) are
# taken from the system.
set -euo pipefail
export F6=${F6:-$HOME/f6-tools}
mkdir -p "$F6/debs" "$F6/root" "$F6/proto/f6proto"
cd "$F6/debs"
for p in sway libwlroots-0.18 libliftoff0 libxcb-render-util0 libxcb-xinput0 libxcb-ewmh2 \
    libxcb-icccm4 libxcb-res0 libxcb-errors0 swaybg xwayland grim wtype wlrctl \
    gir1.2-atspi-2.0 python3-pyatspi python3-pywayland; do
  apt-get download "$p" >/dev/null
done
for d in *.deb; do dpkg -x "$d" "$F6/root"; done
here=$(cd "$(dirname "$0")" && pwd)
source "$here/env.sh"
cd "$F6/proto"
curl -sfLO https://gitlab.freedesktop.org/wlroots/wlr-protocols/-/raw/master/unstable/wlr-virtual-pointer-unstable-v1.xml
python3 -m pywayland.scanner -i /usr/share/wayland/wayland.xml wlr-virtual-pointer-unstable-v1.xml -o f6proto
touch f6proto/__init__.py
# Sample data (the instances of the scenes).
bin=${SHARD_BIN:-$here/../../target/release/shard-ui}
[ -d "$F6/data" ] || "$bin" --seed "$F6/data"
echo "listo en $F6"
