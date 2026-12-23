#!/usr/bin/env bash
# Points the MCP files at a published release: the Dockerfile (Glama), server.json and
# deploy/mcpb/ (MCP registry), and packs the two .mcpb. Run it after publishing the stable
# release (docs/releases.md). It uploads and publishes nothing.
#
#   tools/release/mcp-files.sh 0.2.0 [output folder]
#
# It checks the packages against SHA256SUMS.txt and that the Linux binary lists exactly the
# tools in the source of its tag. A pre-release only works with MCP_FILES_TEST=1, to try the
# script: don't commit what it writes.
set -euo pipefail
cd "$(dirname "$0")/../.."

v=${1:?usage: mcp-files.sh <version> [output folder]}
[[ $v =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || { echo "not a version: $v" >&2; exit 2; }
if [[ $v == *-* && ${MCP_FILES_TEST:-} != 1 ]]; then
  echo "$v is a pre-release: these files only change with a stable one" >&2
  exit 2
fi
mkdir -p "${2:-target/mcp-$v}"
out=$(realpath "${2:-target/mcp-$v}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

base=https://github.com/sebaspi0922/shard-launcher/releases/download/v$v
linux=Shard-$v-linux-x86_64
windows=Shard-$v-windows-x86_64
for f in SHA256SUMS.txt "$linux.tar.gz" "$windows.zip"; do
  curl -fsSL --retry 3 -o "$work/$f" "$base/$f"
done
for f in "$linux.tar.gz" "$windows.zip"; do
  (cd "$work" && awk -v f="$f" '$2 == f' SHA256SUMS.txt | sha256sum -c -)
done

mkdir -p "$work/linux/server" "$work/windows/server"
tar -C "$work/linux/server" --strip-components=1 -xzf "$work/$linux.tar.gz" "$linux/shard" "$linux/LICENSE"
python3 -I - "$work/$windows.zip" "$windows" "$work/windows/server" <<'PY'
import pathlib, sys, zipfile
archive, folder, dest = sys.argv[1:]
with zipfile.ZipFile(archive) as z:
    names = {n.replace("\\", "/"): n for n in z.namelist()}
    for f in ("shard.exe", "LICENSE"):
        pathlib.Path(dest, f).write_bytes(z.read(names[f"{folder}/{f}"]))
PY

git fetch -q origin "refs/tags/v$v:refs/tags/v$v"
git show "v$v:core/src/bin/shard/mcp.rs" | sed -nE 's/^    async fn ([a-z_]+)\(&self, Parameters.*/\1/p' | sort > "$work/source"
python3 tools/release/mcp-tools.py "$work/linux/server/shard" --data-dir "$work/data" mcp > "$work/listed"
diff "$work/source" "$work/listed"
echo "$(wc -l < "$work/listed") tools, the same as in the source of v$v"

for p in linux windows; do
  sed -E "s/^(  \"version\": )\"[^\"]*\"/\1\"$v\"/" "deploy/mcpb/manifest.$p.json" > "$work/$p/manifest.json"
  rm -f "$out/shard-mcp-$v-$p-x86_64.mcpb"
  npx -y @anthropic-ai/mcpb@2.1.2 pack "$work/$p" "$out/shard-mcp-$v-$p-x86_64.mcpb"
done

# Only now, with everything checked, the files of the repository change.
sha() { sha256sum "$1" | cut -d' ' -f1; }
cp "$work/linux/manifest.json" deploy/mcpb/manifest.linux.json
cp "$work/windows/manifest.json" deploy/mcpb/manifest.windows.json
sed -i -E "s/^(ARG SHARD_VERSION=).*/\1$v/; s/^(ARG SHARD_SHA256=).*/\1$(sha "$work/$linux.tar.gz")/" Dockerfile
python3 -I - "$v" "$(sha "$out/shard-mcp-$v-linux-x86_64.mcpb")" "$(sha "$out/shard-mcp-$v-windows-x86_64.mcpb")" <<'PY'
import json, sys
v, *hashes = sys.argv[1:]
text = open("server.json", encoding="utf-8").read()
old = json.loads(text)
text = text.replace(f'"version": "{old["version"]}"', f'"version": "{v}"')
for package, platform, sha in zip(old["packages"], ("linux", "windows"), hashes, strict=True):
    text = text.replace(
        package["identifier"],
        "https://github.com/sebaspi0922/shard-launcher/releases/download/"
        f"v{v}/shard-mcp-{v}-{platform}-x86_64.mcpb",
    ).replace(package["fileSha256"], sha)
new = json.loads(text)
assert new["version"] == v and all(p["version"] == v for p in new["packages"])
assert [p["fileSha256"] for p in new["packages"]] == hashes
open("server.json", "w", encoding="utf-8").write(text)
PY
git --no-pager diff --stat -- Dockerfile server.json deploy/mcpb
echo "Packed in $out. What is left: deploy/mcpb/README.md"
