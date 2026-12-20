#!/usr/bin/env bash
set -euo pipefail
name="Shard-${SHARD_VERSION:?}-linux-x86_64"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bundle="$work/$name"
mkdir -p "$bundle" dist
install -m755 target/release/shard-ui "$bundle/shard-ui"
install -m755 target/release/shard "$bundle/shard"
install -m644 LICENSE "$bundle/LICENSE"
tar -C "$work" -czf "dist/$name.tar.gz" "$name"

app="$work/Shard.AppDir"
install -Dm755 "$bundle/shard-ui" "$app/usr/bin/shard-ui"
install -Dm755 "$bundle/shard" "$app/usr/bin/shard"
install -Dm644 LICENSE "$app/usr/share/licenses/shard/LICENSE"
install -Dm644 ui/img/shard-512.png "$app/usr/share/icons/hicolor/512x512/apps/dev.shard.Shard.png"
ln -s usr/share/icons/hicolor/512x512/apps/dev.shard.Shard.png "$app/dev.shard.Shard.png"
ln -s dev.shard.Shard.png "$app/.DirIcon"
cat > "$app/dev.shard.Shard.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Shard
Exec=shard-ui
Icon=dev.shard.Shard
Categories=Game;
Terminal=false
StartupWMClass=dev.shard.Shard
DESKTOP
install -Dm644 "$app/dev.shard.Shard.desktop" "$app/usr/share/applications/dev.shard.Shard.desktop"
# The AppImage opens the UI except with `--cli` in front or if it is called through a link
# named `shard` (ARGV0 is set by the runtime). An AppImage renamed to `shard`
# still opens the UI: its name is that of $APPIMAGE (restart after updating
# and autostart launch it through that path).
# Before exec, for both, glibc: with one older than the binaries require, the loader
# aborts before main (in English and, from the desktop, with nothing visible).
# The minimum comes from the binaries themselves.
# The CLI only warns on stderr and exits with 127, like the loader: a dialog
# would leave the script waiting and 3 is "does not exist" in docs/cli-json.md.
glibc=$(readelf -V --wide "$bundle/shard-ui" "$bundle/shard" | grep -o 'GLIBC_[0-9]*\.[0-9]*' | sed 's/GLIBC_//' | sort -uV | tail -n1)
[[ "$glibc" =~ ^2\.[0-9]+$ ]] || { echo "minimum glibc unreadable: \"$glibc\"" >&2; exit 1; }
cat > "$app/AppRun" <<'APPRUN'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
bin=shard-ui
if [ "${1-}" = --cli ]; then
    shift
    bin=shard
else
    name=${ARGV0##*/}
    if [ "$name" = shard ] && [ "$name" != "${APPIMAGE##*/}" ]; then
        bin=shard
    fi
fi
min=@GLIBC@
v=$(getconf GNU_LIBC_VERSION 2>/dev/null | sed -n 's/^glibc \([0-9]*\.[0-9]*\).*/\1/p')
if [ -n "$v" ] && [ "${v%%.*}" -eq 2 ] && [ "${v#*.}" -lt "${min#*.}" ]; then
    msg="Shard necesita glibc $min o más nueva y este sistema tiene la $v: actualiza la distribución."
    echo "$msg" >&2
    [ "$bin" = shard ] && exit 127
    if [ -n "${DISPLAY-}${WAYLAND_DISPLAY-}" ]; then
        zenity --error --no-wrap --no-markup --title=Shard --text="$msg" 2>/dev/null ||
            kdialog --title Shard --error "$msg" 2>/dev/null ||
            notify-send -u critical -a Shard Shard "$msg" 2>/dev/null ||
            xmessage -center "$msg" 2>/dev/null
    fi
    exit 3
fi
exec "$here/usr/bin/$bin" "$@"
APPRUN
sed -i "s/@GLIBC@/$glibc/" "$app/AppRun"
chmod +x "$app/AppRun"

tool="$work/appimagetool"
curl --fail --silent --show-error --location --retry 3 \
    https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
    --output "$tool"
chmod +x "$tool"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "$app" "dist/$name.AppImage"
