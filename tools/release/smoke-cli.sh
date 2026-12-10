#!/usr/bin/env bash
# Prueba el CLI `shard` de un paquete: que es de esta versión y que detecta su
# paquete (pregunta por actualizaciones a un latest.json local y comprueba el
# tipo de paquete y el enlace de su clave). Corre en bash de Linux, el 3.2 de
# macOS y Git Bash de Windows.
# Uso: smoke-cli.sh <ejecutable de shard> <clave en latest.json> [argumentos
#      que van antes de los del CLI, p. ej. --cli con el AppImage]
set -euo pipefail
bin=${1:?ruta al ejecutable}
key=${2:?clave del paquete, p. ej. linux-x86_64-tar}
shift 2
case "$key" in
    *-appimage) kind=app_image ;;
    *-tar | *-zip) kind=archive ;;
    *-nsis) kind=windows_installer ;;
    *-dmg) kind=mac_app ;;
    *) echo "clave desconocida: $key" >&2; exit 2 ;;
esac
pre=("$@")
# Un array vacío con set -u falla en bash 3.2: de ahí el ${pre[@]+…}.
cli() { "$bin" ${pre[@]+"${pre[@]}"} "$@"; }

version=$(cli --version | tr -d '\r')
if [[ "$version" != "shard ${SHARD_VERSION:?}" ]]; then
    echo "versión: «$version», se esperaba «shard $SHARD_VERSION»" >&2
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
    echo "el servidor de prueba no arrancó en el puerto $port:" >&2
    cat "$work/http.log" >&2
    exit 1
fi
# Ruta nativa para shard.exe en Git Bash.
data=$work/data
if command -v cygpath > /dev/null; then data=$(cygpath -m "$data"); fi

export SHARD_UPDATE_URL=$manifest
set +e
cli --json --data-dir "$data" update --current 0.0.0 > "$work/update.json"
status=$?
set -e
cat "$work/update.json"
[[ "$status" == 0 ]] || { echo "shard update salió con $status" >&2; exit 1; }
jq -e --arg kind "$kind" --arg url "$url" \
    '.version == "99.0.0" and .package.kind == $kind and .artifact.url == $url' \
    "$work/update.json" > /dev/null || {
    echo "se esperaba el paquete $kind con el enlace $url" >&2
    exit 1
}
echo "CLI detecta $kind y enlaza $key: OK"
