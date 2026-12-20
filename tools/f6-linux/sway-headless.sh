#!/usr/bin/env bash
# Own headless sway (without touching any session), with the given scale.
#   sway-headless.sh NOMBRE ESCALA [ANCHOxALTO]
# Leaves the sway socket in $XDG_RUNTIME_DIR/f6-NOMBRE.swaysock and the Wayland
# one in $XDG_RUNTIME_DIR/f6-NOMBRE.wl (link).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export F6=${F6:-$HOME/f6-tools}
source "$here/env.sh"
name=$1 scale=$2 mode=${3:-1920x1080}
dir=$F6/run/$name
mkdir -p "$dir"
cat > "$dir/config" <<EOF
output HEADLESS-1 mode $mode scale $scale bg #202020 solid_color
default_border none
focus_follows_mouse no
# Floating: in tiling mode sway ignores the resize requested by the app.
for_window [app_id=".*"] floating enable
for_window [class=".*"] floating enable
xwayland enable
seat seat0 xcursor_theme default 24
input type:keyboard {
    xkb_layout us
    xkb_variant intl
}
EOF
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=1
export SWAYSOCK=$XDG_RUNTIME_DIR/f6-$name.swaysock
unset DISPLAY WAYLAND_DISPLAY
exec sway -c "$dir/config"
