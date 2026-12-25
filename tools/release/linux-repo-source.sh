#!/usr/bin/env bash
# Prints the file that sets up our repository on a computer: `apt` for Debian and Ubuntu
# (/etc/apt/sources.list.d/shard-launcher.sources), `dnf` for Fedora
# (/etc/yum.repos.d/shard-launcher.repo). The one people download and the one the packages can
# carry come from here, so they are the same byte by byte.
# The apt one has the public key inside (Signed-By, apt 2.3.10 or newer): one file to add and one
# to remove, and the key is only good for this repository. dnf takes the key from a file of the
# computer and not from our address: whoever got hold of the address could change the key there.
# dnf checks the signature of every package. The index is signed too, but dnf only checks it if the
# person sets repo_gpgcheck=1: dnf5 asks about that key apart, and whatever updates the system
# without asking (GNOME Software) would skip the repository. Fedora's own repositories do the same.
# If our site is down, dnf goes on with the rest of the system.
# Usage: linux-repo-source.sh apt|dnf
set -euo pipefail
# Our own domain, because this address stays on each computer: the site can move without anybody
# having to change anything.
url=${SHARD_REPO_URL:-https://packages.shardlauncher.com}
key=${SHARD_REPO_KEY:-$(dirname "$0")/linux-repo.asc}
[[ -s "$key" ]] || { echo "there is no public key in $key" >&2; exit 1; }
grep -q 'BEGIN PGP PUBLIC KEY' "$key" || { echo "$key is not a public key" >&2; exit 1; }
case "${1-}" in
    apt)
        cat <<SOURCES
# Shard Launcher, https://shardlauncher.com
Types: deb
URIs: $url/apt
Suites: stable
Components: main
Architectures: amd64
SOURCES
        # The key starts on the same line: when a system upgrade turns the repository off, turning it
        # on again (python-apt) then leaves this same file, and dpkg doesn't take it for a changed one.
        printf 'Signed-By: '
        sed 's/^$/./; 2,$s/^/ /' "$key"
        ;;
    dnf)
        cat <<REPO
# Shard Launcher, https://shardlauncher.com
[shard-launcher]
name=Shard Launcher
baseurl=$url/rpm/stable
enabled=1
gpgcheck=1
repo_gpgcheck=0
skip_if_unavailable=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher
REPO
        ;;
    *) echo "usage: $0 apt|dnf" >&2; exit 2 ;;
esac
