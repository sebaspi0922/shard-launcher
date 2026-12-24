#!/usr/bin/env bash
# Starts Shard against a local latest.json with a higher version and checks
# that it warns and links its package's file (Windows, macOS, the tar.gz and the .deb
# do not replace themselves).
# Usage: smoke-update-notice.sh <ejecutable de shard-ui> <clave en latest.json>
set -euo pipefail
bin=${1:?path to the executable}
key=${2:?package key, e.g. windows-x86_64-zip}
url="https://example.invalid/$key"
work=$(mktemp -d)
port=8765
mkdir -p "$work/www"
cat > "$work/www/latest.json" <<JSON
{"schema":1,"version":"99.0.0","notes":"prueba","files":{
  "$key":{"url":"$url","size":1,"sha256":"00","signature":"x"}}}
JSON
py=$(command -v python3 || command -v python)
"$py" -m http.server "$port" --bind 127.0.0.1 --directory "$work/www" > "$work/http.log" 2>&1 &
server=$!
export SHARD_UPDATE_URL="http://127.0.0.1:$port/latest.json" SHARD_DATA_DIR="$work/data"
export SHARD_LOG=shard_ui=info SHARD_TRAY=0 NO_COLOR=1
"$bin" > "$work/shard.log" 2>&1 &
app=$!
cleanup() {
    kill "$app" "$server" 2>/dev/null || true
    if [[ "${OS:-}" == Windows_NT ]]; then taskkill //F //IM "$(basename "$bin")" >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT
# The first check goes out 20 s after startup.
ok=0
for _ in $(seq 60); do
    if grep -q '99\.0\.0' "$work/shard.log" && grep -qF "$url" "$work/shard.log"; then
        ok=1
        break
    fi
    sleep 1
done
cat "$work/shard.log"
cat "$work/http.log"
[[ "$ok" == 1 ]] || { echo "the new version notice did not appear" >&2; exit 1; }
echo "New version notice with link to $key: OK"
