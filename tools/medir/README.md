# Measuring the UI

Tools to measure shard-ui in a repeatable way. They only measure: they do not change
behavior if the variables are not set. An instrumented binary comes from
`tools/medir-renderers/preparar.sh` (`shard-ui-bench`); the normal one also
prints the `SHARD_T` stamps with `SHARD_TIMING=1`.

## Stamps (`SHARD_TIMING=1`, stderr)

```
SHARD_T fase=<fase> ms=<desde main> unix_us=<µs desde epoch> [clave=valor …]
SHARD_READY ms=… unix_us=… n=<instancias>          the Home model already has the instances
```

Startup phases: `tracing args runtime libs select ventana union ajustes
prefs controladores shell sysinfo doctor_new settings_new ajustes_ui load
primer_arranque show primer_frame`, plus `core_open` and `reconcile`, which come from the runtime thread
while the main one is in `libs`/`select`/`ventana`: they can appear before
`select` or after `ventana`, depending on which takes longer. `union` is when the
main thread already has the core and the settings (it waits for whatever is missing from
`reconcile`). After that: `style_cards` (the
style cards in Settings, the first time the screen is opened) and
`miniatura` (the thumbnail of the background photo arrives, decoded on another
thread), `instancia_abre`,
`instancia_cargada`, `pestana`, `listed`/`loaded` (with `tab=`; in Content,
`icons_list` is the list of icons and `loaded` means no image is left to
arrive; in Screenshots, `loaded` also appears with no screenshots or if they fail), `search_filters`,
`search_fetch`, `search_page` (`vigente=` and `ok=`), `search_icons_done`. `SHARD_FIRST_FRAME` still
goes to stdout. `unix_us` is the clock of `SHARD_FRAME` and `SHARD_ROUTE`.

The stamps mark when the data reaches the UI model, not when it is visible:
`SHARD_READY` is `set_instances` (the first `SHARD_FRAME` after it, same
`unix_us` clock, is the real paint; in one run it came 28 ms later), and
`SHARD_T fase=primer_frame aprox=1` comes right after `show`, without waiting for a
frame (with the software renderer it is the first turn of the loop after
`show`, not the paint). `listed` (Worlds and Backups) comes with the list already applied to the model and
those tabs have no `loaded`; only Content and Screenshots have it. For
"time until it is visible", match the stamp with the next `SHARD_FRAME`. On Wayland,
the first `wl_surface.attach` of `WAYLAND_DEBUG=1` also works: libwayland
prints the real clock in µs modulo 2^32 as `[ms.µs]`, so it is converted to ms
since `main()` with the `unix_us` of the stamps (`ms` and `unix_us` give the start).

`tools/medir-arranque.sh A=<binary> B=<binary> <output> [runs]` compares
two binaries (interleaved A/B) up to `primer_frame`, that is, up to `show` and not
up to a painted frame. Runs that do not reach `primer_frame` within
`LIMITE` seconds (5) are discarded and the summary says how many valid ones remain.

## Startup, memory and size of a release binary

`weigh.py` compares binaries as they ship, without instrumenting them: time to the first useful
frame with a warm and a cold cache, PSS at rest on Home, in the library and after browsing, and
size. It opens its own weston and Xvnc, with a tray and without network, waits until the
machine is quiet (load under `CARGA_MAX`, 3 by default, and 3 GB available) and interleaves the runs. Its header explains each number.

```
python3 tools/medir/weigh.py --data $F/i17 out before=/path/shard-ui after=target/release/shard-ui
```

## Own compositor (never `DISPLAY=:1`)

```
export XDG_RUNTIME_DIR=/run/user/$(id -u)
WESTON_RENDERER=pixman WESTON_XWAYLAND=1 tools/medir-renderers/weston-headless.sh shard-bench 1280 800 &
# WESTON_RENDERER=gl (default) uses the GPU; when done: kill %1
```

## Data

```
B=~/bench-shard/$(git rev-parse --short HEAD); F=~/bench-shard/fixtures
$B/shard-ui-bench --seed $F/semilla
python3 tools/medir/fixtures.py instancias $F/semilla $F/i17 17     # 17 instances
python3 tools/medir/fixtures.py instancias $F/semilla $F/i200 200
python3 tools/medir/fixtures.py pesada $F/pesada --base $F/i17      # 150 mods (300 MB), 10 worlds, 100 screenshots, 20 backups
python3 tools/medir/fixtures.py precarga $F/i17                     # search and icon cache (valid for 5 min)
```

`--ligera` makes the heavy one in seconds (to test the scripts). `instancias` and
`pesada` give the same bytes every time with the same zlib (the screenshot PNGs depend on it; fixed clock; `pesada --ahora SEGUNDOS`
changes it): they can be compared with `sha256sum`. `precarga` does not: `fetched_at` is the
real time. Each run must start with `cp -a` of the template and, for
Content with a warm cache, with `precarga` right before.

## Scripts (`SHARD_BENCH`)

```
WAYLAND_DISPLAY=shard-bench SHARD_TIMING=1 SHARD_BENCH=arranque taskset -c 4-7 $B/shard-ui-bench --data-dir <copia>
```

`arranque`, `instancia` (instance `SHARD_BENCH_INSTANCIA`, `pesada` by
default), `contenido`, `skins` (needs a Microsoft account with a skin:
without a viewer it notes that and ends) and `memoria`; `1` is the renderers one. Output:
`SHARD_PHASE`, `SHARD_MEM`, `SHARD_FRAME`, `SHARD_BENCH_END` (with `invalida=` and
`red=`). `SHARD_BENCH_MAX` (with any value) maximizes the window instead of using the
1120×640 one.

A run with `SHARD_BENCH_TIMEOUT` (a milestone did not arrive) or `SHARD_BENCH_ABORT`
is not valid: `SHARD_BENCH_END` carries `invalida=1` and the process exits with code 3
(the exception is `skins` without a viewer, which notes `TIMEOUT viewer` and exits with 0).
A `SHARD_BENCH` that is not one of those names (the renderers script is only
valid with `1`: `true` does not work), or without `SHARD_TIMING=1`, exits with code 2 before
opening the window.

### Instance, content and memory: no network

`contenido` (and the Content pages of `memoria`) measure the search with the
`precarga` cache, not the network. `instancia` measures the Content tab of the
instance: when it is opened, the UI asks Modrinth for the icons (`GET /projects` of the
tracked files and `POST /version_files` with the SHA-1 of the others) and for the
updates (`POST /version_files/update`). `precarga` caches the first
two (projects are valid for 30 min; SHA-1s without a project are left in
`cache/content-icons.json` as "Modrinth does not know them"); updates
have no cache: without a network they fail (silently) and appear in no stamp. The script isolates nothing: with a network, the UI also asks
for `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` (it is not
in the template and stays in `cache/http`) and, 300 s after `precarga`,
the searches expire and really go to Modrinth. For the reference run,
without a network and with `precarga` right before:

```
python3 tools/medir/fixtures.py precarga <copia>
WAYLAND_DISPLAY=shard-bench unshare -rn env SHARD_TIMING=1 SHARD_BENCH=contenido taskset -c 4-7 $B/shard-ui-bench --data-dir <copia>
WAYLAND_DISPLAY=shard-bench unshare -rn env SHARD_TIMING=1 SHARD_BENCH=instancia SHARD_BENCH_ICONOS=100 taskset -c 4-7 $B/shard-ui-bench --data-dir <copia>
```

`SHARD_BENCH_ICONOS=100` (10 with `--ligera`) is the number of icons the
Content list of `pesada` must bring: without `precarga` and without a network
the list arrives empty and `loaded` comes out anyway, and with the limit the script counts it
as `SHARD_BENCH_TIMEOUT icons_list…` instead of measuring a tab without icons.

(`unshare -rn` opens an empty network namespace without being root; the Wayland socket
is a file and still works.) The driver requires it: `instancia`, `contenido` and
`memoria` exit with code 2 if the process has a default route through an
interface that is not `lo`, except with `SHARD_BENCH_RED=1`. Running with a network is another
variant: its numbers are not compared with the reference ones (`SHARD_BENCH_END`
carries `red=1` to tell them apart) and `icons_list` can take as long as Modrinth takes. Without a network and without `precarga` (or with the cache
expired) the search fails: the script detects it (`search_page ok=0`), writes
`SHARD_BENCH_ABORT busqueda` and ends instead of measuring empty queries.

### Memory (`SHARD_BENCH=memoria`)

The fixed usage scenario: Home 10 s, Instances, Content with page 1 and
«cargar más» (load more) up to page N, open the instance (`pesada` by default),
Screenshots, Worlds, back to Home and a rest before the last sample
(`final`). Each point prints `SHARD_MEM <name> pss_kb rss_kb hwm_kb`
(`inicio_10s`, `instancias`, `contenido_p1`…`contenido_pN`, `capturas`,
`mundos`, `final`). Script variables (all optional):

| Variable | Default | Effect |
| --- | --- | --- |
| `SHARD_BENCH_PAGINAS=N` | `10` | Content pages it loads (`contenido_p2`…`contenido_pN`). With `1` or less, only the first; 200 at most. If it asks for more than those of `precarga --paginas`, the search fails and the script ends with `SHARD_BENCH_ABORT busqueda`. |
| `SHARD_BENCH_30S=0` | `1` | With `0` the 30 s rest before `final` is skipped; with any other value (or if undefined) it waits. |
| `SHARD_BENCH_INSTANCIA=ID` | `pesada` | Instance it opens. |
| `SHARD_BENCH_RED=1` | undefined | Allows running with a network (another variant: `red=1` in `SHARD_BENCH_END`). |

Procedure (3 Content pages and the 30 s rest):

```
B=~/bench-shard/$(git rev-parse --short HEAD); F=~/bench-shard/fixtures
cp -a $F/pesada <copia>
python3 tools/medir/fixtures.py precarga <copia> --paginas 3    # valid for 5 min: right before each run
WAYLAND_DISPLAY=shard-bench unshare -rn env SHARD_TIMING=1 SHARD_BENCH=memoria SHARD_BENCH_PAGINAS=3 SHARD_BENCH_30S=1 \
  taskset -c 4-7 $B/shard-ui-bench --data-dir <copia> 2> memoria.log
grep '^SHARD_MEM\|^SHARD_BENCH_END' memoria.log
```

Without `SHARD_BENCH_PAGINAS` or `SHARD_BENCH_30S` it runs the full scenario (10
pages; it uses `precarga` without `--paginas`). With `SHARD_BENCH_30S=0` the run
lasts 30 s less, but `final` is no longer the memory after the rest: use it only
to test the script. `muestreo.py` (below) measures the same process by
time.

## Cold disk and memory

```
python3 tools/medir/frio.py $B/shard-ui-bench <copia> /usr/share/fonts   # before a cold run
python3 tools/medir/frio.py --residente <copia>                           # check how much is still in memory
python3 tools/medir/muestreo.py --lanzar --csv memoria.csv -- env SHARD_TIMING=1 SHARD_BENCH=memoria $B/shard-ui-bench --data-dir <copia>
python3 -m unittest discover -s tools/medir                               # tests of these tools (also in CI, Linux job)
```

`muestreo.py` measures the process it launches: no `timeout` or `taskset` in between (the PID would be theirs; with `taskset` it is enough to use `-- taskset … `, which does `exec`). `frio.py` cannot drop anything in tmpfs: the data goes on a real disk.
Its test only runs on ext4/xfs and outside CI; elsewhere it is skipped.
