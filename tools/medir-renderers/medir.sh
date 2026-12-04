#!/usr/bin/env bash
# Mide software, femtovg y Skia con el binario de preparar.sh, en ventana de
# tamaño típico y maximizada, con el orden de renderers rotado en cada corrida.
#
#   WAYLAND_DISPLAY=<socket> tools/medir-renderers/medir.sh SALIDA
#   (SHARD_RUNS=4, RENDERERS="software femtovg skia", SHARD_BENCH_BIN=…)
#
# SLINT_SCALE_FACTOR=1.5 imita la pantalla de 1920x1080 a escala 1,5. Luego:
#   python3 tools/medir-renderers/resumen.py SALIDA
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin=${SHARD_BENCH_BIN:-$here/../../target/medir-renderers/shard-ui-bench}
run=$1; mkdir -p "$run"
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)} WINIT_UNIX_BACKEND=wayland
: "${WAYLAND_DISPLAY:?falta WAYLAND_DISPLAY (socket del compositor donde medir)}"
unset DISPLAY SLINT_BACKEND
read -r -a all <<< "${RENDERERS:-software femtovg skia}"
if command -v nvidia-smi >/dev/null; then
    nvidia-smi --query-gpu=name,driver_version,utilization.gpu,memory.used --format=csv > "$run/gpu-antes.csv"
    nvidia-smi --query-compute-apps=pid,name --format=csv >> "$run/gpu-antes.csv"
fi
if [ ! -d "$run/fixture" ]; then
    mkdir "$run/fixture"
    "$bin" --seed "$run/fixture"
    python3 - "$run/fixture" <<'PY'
import json, sys
from pathlib import Path
p = Path(sys.argv[1]); sample = json.loads((p/'instances/vanilla-puro/instance.json').read_text())
for n in range(1, 16):
    ident = f'bench-{n:02}'
    dst = p/'instances'/ident
    dst.mkdir()
    (dst/'instance.json').write_text(json.dumps(dict(sample, id=ident, name=f'Instancia de prueba {n:02}', last_played=None)))
s = p/'settings.json'; settings = json.loads(s.read_text()); settings.update(check_updates=False, discord_rpc=False); s.write_text(json.dumps(settings))
PY
fi
for size in tipica max; do
    for i in $(seq 1 "${SHARD_RUNS:-4}"); do
        n=${#all[@]}; order=()
        for k in $(seq 0 $((n-1))); do order+=("${all[$(( (k+i) % n ))]}"); done
        for renderer in "${order[@]}"; do
            tag="$run/$size-$renderer-$i"
            [ -e "$tag.log" ] && continue
            cp -a "$run/fixture" "$tag-data"
            launch=(env SHARD_TIMING=1 SHARD_BENCH=1 SLINT_SCALE_FACTOR=1.5)
            [[ $size == max ]] && launch+=(SHARD_BENCH_MAX=1)
            case $renderer in
                software) launch+=(SLINT_BACKEND=winit-software) ;;
                femtovg) launch+=(SLINT_BACKEND=winit-femtovg) ;;
                skia) launch+=(SLINT_BACKEND=winit-skia-opengl) ;;
            esac
            # femtovg y Skia pueden dar SIGSEGV al salir en Wayland (hilo del
            # portapapeles de smithay); el log ya está completo en ese punto.
            "${launch[@]}" timeout 60 "$bin" --data-dir "$tag-data" > "$tag.log" 2>&1 || echo "salida $? en $size-$renderer-$i"
            printf 'hecho %s-%s-%s\n' "$size" "$renderer" "$i"
            sleep 1
        done
    done
done
