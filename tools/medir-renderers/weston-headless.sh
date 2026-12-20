#!/usr/bin/env bash
# Headless Weston (needs no session or screen) at 144 Hz. By default with
# the GL renderer, which uses the GPU: useful to measure with the real GPU without touching
# anyone's graphical session.
#
#   tools/medir-renderers/weston-headless.sh SOCKET [ancho alto]
#
# Variables:
#   WESTON_RENDERER   gl (default) or pixman (CPU, no GPU or EGL).
#   WESTON_XWAYLAND   1 also starts Xwayland (for xdotool, glxinfo or
#                     X11 games); the `:N` it takes appears in the weston log
#                     ("xwayland: ... display :N" or "DISPLAY=:N").
#
# Uses the system `weston`. If it is not installed and there is no permission to
# install it, download the package, verify its signature and extract it into a folder;
# then pass that folder in WESTON_ROOT (e.g. on Arch:
# `bsdtar -xf weston-*.pkg.tar.zst -C raiz` after `gpg --verify` with the
# pacman keyring).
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
case $renderer in gl|pixman) ;; *) echo "WESTON_RENDERER must be gl or pixman, not \"$renderer\"" >&2; exit 2 ;; esac
extra=()
[ "${WESTON_XWAYLAND:-0}" = 1 ] && extra+=(--xwayland)
exec "$weston" --config="$ini" --socket="$sock" --backend=headless --renderer="$renderer" \
    --width="$w" --height="$h" --refresh-rate=144000 --shell=desktop ${extra[@]+"${extra[@]}"}
