#!/usr/bin/env bash
# Checks a built repository with nothing but its public key: every signature, that every file is the
# one that the signed index says, and that what people add to their system has our key and address.
# Usage: linux-repo-check.sh <folder>
set -euo pipefail
site=$(realpath "${1:?folder of the repository}")
here=$(cd "$(dirname "$0")" && pwd)
key=$(realpath "${SHARD_REPO_KEY:-$here/linux-repo.asc}")
export SHARD_REPO_KEY=$key LC_ALL=C
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "linux-repo-check: $*" >&2; exit 1; }
cmp -s "$key" "$site/shard-launcher.asc" || fail "the public key is another one"
bash "$here/linux-repo-source.sh" apt | cmp -s - "$site/shard-launcher.sources" || fail "shard-launcher.sources is another one"
bash "$here/linux-repo-source.sh" dnf | cmp -s - "$site/shard-launcher.repo" || fail "shard-launcher.repo is another one"
gpg --batch --quiet --homedir "$work" --dearmor --output "$work/key.gpg" "$key"

gpgv --quiet --keyring "$work/key.gpg" --output "$work/Release" "$site/apt/dists/stable/InRelease" || fail "InRelease"
sed -n '/^SHA256:/,$s/^ \([0-9a-f]*\) [0-9]* \(.*\)/\1  \2/p' "$work/Release" > "$work/sums"
[[ -s "$work/sums" ]] || fail "InRelease lists nothing"
(cd "$site/apt/dists/stable" && sha256sum --check --quiet "$work/sums") || fail "the index of apt"
awk '$1 == "Filename:" { f = $2 } $1 == "SHA256:" { h = $2 } $0 == "" { print h "  " f }' \
    "$site/apt/dists/stable/main/binary-amd64/Packages" > "$work/sums"
(cd "$site/apt" && sha256sum --check --strict "$work/sums") || fail "a .deb"
[[ $(wc -l < "$work/sums") -eq $(find "$site/apt/pool" -type f | wc -l) ]] || fail "a .deb is not in the index"
for f in "$site"/apt/dists/stable/main/binary-amd64/by-hash/SHA256/*; do
    [[ $(sha256sum < "$f") == "${f##*/}  -" ]] || fail "$f"
done

repo="$site/rpm/stable"
gpgv --quiet --keyring "$work/key.gpg" "$repo/repodata/repomd.xml.asc" "$repo/repodata/repomd.xml" || fail "repomd.xml"
# Lines `hash  file` of repomd.xml or of the list of packages.
listed() {
    zcat -f "$1" | sed -n 's|.*<checksum type="sha256"[^>]*>\([0-9a-f]*\)<.*|\1|p; s|.*<location href="\([^"]*\)".*|  \1|p' | paste -d '' - -
}
listed "$repo/repodata/repomd.xml" > "$work/sums"
(cd "$repo" && sha256sum --check --strict --quiet "$work/sums") || fail "the index of dnf"
listed "$repo/$(sed -n 's/^[0-9a-f]*  \(.*-primary.xml.gz\)$/\1/p' "$work/sums")" > "$work/packages"
(cd "$repo" && sha256sum --check --strict "$work/packages") || fail "an .rpm"
[[ $(wc -l < "$work/packages") -eq $(find "$repo" -name '*.rpm' | wc -l) ]] || fail "an .rpm is not in the index"
mkdir "$work/rpmdb"
rpmkeys --dbpath "$work/rpmdb" --import "$key"
for rpm in "$repo"/*.rpm; do
    out=$(rpmkeys --dbpath "$work/rpmdb" --checksig "$rpm") && [[ "$out" == *signatures\ OK ]] || fail "$out"
done
echo "linux-repo-check: OK"
