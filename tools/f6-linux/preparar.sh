#!/usr/bin/env bash
# Baja y extrae sin sudo (Debian 13) lo que usan las pruebas de la fase 6 en
# Linux: sway/Xwayland headless, grim, wtype, pyatspi y pywayland, y genera
# el protocolo del puntero virtual. Todo queda en $F6 (por defecto ~/f6-tools).
#
#   tools/f6-linux/preparar.sh
#
# weston, xdotool, ImageMagick y el bus de accesibilidad (at-spi2-core) se
# toman del sistema.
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
# Datos de ejemplo (las instancias de las escenas).
bin=${SHARD_BIN:-$here/../../target/release/shard-ui}
[ -d "$F6/data" ] || "$bin" --seed "$F6/data"
echo "listo en $F6"
