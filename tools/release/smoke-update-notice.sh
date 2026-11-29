#!/usr/bin/env bash
# Arranca Shard contra un latest.json local con una versión mayor y comprueba
# que avisa y enlaza la descarga (Windows, macOS y el tar.gz no se
# sustituyen solos). Uso: smoke-update-notice.sh <ejecutable de shard-ui>
set -euo pipefail
bin=${1:?ruta al ejecutable}
work=$(mktemp -d)
port=8765
mkdir -p "$work/www"
echo '{"schema":1,"version":"99.0.0","notes":"prueba","files":{}}' > "$work/www/latest.json"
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
# La primera consulta sale 20 s después de arrancar.
ok=0
for _ in $(seq 60); do
    if grep -q '99\.0\.0' "$work/shard.log" && grep -q 'shardlauncher\.com/#descargas' "$work/shard.log"; then
        ok=1
        break
    fi
    sleep 1
done
cat "$work/shard.log"
cat "$work/http.log"
[[ "$ok" == 1 ]] || { echo "no salió el aviso de versión nueva" >&2; exit 1; }
echo "Aviso de versión nueva con enlace a la página de descargas: OK"
