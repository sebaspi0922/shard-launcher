#!/usr/bin/env bash
# Tests the `shard` CLI of a package: that it is of this version and that it detects its
# package (asks for updates from a local latest.json and checks the package
# type and the link of its key). Runs on Linux bash, macOS 3.2 and Windows
# Git Bash.
# Usage: smoke-cli.sh <ejecutable de shard> <clave en latest.json> [arguments
#      that go before the CLI's, e.g. --cli with the AppImage]
set -euo pipefail
bin=${1:?path to the executable}
key=${2:?package key, e.g. linux-x86_64-tar}
shift 2
case "$key" in
    *-appimage) kind=app_image ;;
    *-tar | *-zip) kind=archive ;;
    *-deb) kind=deb ;;
    *-rpm) kind=rpm ;;
    *-nsis) kind=windows_installer ;;
    *-dmg) kind=mac_app ;;
    *) echo "unknown key: $key" >&2; exit 2 ;;
esac
pre=("$@")
# An empty array with set -u fails in bash 3.2: hence the ${pre[@]+...}.
cli() { "$bin" ${pre[@]+"${pre[@]}"} "$@"; }

version=$(cli --version | tr -d '\r')
if [[ "$version" != "shard ${SHARD_VERSION:?}" ]]; then
    echo "version: \"$version\", expected \"shard $SHARD_VERSION\"" >&2
    exit 1
fi
echo "$version: OK"

url="https://example.invalid/$key"
work=$(mktemp -d)
port=8766
mkdir -p "$work/www" "$work/data"
cat > "$work/www/latest.json" <<JSON
{"schema":1,"version":"99.0.0","notes":"prueba","files":{
  "$key":{"url":"$url","size":1,"sha256":"00","signature":"x"}}}
JSON
py=$(command -v python3 || command -v python)
"$py" -m http.server "$port" --bind 127.0.0.1 --directory "$work/www" > "$work/http.log" 2>&1 &
server=$!
trap 'kill "$server" 2>/dev/null || true; rm -rf "$work"' EXIT
manifest="http://127.0.0.1:$port/latest.json"
ready=
for _ in $(seq 30); do
    if curl --silent --fail --output /dev/null "$manifest"; then ready=1; break; fi
    kill -0 "$server" 2>/dev/null || break
    sleep 1
done
if [[ -z "$ready" ]]; then
    echo "the test server did not start on port $port:" >&2
    cat "$work/http.log" >&2
    exit 1
fi
# Native path for shard.exe in Git Bash.
data=$work/data
if command -v cygpath > /dev/null; then data=$(cygpath -m "$data"); fi

export SHARD_UPDATE_URL=$manifest
set +e
cli --json --data-dir "$data" update --current 0.0.0 > "$work/update.json"
status=$?
set -e
cat "$work/update.json"
[[ "$status" == 0 ]] || { echo "shard update exited with $status" >&2; exit 1; }
jq -e --arg kind "$kind" --arg url "$url" \
    '.version == "99.0.0" and .package.kind == $kind and .artifact.url == $url' \
    "$work/update.json" > /dev/null || {
    echo "expected package $kind with link $url" >&2
    exit 1
}
echo "CLI detects $kind and links $key: OK"
