#!/usr/bin/env bash
# Downloads the .deb and the .rpm of the last stable releases, for linux-repo.sh. Each one has to
# carry the minisign signature of the releases (minisign.pub) for that version and that package:
# what someone changed in a release does not get into the repository.
# It keeps SHARD_REPO_KEEP versions (5), so there is one to go back to and the site stays far from
# the 1 GB of GitHub Pages. Pre-releases, drafts and releases without these packages do not count.
# Needs gh (with GH_TOKEN), curl and minisign.
# Usage: linux-repo-fetch.sh <new folder>
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
mkdir "${1:?new folder}"
cd "$1"
repo=${GITHUB_REPOSITORY:-sebaspi0922/shard-launcher}
gh api "repos/$repo/releases?per_page=100" --jq '.[] | select((.draft or .prerelease) | not)
    | .tag_name as $tag | .assets[].name | select(test("-linux-x86_64\\.(deb|rpm)$")) | "\($tag) \(.)"' |
    grep -E '^v[0-9]+\.[0-9]+\.[0-9]+ ' > releases || { echo "no stable release has a .deb or a .rpm" >&2; exit 1; }
cut -d' ' -f1 releases | sort -uV | tail -n "${SHARD_REPO_KEEP:-5}" > tags
while read -r tag; do
    for kind in deb rpm; do
        file="Shard-${tag#v}-linux-x86_64.$kind"
        grep -qxF "$tag $file" releases || { echo "$tag has no $file"; continue; }
        for f in "$file" "$file.minisig"; do
            curl --fail --silent --show-error --location --retry 3 --proto '=https' --remote-name \
                "https://github.com/$repo/releases/download/$tag/$f"
        done
        comment=$(minisign -V -Q -p "$here/minisign.pub" -m "$file") || { echo "$file: wrong signature" >&2; exit 1; }
        [[ "$comment" == "shard ${tag#v} linux-x86_64-$kind" ]] || { echo "$file: signed as \"$comment\"" >&2; exit 1; }
        echo "$file: OK"
    done
done < tags
rm releases tags ./*.minisig
