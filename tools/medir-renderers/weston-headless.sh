#!/usr/bin/env bash
# Weston headless (no necesita sesión ni pantalla) a 144 Hz. Por defecto con
# el renderer GL, que usa la GPU: sirve para medir con la GPU real sin tocar
# la sesión gráfica de nadie.
#
#   tools/medir-renderers/weston-headless.sh SOCKET [ancho alto]
#
# Variables:
#   WESTON_RENDERER   gl (por defecto) o pixman (por CPU, sin GPU ni EGL).
#   WESTON_XWAYLAND   1 arranca también Xwayland (para xdotool, glxinfo o
#                     juegos X11); el `:N` que toma sale en el log de weston
#                     («xwayland: … display :N» o «DISPLAY=:N»).
#
# Usa el `weston` del sistema. Si no está instalado y no hay permiso para
# instalarlo, baja el paquete, verifica su firma y extráelo en una carpeta;
# después pasa esa carpeta en WESTON_ROOT (p. ej. en Arch:
# `bsdtar -xf weston-*.pkg.tar.zst -C raiz` tras `gpg --verify` con el
# llavero de pacman).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
sock=$1 w=${2:-1920} h=${3:-1080}
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
unset DISPLAY WAYLAND_DISPLAY
weston=weston
if [ -n "${WESTON_ROOT:-}" ]; then
    R=$WESTON_ROOT lw=$WESTON_ROOT/usr/lib/libweston-15 lx=$WESTON_ROOT/usr/lib/weston
    weston=$R/usr/bin/weston
    export LD_LIBRARY_PATH=$R/usr/lib:$lx
    export WESTON_MODULE_MAP="headless-backend.so=$lw/headless-backend.so;gl-renderer.so=$lw/gl-renderer.so;desktop-shell.so=$lx/desktop-shell.so;weston-desktop-shell=$lx/weston-desktop-shell"
fi
ini=${TMPDIR:-/tmp}/weston-$sock.ini
cat > "$ini" <<EOF
[core]
idle-time=0
[shell]
panel-position=none
animation=none
startup-animation=none
close-animation=none
focus-animation=none
EOF
renderer=${WESTON_RENDERER:-gl}
case $renderer in gl|pixman) ;; *) echo "WESTON_RENDERER debe ser gl o pixman, no «$renderer»" >&2; exit 2 ;; esac
extra=()
[ "${WESTON_XWAYLAND:-0}" = 1 ] && extra+=(--xwayland)
exec "$weston" --config="$ini" --socket="$sock" --backend=headless --renderer="$renderer" \
    --width="$w" --height="$h" --refresh-rate=144000 --shell=desktop ${extra[@]+"${extra[@]}"}
