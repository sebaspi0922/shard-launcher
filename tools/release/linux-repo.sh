#!/usr/bin/env bash
# Builds the apt and dnf repositories, signed, from a folder with the .deb and .rpm of the
# releases (linux-repo-fetch.sh). The result is a folder of plain files, for any web server:
#   shard-launcher.sources, shard-launcher.repo   what people add to their system
#   shard-launcher.asc                            the public key
#   apt/                                          pool/ and dists/stable/
#   rpm/stable/                                   the packages and repodata/
# The packages of the .deb go as they are. dnf also wants the signature inside each .rpm, so the
# ones here are the ones of the release plus that signature.
# The private key has to be in gpg's keyring (GNUPGHOME), and its public one in linux-repo.asc:
# otherwise nobody could check what it signs. That file can have a second key, the next one.
# The same packages, key and SOURCE_DATE_EPOCH give the same bytes. That date is now by default:
# apt ignores a repository that is older than the one it knows, also after withdrawing a version.
# Needs dpkg-dev, rpm, createrepo-c and gpg.
# Usage: linux-repo.sh <folder with the packages> <new folder>
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
packages=$(realpath "${1:?folder with the packages}")
[[ ! -e "${2:?new folder}" ]] || { echo "$2 already exists" >&2; exit 1; }
mkdir -p "$2"
site=$(realpath "$2")
key=$(realpath "${SHARD_REPO_KEY:-$here/linux-repo.asc}")
export SHARD_REPO_KEY=$key LC_ALL=C
shopt -s nullglob

fingerprint=
while read -r f c; do
    if gpg --batch --list-secret-keys "$f" > /dev/null 2>&1; then fingerprint=$f created=$c; fi
done < <(gpg --batch --show-keys --with-colons "$key" |
    awk -F: '$1 == "pub" { c = $6; p = 1 } $1 == "fpr" && p { print $10, c; p = 0 }')
[[ -n "$fingerprint" ]] || { echo "none of the keys in $key is in the keyring with its private part" >&2; exit 1; }
later() { echo $(($1 > created ? $1 : created)); }
now=$(later "${SOURCE_DATE_EPOCH:-$(date +%s)}")
sign() { gpg --batch --yes --quiet --local-user "$fingerprint" --digest-algo SHA512 --faked-system-time "$now!" "$@"; }

cp "$key" "$site/shard-launcher.asc"
bash "$here/linux-repo-source.sh" apt > "$site/shard-launcher.sources"
bash "$here/linux-repo-source.sh" dnf > "$site/shard-launcher.repo"

# apt. by-hash: whoever has the previous InRelease in a cache gets no mixed index.
index=main/binary-amd64
mkdir -p "$site/apt/pool" "$site/apt/dists/stable/$index/by-hash/SHA256"
debs=("$packages"/*.deb)
[[ ${#debs[@]} -gt 0 ]] || { echo "there is no .deb in $packages" >&2; exit 1; }
for deb in "${debs[@]}"; do
    cp "$deb" "$site/apt/pool/$(dpkg-deb --show --showformat '${Package}_${Version}_${Architecture}' "$deb").deb"
done
(
    cd "$site/apt"
    dpkg-scanpackages --multiversion pool > "dists/stable/$index/Packages"
    cd dists/stable
    gzip -9nk "$index/Packages"
    {
        cat <<RELEASE
Origin: Shard Launcher
Label: Shard Launcher
Suite: stable
Codename: stable
Date: $(date -uRd "@$now" | sed 's/+0000/UTC/')
Architectures: amd64
Components: main
Acquire-By-Hash: yes
SHA256:
RELEASE
        for f in "$index"/Packages*; do
            hash=$(sha256sum "$f" | cut -d' ' -f1)
            cp "$f" "$index/by-hash/SHA256/$hash"
            echo " $hash $(stat -c %s "$f") $f"
        done
    } > Release
    sign --clearsign --output InRelease Release
    rm Release
)

# dnf. The signature of each .rpm has the date of the package, so the file does not change when
# the repository is built again.
mkdir -p "$site/rpm/stable"
rpms=("$packages"/*.rpm)
[[ ${#rpms[@]} -gt 0 ]] || { echo "there is no .rpm in $packages" >&2; exit 1; }
for rpm in "${rpms[@]}"; do
    signed="$site/rpm/stable/$(rpm -qp --queryformat '%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}' "$rpm").rpm"
    install -m644 "$rpm" "$signed"
    date=$(later "$(rpm -qp --queryformat '%{BUILDTIME}' "$rpm")")
    rpmsign --define "_gpg_name $fingerprint" --define '_gpg_digest_algo sha512' \
        --define "_gpg_sign_cmd_extra_args --batch --faked-system-time $date!" \
        --addsign "$signed" > /dev/null
    touch -d "@$date" "$signed"
done
createrepo_c --quiet --no-database --revision "$now" --set-timestamp-to-revision "$site/rpm/stable"
sign --armor --detach-sign "$site/rpm/stable/repodata/repomd.xml"

bash "$here/linux-repo-check.sh" "$site"
