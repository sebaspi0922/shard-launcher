#!/usr/bin/env bash
# Tests the .deb or the .rpm on clean systems (docker), with nothing installed but what apt or dnf
# brings for it. On each one, with sample data in the home folder of a normal user:
#   - an older version is installed and then updated;
#   - `shard` answers and the app reaches its first frame, on a display from outside;
#   - it can be updated with the app open;
#   - removing it (and purging it) leaves nothing of the package, and the home folder as it was.
# The older version is SMOKE_OLD=<package> or, without it, the same one with a lower number.
# SMOKE_SHOTS=DIR saves there a screenshot of each system (needs ImageMagick).
# Usage: smoke-package.sh <.deb|.rpm> [image...]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
package=$(realpath "${1:?path to the .deb or .rpm}")
shift
kind=${package##*.}
if [[ $# -eq 0 ]]; then
    # The stable Debian and the last two Ubuntu LTS, or the last two Fedora.
    case "$kind" in
        deb) set -- debian:13 ubuntu:24.04 ubuntu:26.04 ;;
        rpm) set -- fedora:44 fedora:45 ;;
        *) echo "$package is not a .deb or a .rpm" >&2; exit 2 ;;
    esac
fi
# shellcheck source=smoke-box.sh
source "$here/smoke-box.sh"

mkdir "$work/packages"
cp "$package" "$work/packages/new.$kind"
if [[ -n "${SMOKE_OLD-}" ]]; then
    cp "$SMOKE_OLD" "$work/packages/old.$kind"
else
    dpkg-deb -R "${package%.*}.deb" "$work/old"
    sed -i 's/^Version: .*/Version: 0.0.1/' "$work/old/DEBIAN/control"
    dpkg-deb --root-owner-group -Zxz -z1 -b "$work/old" "$work/packages/old.deb" > /dev/null
    [[ $kind == deb ]] || (cd "$here/../.." && bash tools/release/rpm.sh "$work/packages/old.deb" "$work/packages/old.rpm") > /dev/null
fi
of_file() { if [[ $kind == deb ]]; then dpkg-deb -f "$1" Version; else rpm -qp --queryformat '%{VERSION}' "$1"; fi; }
version=$(of_file "$work/packages/new.$kind")
old=$(of_file "$work/packages/old.$kind")
chmod 644 "$work"/packages/*

for image in "$@"; do
    open_box "$image" -v "$work/packages:/packages:ro"
    [[ $family == dnf ]] || pm update

    pm install "/packages/old.$kind"
    [[ $(installed) == "$old" ]] || fail "the old version is not installed"
    files=$(package_files)
    seed
    pm install "/packages/new.$kind"
    [[ $(installed) == "$version" ]] || fail "$family did not update to $version"
    files=$(printf '%s\n' "$files" "$(package_files)" | sort -u)
    same_home "updating"

    user shard --version
    open_app
    if [[ $family == apt ]]; then pm install --reinstall "/packages/new.$kind"; else pm reinstall "/packages/new.$kind"; fi
    close_app

    home
    pm remove shard-launcher
    same_home "remove"
    # What apt keeps until `purge`, as with every configuration file.
    if [[ $family == apt ]]; then kept=$(grep ^/etc/ <<< "$files" || true); else kept=; fi
    no_trace "$(grep -vxF "${kept:-/}" <<< "$files")" "remove"
    if [[ $family == apt ]]; then
        pm install "/packages/new.$kind"
        pm purge shard-launcher
        same_home "purge"
        no_trace "$files" "purge"
    fi
    echo "$image, $(glibc): OK"
done
echo "smoke-package: OK"
