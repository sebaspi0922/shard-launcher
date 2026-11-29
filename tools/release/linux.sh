#!/usr/bin/env bash
set -euo pipefail
name="Shard-${SHARD_VERSION:?}-linux-x86_64"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bundle="$work/$name"
mkdir -p "$bundle" dist
install -m755 target/release/shard-ui "$bundle/shard-ui"
install -m644 LICENSE "$bundle/LICENSE"
tar -C "$work" -czf "dist/$name.tar.gz" "$name"

app="$work/Shard.AppDir"
install -Dm755 "$bundle/shard-ui" "$app/usr/bin/shard-ui"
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
DESKTOP
install -Dm644 "$app/dev.shard.Shard.desktop" "$app/usr/share/applications/dev.shard.Shard.desktop"
cat > "$app/AppRun" <<'APPRUN'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/shard-ui" "$@"
APPRUN
chmod +x "$app/AppRun"

tool="$work/appimagetool"
curl --fail --silent --show-error --location --retry 3 \
    https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
    --output "$tool"
chmod +x "$tool"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "$app" "dist/$name.AppImage"
