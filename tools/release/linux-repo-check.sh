#!/usr/bin/env bash
# Checks a built repository with nothing but its public key: every signature, and that every file
# has the hash that the signed index says. It does not need the private key.
# Usage: linux-repo-check.sh <folder>
set -euo pipefail
site=$(realpath "${1:?folder of the repository}")
key=$(realpath "${SHARD_REPO_KEY:-$(dirname "$0")/linux-repo.asc}")
export LC_ALL=C
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "linux-repo-check: $*" >&2; exit 1; }
cmp -s "$key" "$site/shard-launcher.asc" || fail "the public key is another one"
gpg --batch --quiet --homedir "$work" --dearmor --output "$work/key.gpg" "$key"

gpgv --quiet --keyring "$work/key.gpg" --output "$work/Release" "$site/apt/dists/stable/InRelease" || fail "InRelease"
sed -n '/^SHA256:/,$s/^ \([0-9a-f]*\) [0-9]* \(.*\)/\1  \2/p' "$work/Release" > "$work/sums"
[[ -s "$work/sums" ]] || fail "InRelease lists nothing"
(cd "$site/apt/dists/stable" && sha256sum --check --quiet "$work/sums") || fail "the index of apt"
awk '$1 == "Filename:" { f = $2 } $1 == "SHA256:" { h = $2 } $0 == "" { print h "  " f }' \
    "$site/apt/dists/stable/main/binary-amd64/Packages" > "$work/sums"
(cd "$site/apt" && sha256sum --check --strict "$work/sums") || fail "a .deb"
[[ $(wc -l < "$work/sums") -eq $(find "$site/apt/pool" -type f | wc -l) ]] || fail "a .deb is not in the index"

repo="$site/rpm/stable"
gpgv --quiet --keyring "$work/key.gpg" "$repo/repodata/repomd.xml.asc" "$repo/repodata/repomd.xml" || fail "repomd.xml"
# The names of the index files are their hashes, and repomd.xml lists them.
for f in "$repo"/repodata/*-*; do
    hash=$(sha256sum "$f" | cut -d' ' -f1)
    [[ $(basename "$f") == "$hash"-* ]] && grep -q "$hash" "$repo/repodata/repomd.xml" || fail "$f"
done
mkdir "$work/rpmdb"
rpmkeys --dbpath "$work/rpmdb" --import "$key"
count=0
for rpm in "$repo"/*.rpm; do
    out=$(rpmkeys --dbpath "$work/rpmdb" --checksig "$rpm") && [[ "$out" == *signatures\ OK ]] || fail "$out"
    hash=$(sha256sum "$rpm" | cut -d' ' -f1)
    zcat -f "$repo"/repodata/*-primary.xml.gz 2> /dev/null | grep -q "$hash" ||
        zstdcat "$repo"/repodata/*-primary.xml.zst 2> /dev/null | grep -q "$hash" || fail "$rpm is not in the index"
    echo "$out"
    count=$((count + 1))
done
[[ $count -gt 0 ]] || fail "there is no .rpm"
echo "linux-repo-check: OK"
