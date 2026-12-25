#!/usr/bin/env bash
# Debian and Ubuntu package (amd64) with the app and the CLI, from target/release.
# It has no installation scripts: dpkg only puts and removes the files listed here, and the
# menu and icon caches are updated by the system's triggers. It never touches a home folder.
# `Package::detect` (core/src/update.rs) finds the package by its name.
set -euo pipefail
name="Shard-${SHARD_VERSION:?}-linux-x86_64"
# 0.2.1-beta.1 goes before 0.2.1: for dpkg that is a tilde.
version=${SHARD_VERSION/-/\~}
maintainer='Sebaspi <sebaspi0922@users.noreply.github.com>'
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root="$work/shard-launcher"
doc="$root/usr/share/doc/shard-launcher"
SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}
export SOURCE_DATE_EPOCH

install -Dm755 -t "$root/usr/bin" target/release/shard-ui target/release/shard
strip --strip-unneeded "$root"/usr/bin/*
install -Dm644 ui/img/shard-512.png "$root/usr/share/icons/hicolor/512x512/apps/dev.shard.Shard.png"
install -d "$root/usr/share/applications" "$doc" "$root/DEBIAN" dist
cat > "$root/usr/share/applications/dev.shard.Shard.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Shard
GenericName=Minecraft Launcher
GenericName[es]=Launcher de Minecraft
Comment=Play Minecraft Java and Bedrock, with mods and modpacks
Comment[es]=Juega a Minecraft Java y Bedrock, con mods y modpacks
Exec=shard-ui
Icon=dev.shard.Shard
Categories=Game;
Keywords=minecraft;launcher;mods;modpack;
Terminal=false
StartupWMClass=dev.shard.Shard
DESKTOP

# Licenses, in Debian's format. The fonts are inside the app and the OFL goes with them in full.
{
    cat <<COPYRIGHT
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: Shard
Source: https://github.com/sebaspi0922/shard-launcher
Comment: Shard is not an official Minecraft product.
 The Rust libraries it is built from, on every system, are in rust-crates.gz with
 their licenses.

Files: *
Copyright: 2026 Shard contributors
License: GPL-3.0-only

Files: ui/fonts/Inter*
Copyright: $(sed -n '1s/^Copyright (c) //p' ui/fonts/Inter-LICENSE.txt)
License: OFL-1.1

Files: ui/fonts/JetBrainsMono*
Copyright: $(sed -n '1s/^Copyright //p' ui/fonts/JetBrainsMono-OFL.txt)
License: OFL-1.1

Files: ui/fonts/ShardIcons*
Copyright: Google LLC (Material Symbols)
License: Apache-2.0

License: GPL-3.0-only
 This program is free software: you can redistribute it and/or modify it under the
 terms of the GNU General Public License, version 3, as published by the Free
 Software Foundation.
 .
 It is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY;
 without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR
 PURPOSE.
 .
 On Debian systems, the full text is in /usr/share/common-licenses/GPL-3.

License: Apache-2.0
 On Debian systems, the full text is in /usr/share/common-licenses/Apache-2.0.

License: OFL-1.1
COPYRIGHT
    sed -n '/^SIL OPEN FONT LICENSE/,$p' ui/fonts/Inter-LICENSE.txt | sed 's/^$/./; s/^/ /'
} > "$doc/copyright"
python3 tools/licencias.py --todas > "$work/rust-crates"
gzip -9n < "$work/rust-crates" > "$doc/rust-crates.gz"
gzip -9n > "$doc/changelog.gz" <<CHANGELOG
shard-launcher ($version) stable; urgency=medium

  * https://github.com/sebaspi0922/shard-launcher/releases/tag/v$SHARD_VERSION

 -- $maintainer  $(date -uRd "@$SOURCE_DATE_EPOCH")
CHANGELOG

# What the programs link: dpkg-shlibdeps reads it from them, with the glibc they need.
mkdir "$work/debian"
echo 'Source: shard-launcher' > "$work/debian/control"
linked=$(cd "$work" && dpkg-shlibdeps -O "$root"/usr/bin/* | sed -n 's/^shlibs:Depends=//p')
[[ "$linked" == *"libc6 (>= "* ]] || { echo "dependencies unreadable: \"$linked\"" >&2; exit 1; }
# What they open with dlopen, which dpkg-shlibdeps does not see: the libraries of X11 and
# Wayland that ui/src/libs_linux.rs asks for (ui/tests/desktop_appimage.rs compares them),
# libxcb and the D-Bus of the file picker. Without ca-certificates there is no HTTPS.
opened="libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libdbus-1-3"
cat > "$root/DEBIAN/control" <<CONTROL
Package: shard-launcher
Version: $version
Architecture: amd64
Maintainer: $maintainer
Installed-Size: $(du -k --apparent-size -s "$root/usr" | cut -f1)
Depends: $linked, $opened, ca-certificates
Recommends: libfontconfig1, libgl1, xdg-desktop-portal, xdg-utils
Suggests: gnome-keyring
Section: games
Priority: optional
Homepage: https://shardlauncher.com
Description: Minecraft launcher for Java and Bedrock
 Shard keeps Minecraft Java and Bedrock instances in one place, with mods,
 modpacks and shaders, and a Doctor that finds what crashed the game and
 offers the fix.
 .
 It includes the shard command, for the terminal and for AI agents.
 .
 Shard is not an official Minecraft product. It is not approved by or
 associated with Mojang or Microsoft.
CONTROL
# With SHARD_ADD_REPO=on, the package also sets up our apt repository, so the system updates Shard
# (docs/linux-repo.md). It is a plain configuration file and no script touches it: whoever deletes
# it or turns it off doesn't get it back, and `purge` removes it. Without the public key it is left
# out, and the release goes on.
if [[ "${SHARD_ADD_REPO-}" == on ]]; then
    source=etc/apt/sources.list.d/shard-launcher.sources
    install -d "$root/${source%/*}"
    if bash "$(dirname "$0")/linux-repo-source.sh" apt > "$root/$source"; then
        echo "/$source" > "$root/DEBIAN/conffiles"
    else
        rm -r "$root/etc"
        echo "::warning::the .deb goes without the apt repository"
    fi
fi
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$root/DEBIAN/md5sums"
chmod -R u=rwX,go=rX "$root"
# xz: every dpkg reads it; the zstd that Ubuntu uses by default, only the recent ones.
dpkg-deb --root-owner-group -Zxz -b "$root" "dist/$name.deb"
dpkg-deb -I "dist/$name.deb"
