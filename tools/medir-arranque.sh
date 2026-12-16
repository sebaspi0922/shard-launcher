#!/usr/bin/env bash
# A/B intercalado del arranque en frío de dos binarios de shard-ui: del exec
# al sello `primer_frame` de SHARD_TIMING (el mismo punto que SHARD_FIRST_FRAME),
# en un weston headless propio (nunca la sesión de nadie).
#
#   tools/medir-arranque.sh A=/ruta/shard-ui-main B=/ruta/shard-ui-rama SALIDA [corridas]
#
# Variables: INSTANCIAS (17 por defecto, las que tendrá la carpeta de datos),
# ESTILO (grafito o paisaje; grafito por defecto), CPUS (4-7), CARGA_MAX
# (8: con más carga de 1 min espera), SEMILLA (carpeta de datos ya sembrada),
# LIMITE (segundos que se espera a `primer_frame`; 5 por defecto: con datos
# pesados súbelo).
#
# Cada corrida lanza A y B en orden alterno (A,B / B,A / …) sobre una copia
# nueva de la misma carpeta de datos, anota la carga y mata la app en cuanto
# sale `primer_frame`. Escribe SALIDA/runs.csv (una fila por corrida y fase)
# y SALIDA/resumen.txt (mediana, MAD, p95, mínimo y máximo por binario).
# La corrida que no llega a `primer_frame` dentro de LIMITE no entra en las
# estadísticas (ni sus otras fases): queda en runs.csv como fase FALLO y el
# resumen dice cuántas corridas válidas tiene cada binario.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
[ $# -ge 3 ] || { sed -n 2,20p "$0" >&2; exit 2; }
for arg in "$1" "$2"; do
  case $arg in [AB]=*) ;; *) echo "esperaba A=ruta o B=ruta, no «$arg»" >&2; exit 2 ;; esac
done
declare -A bin
bin[${1%%=*}]=${1#*=}; bin[${2%%=*}]=${2#*=}
out=$3; runs=${4:-15}
for k in A B; do [ -x "${bin[$k]}" ] || { echo "falta ${bin[$k]}" >&2; exit 2; }; done
mkdir -p "$out"
cpus=${CPUS:-4-7}
carga_max=${CARGA_MAX:-8}
n_inst=${INSTANCIAS:-17}
estilo=${ESTILO:-grafito}
limite=${LIMITE:-5}
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}

sock=shard-arranque-$$
tmp=$(mktemp -d)
WESTON_RENDERER=${WESTON_RENDERER:-pixman} "$here/medir-renderers/weston-headless.sh" "$sock" 1280 800 > "$out/weston.log" 2>&1 &
wpid=$!
trap 'kill $wpid 2>/dev/null || true; rm -rf "$tmp"' EXIT
for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/$sock" ] && break; sleep 0.1; done
[ -S "$XDG_RUNTIME_DIR/$sock" ] || { echo "weston no arrancó (ver $out/weston.log)" >&2; exit 1; }

# Carpeta de datos de partida: `--seed` y hasta `n_inst` instancias clonadas.
semilla=${SEMILLA:-$tmp/semilla}
if [ ! -d "$semilla" ]; then
  "${bin[A]}" --seed "$semilla" > /dev/null
  python3 - "$semilla" "$n_inst" "$estilo" <<'PY'
import json, sys
from pathlib import Path
p, n, estilo = Path(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
sample = json.loads((p/'instances/vanilla-puro/instance.json').read_text())
have = len(list((p/'instances').iterdir()))
for k in range(1, max(0, n - have) + 1):
    ident = f'bench-{k:03}'
    dst = p/'instances'/ident
    dst.mkdir()
    (dst/'instance.json').write_text(json.dumps(dict(sample, id=ident, name=f'Instancia de prueba {k:03}', last_played=None)))
s = p/'settings.json'
settings = json.loads(s.read_text())
settings.update(check_updates=False, discord_rpc=False)
s.write_text(json.dumps(settings))
ui = {'first_run_done': True, 'style': {'grafito': 'graphite', 'paisaje': 'landscape'}[estilo]}
(p/'ui.json').write_text(json.dumps(ui))
PY
fi
echo "datos: $(ls "$semilla/instances" | wc -l) instancias, estilo $estilo, cpus $cpus, binarios A=${bin[A]} B=${bin[B]}" | tee "$out/config.txt"

echo "corrida,binario,load1,fase,ms_desde_exec" > "$out/runs.csv"
esperar_calma() {
  while :; do
    l=$(cut -d' ' -f1 /proc/loadavg)
    [ "${l%.*}" -lt "$carga_max" ] && break
    echo "carga $l: espero" >&2; sleep 15
  done
}
una() { # corrida binario
  local run=$1 k=$2 d log t0 pid load
  d=$tmp/datos-$run-$k; log=$out/log-$run-$k.txt
  cp -a "$semilla" "$d"
  esperar_calma
  load=$(cut -d' ' -f1 /proc/loadavg)
  t0=$(date +%s%6N)
  env -u DISPLAY WAYLAND_DISPLAY="$sock" WINIT_UNIX_BACKEND=wayland SHARD_TIMING=1 SLINT_SCALE_FACTOR=1 \
    taskset -c "$cpus" "${bin[$k]}" --data-dir "$d" > "$log" 2>&1 &
  pid=$!
  for _ in $(seq 1 $((limite * 200))); do grep -q 'fase=primer_frame' "$log" 2>/dev/null && break; sleep 0.005; done
  kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true
  rm -rf "$d"
  python3 - "$log" "$t0" "$run" "$k" "$load" >> "$out/runs.csv" <<'PY'
import re, sys
log, t0, run, k, load = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4], sys.argv[5]
seen = set()
for line in open(log, errors='replace'):
    m = re.match(r'SHARD_T fase=(\S+) ms=\S+ unix_us=(\d+)', line)
    if m and m[1] not in seen:
        seen.add(m[1])
        print(f'{run},{k},{load},{m[1]},{(int(m[2]) - t0) / 1000:.3f}')
if 'primer_frame' not in seen:
    print(f'{run},{k},{load},FALLO,')
    print(f'corrida {run} de {k}: sin primer_frame, se descarta', file=sys.stderr)
PY
  sleep 0.3
}
una 0 A; una 0 B   # calentamiento (se descarta)
for r in $(seq 1 "$runs"); do
  if [ $((r % 2)) = 1 ]; then una "$r" A; una "$r" B; else una "$r" B; una "$r" A; fi
  echo "corrida $r/$runs (carga $(cut -d' ' -f1 /proc/loadavg))" >&2
done

python3 - "$out/runs.csv" > "$out/resumen.txt" <<'PY'
import csv, statistics, sys
todas = [r for r in csv.DictReader(open(sys.argv[1])) if r['corrida'] != '0']
fallos = [r for r in todas if r['fase'] == 'FALLO']
malas = {(r['corrida'], r['binario']) for r in fallos}
rows = [r for r in todas if (r['corrida'], r['binario']) not in malas]
fases = []
for r in rows:
    if r['fase'] not in fases:
        fases.append(r['fase'])
def stats(v):
    v = sorted(v)
    med = statistics.median(v)
    mad = statistics.median(abs(x - med) for x in v)
    p95 = v[min(len(v) - 1, round(0.95 * (len(v) - 1)))]
    return med, mad, p95, v[0], v[-1]
print(f"{'fase':<16}{'bin':<4}{'n':>3}{'mediana':>10}{'MAD':>8}{'p95':>9}{'min':>9}{'max':>9}  (ms desde exec)")
res = {}
for f in fases:
    for k in 'AB':
        v = [float(r['ms_desde_exec']) for r in rows if r['fase'] == f and r['binario'] == k]
        if not v:
            continue
        s = stats(v); res[f, k] = s
        print(f"{f:<16}{k:<4}{len(v):>3}{s[0]:>10.1f}{s[1]:>8.1f}{s[2]:>9.1f}{s[3]:>9.1f}{s[4]:>9.1f}")
    if (f, 'A') in res and (f, 'B') in res:
        print(f"{'':<16}A/B = {res[f, 'A'][0] / res[f, 'B'][0]:.3f}")
cargas = sorted({float(r['load1']) for r in todas})
print(f"\nload1 por corrida: min {cargas[0]}, max {cargas[-1]}")
total = len({r['corrida'] for r in todas})
for k in 'AB':
    n = len([1 for m in malas if m[1] == k])
    print(f"corridas válidas {k}: {total - n} de {total}" + (f"  (¡{n} sin primer_frame, descartadas!)" if n else ""))
PY
cat "$out/resumen.txt"
