#!/usr/bin/env bash
set -euo pipefail
version=${SHARD_VERSION:?}
# Info.plist only accepts numbers: the pre-release (`-beta.1`) goes in the
# DMG name, not in the bundle version.
bundle_version=${version%%-*}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/dmg/Shard.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist

for target in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$target"
    cargo build --locked --release -p shard-ui -p lcore --target "$target"
done
# The app (shard-ui) and the CLI (shard), both universal.
for bin in shard-ui shard; do
    lipo -create target/{aarch64,x86_64}-apple-darwin/release/"$bin" -output "$app/Contents/MacOS/$bin"
    lipo "$app/Contents/MacOS/$bin" -verify_arch arm64 x86_64
done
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
  <key>CFBundleShortVersionString</key><string>$bundle_version</string>
  <key>CFBundleVersion</key><string>$bundle_version</string>
  <key>CFBundleIconFile</key><string>Shard.icns</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
# Apple Silicon needs an ad hoc signature to start. It does not use a Developer ID.
# The CLI is signed before the app: the app's signature does not sign other
# executables in Contents/MacOS and --strict would fail with an unsigned one. No
# --deep, which signs blindly whatever it finds.
codesign --force --sign - "$app/Contents/MacOS/shard"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ln -s /Applications "$work/dmg/Applications"
# Explicit size: the one computed by hdiutil sometimes falls short on the runners
# ("No space left on device"), and a fixed 20 MB on top of `du` was not enough
# either (#458): the volume's file system takes more the bigger the app is.
# UDZO compresses the free space, so the margin does not enlarge the DMG.
size_mb=$(( $(du -sm "$work/dmg" | cut -f1) * 5 / 4 + 64 ))
hdiutil create -volname Shard -srcfolder "$work/dmg" -size "${size_mb}m" -format UDZO "dist/Shard-$version-macos-universal.dmg"
hdiutil verify "dist/Shard-$version-macos-universal.dmg"
