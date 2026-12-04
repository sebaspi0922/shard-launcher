#!/usr/bin/env bash
set -euo pipefail
version=${SHARD_VERSION:?}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/dmg/Shard.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist

for target in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$target"
    cargo build --locked --release -p shard-ui --target "$target"
done
lipo -create target/{aarch64,x86_64}-apple-darwin/release/shard-ui -output "$app/Contents/MacOS/shard-ui"
lipo "$app/Contents/MacOS/shard-ui" -verify_arch arm64 x86_64
install -m644 LICENSE "$app/Contents/Resources/LICENSE"

mkdir "$work/Shard.iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" ui/img/shard-512.png --out "$work/Shard.iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" ui/img/shard-512.png --out "$work/Shard.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$work/Shard.iconset" -o "$app/Contents/Resources/Shard.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "https://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>shard-ui</string>
  <key>CFBundleIdentifier</key><string>dev.shard.Shard</string>
  <key>CFBundleName</key><string>Shard</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleIconFile</key><string>Shard.icns</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
# Apple Silicon necesita una firma ad hoc para arrancar. No usa Developer ID.
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ln -s /Applications "$work/dmg/Applications"
# Tamaño explícito: calculado por hdiutil a veces se queda corto en los runners
# («No space left on device»).
size_mb=$(( $(du -sm "$work/dmg" | cut -f1) + 20 ))
hdiutil create -volname Shard -srcfolder "$work/dmg" -size "${size_mb}m" -format UDZO "dist/Shard-$version-macos-universal.dmg"
hdiutil verify "dist/Shard-$version-macos-universal.dmg"
