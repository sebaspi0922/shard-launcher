# Medir la UI

Herramientas para medir shard-ui de forma repetible. Solo miden: no cambian el
comportamiento si no se definen las variables. Un binario instrumentado sale de
`tools/medir-renderers/preparar.sh` (`shard-ui-bench`); el normal también
imprime los sellos `SHARD_T` con `SHARD_TIMING=1`.

## Sellos (`SHARD_TIMING=1`, stderr)

```
SHARD_T fase=<fase> ms=<desde main> unix_us=<µs desde epoch> [clave=valor …]
SHARD_READY ms=… unix_us=… n=<instancias>          Inicio ya tiene las instancias
```

Fases del arranque: `tracing args runtime libs select core_open ventana
reconcile ajustes prefs controladores shell sysinfo ajustes_ui load
primer_arranque show primer_frame`. Después: `instancia_abre`,
`instancia_cargada`, `pestana`, `listed`/`loaded` (con `tab=`), `search_filters`,
`search_fetch`, `search_page`, `search_icons_done`. `SHARD_FIRST_FRAME` sigue
saliendo por stdout. `unix_us` es el reloj de `SHARD_FRAME` y `SHARD_ROUTE`.

## Compositor propio (nunca `DISPLAY=:1`)

```
export XDG_RUNTIME_DIR=/run/user/$(id -u)
WESTON_RENDERER=pixman WESTON_XWAYLAND=1 tools/medir-renderers/weston-headless.sh shard-bench 1280 800 &
# WESTON_RENDERER=gl (por defecto) usa la GPU; al terminar: kill %1
```

## Datos

```
B=~/bench-shard/$(git rev-parse --short HEAD); F=~/bench-shard/fixtures
$B/shard-ui-bench --seed $F/semilla
python3 tools/medir/fixtures.py instancias $F/semilla $F/i17 17     # 17 instancias
python3 tools/medir/fixtures.py instancias $F/semilla $F/i200 200
python3 tools/medir/fixtures.py pesada $F/pesada --base $F/i17      # 150 mods (300 MB), 10 mundos, 100 capturas, 20 copias
python3 tools/medir/fixtures.py precarga $F/i17                     # caché de búsqueda e iconos (valen 5 min)
```

`--ligera` hace la pesada en segundos (para probar los guiones). Cada corrida
debe empezar con `cp -a` de la plantilla y, para Contenido en caché caliente,
con `precarga` justo antes.

## Guiones (`SHARD_BENCH`)

```
WAYLAND_DISPLAY=shard-bench SHARD_TIMING=1 SHARD_BENCH=arranque taskset -c 4-7 $B/shard-ui-bench --data-dir <copia>
```

`arranque`, `instancia` (instancia `SHARD_BENCH_INSTANCIA`, por defecto
`pesada`), `contenido`, `skins` (necesita una cuenta de Microsoft con skin:
sin visor lo anota y termina) y `memoria`; `1` es el de los renderers. Salida:
`SHARD_PHASE`, `SHARD_MEM`, `SHARD_FRAME`, `SHARD_BENCH_END`.

## Frío de disco y memoria

```
python3 tools/medir/frio.py $B/shard-ui-bench <copia> /usr/share/fonts   # antes de una corrida en frío
python3 tools/medir/frio.py --residente <copia>                           # comprobar cuánto sigue en memoria
python3 tools/medir/muestreo.py --lanzar --csv memoria.csv -- env SHARD_TIMING=1 SHARD_BENCH=memoria $B/shard-ui-bench --data-dir <copia>
python3 -m unittest discover -s tools/medir                               # pruebas de estas herramientas
```

`muestreo.py` mide el proceso que lanza: sin `timeout` ni `taskset` por medio (el PID sería el de ellos; con `taskset` basta `-- taskset … `, que hace `exec`). `frio.py` no puede soltar nada en tmpfs: los datos van en un disco de verdad.
