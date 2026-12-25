#!/usr/bin/env bash
# Fedora package (x86_64) with the same files as the .deb (tools/release/deb.sh), which has to be
# built first. It has no scripts either: the menu and icon caches are updated by the system's
# triggers. `Package::detect` (core/src/update.rs) finds the package by its license folder.
# Usage: rpm.sh [<.deb> <.rpm>]
set -euo pipefail
name="dist/Shard-${SHARD_VERSION:-}-linux-x86_64"
deb=${1:-$name.deb}
rpm=${2:-$name.rpm}
# 0.2.1~beta.1 goes before 0.2.1 in rpm too.
version=$(dpkg-deb -f "$deb" Version)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root="$work/root"
licenses="$root/usr/share/licenses/shard-launcher"
SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}
export SOURCE_DATE_EPOCH

dpkg-deb -x "$deb" "$root"
# Fedora has no /usr/share/common-licenses: each license goes in full.
install -Dm644 -t "$licenses" LICENSE ui/fonts/Inter-LICENSE.txt ui/fonts/JetBrainsMono-OFL.txt
install -m644 /usr/share/common-licenses/Apache-2.0 "$licenses/ShardIcons-LICENSE.txt"
mv "$root/usr/share/doc/shard-launcher/rust-crates.gz" "$licenses"
rm -r "$root/usr/share/doc"
# Same as in deb.sh: with SHARD_ADD_REPO=on, our dnf repository and its key.
rm -rf "$root/etc"
repo_files=
if [[ "${SHARD_ADD_REPO-}" == on ]]; then
    install -d "$root/etc/yum.repos.d" "$root/etc/pki/rpm-gpg"
    if bash "$(dirname "$0")/linux-repo-source.sh" dnf > "$root/etc/yum.repos.d/shard-launcher.repo"; then
        install -m644 "${SHARD_REPO_KEY:-$(dirname "$0")/linux-repo.asc}" "$root/etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher"
        repo_files='%config(noreplace) /etc/yum.repos.d/shard-launcher.repo
/etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher'
    else
        rm -r "$root/etc"
        echo "::warning::the .rpm goes without the dnf repository"
    fi
fi

cat > "$work/shard-launcher.spec" <<SPEC
Name: shard-launcher
Version: $version
Release: 1
Summary: Minecraft launcher for Java and Bedrock
License: GPL-3.0-only AND OFL-1.1 AND Apache-2.0
URL: https://shardlauncher.com
Packager: $(dpkg-deb -f "$deb" Maintainer)
# What the programs link, glibc and its version included, is read by rpmbuild from them. This is
# what they open with dlopen, which it does not see: the libraries of X11 and Wayland that
# ui/src/libs_linux.rs asks for (ui/tests/desktop_appimage.rs compares them), libxcb and the
# D-Bus of the file picker. Without ca-certificates there is no HTTPS.
Requires: libX11.so.6()(64bit)
Requires: libX11-xcb.so.1()(64bit)
Requires: libxcb.so.1()(64bit)
Requires: libXcursor.so.1()(64bit)
Requires: libXi.so.6()(64bit)
Requires: libxkbcommon.so.0()(64bit)
Requires: libxkbcommon-x11.so.0()(64bit)
Requires: libwayland-client.so.0()(64bit)
Requires: libdbus-1.so.3()(64bit)
Requires: ca-certificates
Recommends: libfontconfig.so.1()(64bit)
Recommends: libGL.so.1()(64bit)
Recommends: xdg-desktop-portal
Recommends: xdg-utils
Suggests: gnome-keyring

%description
$(dpkg-deb -f "$deb" Description | sed '1d; s/^ //; s/^\.$//')

%install
cp -a $root/. %{buildroot}

%files
%license /usr/share/licenses/shard-launcher
/usr/bin/shard
/usr/bin/shard-ui
/usr/share/applications/dev.shard.Shard.desktop
/usr/share/icons/hicolor/512x512/apps/dev.shard.Shard.png
$repo_files

%changelog
* $(LC_ALL=C date -ud "@$SOURCE_DATE_EPOCH" '+%a %b %d %Y') $(dpkg-deb -f "$deb" Maintainer) - $version-1
- https://github.com/sebaspi0922/shard-launcher/releases/tag/v${version/\~/-}
SPEC
# The programs are already built and stripped: rpmbuild only packs them. The build host, the
# dates and the order do not depend on the machine.
rpmbuild -bb --quiet --target x86_64-linux --buildroot "$work/buildroot" \
    --define "_topdir $work" --define "_rpmdir $work" --define '_rpmfilename out.rpm' \
    --define '_buildhost localhost' --define 'use_source_date_epoch_as_buildtime 1' \
    --define 'clamp_mtime_to_source_date_epoch 1' --define '_build_id_links none' \
    --define 'debug_package %{nil}' --define '__os_install_post %{nil}' \
    --define '_binary_payload w19.zstdio' \
    "$work/shard-launcher.spec"
requires=$(rpm -qp --requires "$work/out.rpm")
[[ "$requires" == *'libc.so.6(GLIBC_'* ]] || { echo "dependencies unreadable: \"$requires\"" >&2; exit 1; }
install -m644 "$work/out.rpm" "$rpm"
rpm -qpi "$rpm"
rpm -qp --requires "$rpm"
