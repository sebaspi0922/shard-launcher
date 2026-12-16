# Medir la UI

Herramientas para medir shard-ui de forma repetible. Solo miden: no cambian el
comportamiento si no se definen las variables. Un binario instrumentado sale de
`tools/medir-renderers/preparar.sh` (`shard-ui-bench`); el normal también
imprime los sellos `SHARD_T` con `SHARD_TIMING=1`.

## Sellos (`SHARD_TIMING=1`, stderr)

```
SHARD_T fase=<fase> ms=<desde main> unix_us=<µs desde epoch> [clave=valor …]
SHARD_READY ms=… unix_us=… n=<instancias>          el modelo de Inicio ya tiene las instancias
```

Fases del arranque: `tracing args runtime libs select ventana union ajustes
prefs controladores shell sysinfo doctor_new settings_new ajustes_ui load
primer_arranque show primer_frame`, más `core_open` y `reconcile`, que salen del hilo del runtime
mientras el principal está en `libs`/`select`/`ventana`: pueden aparecer antes
de `select` o después de `ventana`, según quién tarde más. `union` es cuando el
hilo principal ya tiene el núcleo y los ajustes (espera lo que falte de
`reconcile`). Después: `style_cards` (las
tarjetas de estilo de Ajustes, la primera vez que se abre la pantalla) y
`miniatura` (llega la miniatura de la foto de fondo, decodificada en otro
hilo), `instancia_abre`,
`instancia_cargada`, `pestana`, `listed`/`loaded` (con `tab=`; en Contenido,
`icons_list` es la lista de iconos y `loaded` que ya no queda ninguna imagen por
llegar; en Capturas, `loaded` sale también sin capturas o si fallan), `search_filters`,
`search_fetch`, `search_page` (`vigente=` y `ok=`), `search_icons_done`. `SHARD_FIRST_FRAME` sigue
saliendo por stdout. `unix_us` es el reloj de `SHARD_FRAME` y `SHARD_ROUTE`.

Los sellos marcan cuándo el dato llega al modelo de la UI, no cuándo se ve:
`SHARD_READY` es `set_instances` (el primer `SHARD_FRAME` posterior, mismo reloj
`unix_us`, es el pintado real; en una corrida salió 28 ms después), y
`SHARD_T fase=primer_frame aprox=1` sale justo tras `show`, sin esperar a un
fotograma (con el renderer por software es la primera vuelta del bucle tras
`show`, no el pintado). `listed` (Mundos y Copias) sale con la lista ya aplicada al modelo y
esas pestañas no tienen `loaded`; solo Contenido y Capturas lo tienen. Para
«tiempo hasta verlo», cruzar el sello con el siguiente `SHARD_FRAME`. En Wayland
también vale el primer `wl_surface.attach` de `WAYLAND_DEBUG=1`: libwayland
imprime el reloj real en µs módulo 2^32 como `[ms.µs]`, así que se pasa a ms
desde `main()` con el `unix_us` de los sellos (`ms` y `unix_us` dan el inicio).

`tools/medir-arranque.sh A=<binario> B=<binario> <salida> [corridas]` compara
dos binarios (A/B intercalado) hasta `primer_frame`, es decir hasta `show` y no
hasta un fotograma pintado. Las corridas que no llegan a `primer_frame` dentro de
`LIMITE` segundos (5) se descartan y el resumen dice cuántas válidas quedan.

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

`--ligera` hace la pesada en segundos (para probar los guiones). `instancias` y
`pesada` dan los mismos bytes cada vez con la misma zlib (los PNG de las capturas dependen de ella; reloj fijo; `pesada --ahora SEGUNDOS`
lo cambia): se pueden comparar con `sha256sum`. `precarga` no: `fetched_at` es la
hora real. Cada corrida debe empezar con `cp -a` de la plantilla y, para
Contenido en caché caliente, con `precarga` justo antes.

## Guiones (`SHARD_BENCH`)

```
WAYLAND_DISPLAY=shard-bench SHARD_TIMING=1 SHARD_BENCH=arranque taskset -c 4-7 $B/shard-ui-bench --data-dir <copia>
```

`arranque`, `instancia` (instancia `SHARD_BENCH_INSTANCIA`, por defecto
`pesada`), `contenido`, `skins` (necesita una cuenta de Microsoft con skin:
sin visor lo anota y termina) y `memoria`; `1` es el de los renderers. Salida:
`SHARD_PHASE`, `SHARD_MEM`, `SHARD_FRAME`, `SHARD_BENCH_END` (con `invalida=` y
`red=`). `SHARD_BENCH_MAX` (con cualquier valor) maximiza la ventana en vez de usar la de
1120×640.

Una corrida con `SHARD_BENCH_TIMEOUT` (un hito no llegó) o `SHARD_BENCH_ABORT`
no vale: `SHARD_BENCH_END` lleva `invalida=1` y el proceso sale con código 3
(la excepción es `skins` sin visor, que anota el `TIMEOUT viewer` y sale con 0).
Un `SHARD_BENCH` que no sea uno de esos nombres (el guion de los renderers solo
vale con `1`: `true` no sirve), o sin `SHARD_TIMING=1`, sale con código 2 antes de
abrir la ventana.

### Instancia, contenido y memoria: sin red

`contenido` (y las páginas de Contenido de `memoria`) miden la búsqueda con la
caché de `precarga`, no la red. `instancia` mide la pestaña Contenido de la
instancia: al abrirla la UI pide a Modrinth los iconos (`GET /projects` de los
archivos rastreados y `POST /version_files` con el SHA-1 de los demás) y las
actualizaciones (`POST /version_files/update`). `precarga` deja en caché los
dos primeros (los proyectos valen 30 min; los SHA-1 sin proyecto quedan en
`cache/content-icons.json` como «Modrinth no los conoce»); las actualizaciones
no tienen caché: sin red fallan (sin aviso) y no entran en ningún sello. El guion no aísla nada: con red, la UI pide
también `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` (no
está en la plantilla y queda en `cache/http`) y, pasados 300 s desde `precarga`,
las búsquedas caducan y van a Modrinth de verdad. Para la corrida de referencia,
sin red y con `precarga` justo antes:

```
python3 tools/medir/fixtures.py precarga <copia>
WAYLAND_DISPLAY=shard-bench unshare -rn env SHARD_TIMING=1 SHARD_BENCH=contenido taskset -c 4-7 $B/shard-ui-bench --data-dir <copia>
WAYLAND_DISPLAY=shard-bench unshare -rn env SHARD_TIMING=1 SHARD_BENCH=instancia SHARD_BENCH_ICONOS=100 taskset -c 4-7 $B/shard-ui-bench --data-dir <copia>
```

`SHARD_BENCH_ICONOS=100` (10 con `--ligera`) es el número de iconos que debe
traer la lista de Contenido de `pesada`: sin `precarga` y sin red
la lista llega vacía y `loaded` sale igual, y con el límite el guion lo cuenta
como `SHARD_BENCH_TIMEOUT icons_list…` en vez de medir una pestaña sin iconos.

(`unshare -rn` abre un espacio de red vacío sin ser root; el socket de Wayland
es un archivo y sigue sirviendo.) El driver lo exige: `instancia`, `contenido` y
`memoria` salen con código 2 si el proceso tiene una ruta por defecto por una
interfaz que no es `lo`, salvo con `SHARD_BENCH_RED=1`. Correr con red es otra
variante: sus números no se comparan con los de referencia (`SHARD_BENCH_END`
lleva `red=1` para distinguirlas) y `icons_list` puede tardar lo que tarde Modrinth. Sin red y sin `precarga` (o con la caché
vencida) la búsqueda falla: el guion lo detecta (`search_page ok=0`), escribe
`SHARD_BENCH_ABORT busqueda` y termina en vez de medir consultas vacías.

### Memoria (`SHARD_BENCH=memoria`)

El escenario fijo de uso: Inicio 10 s, Instancias, Contenido con la página 1 y
«cargar más» hasta la página N, abrir la instancia (por defecto `pesada`),
Capturas, Mundos, vuelta a Inicio y un reposo antes de la última muestra
(`final`). Cada punto imprime `SHARD_MEM <nombre> pss_kb rss_kb hwm_kb`
(`inicio_10s`, `instancias`, `contenido_p1`…`contenido_pN`, `capturas`,
`mundos`, `final`). Variables del guion (todas opcionales):

| Variable | Por defecto | Efecto |
| --- | --- | --- |
| `SHARD_BENCH_PAGINAS=N` | `10` | Páginas de Contenido que carga (`contenido_p2`…`contenido_pN`). Con `1` o menos, solo la primera. Si pide más que las de `precarga --paginas`, la búsqueda falla y el guion termina con `SHARD_BENCH_ABORT busqueda`. |
| `SHARD_BENCH_30S=0` | `1` | Con `0` se salta el reposo de 30 s antes de `final`; con cualquier otro valor (o sin definirla) espera. |
| `SHARD_BENCH_INSTANCIA=ID` | `pesada` | Instancia que abre. |
| `SHARD_BENCH_RED=1` | sin definir | Permite correr con red (otra variante: `red=1` en `SHARD_BENCH_END`). |

Procedimiento (3 páginas de Contenido y el reposo de 30 s):

```
B=~/bench-shard/$(git rev-parse --short HEAD); F=~/bench-shard/fixtures
cp -a $F/pesada <copia>
python3 tools/medir/fixtures.py precarga <copia> --paginas 3    # valen 5 min: justo antes de cada corrida
WAYLAND_DISPLAY=shard-bench unshare -rn env SHARD_TIMING=1 SHARD_BENCH=memoria SHARD_BENCH_PAGINAS=3 SHARD_BENCH_30S=1 \
  taskset -c 4-7 $B/shard-ui-bench --data-dir <copia> 2> memoria.log
grep '^SHARD_MEM\|^SHARD_BENCH_END' memoria.log
```

Sin `SHARD_BENCH_PAGINAS` ni `SHARD_BENCH_30S` corre el escenario completo (10
páginas; usa `precarga` sin `--paginas`). Con `SHARD_BENCH_30S=0` la corrida
dura 30 s menos, pero `final` ya no es la memoria tras el reposo: úsalo solo
para probar el guion. `muestreo.py` (más abajo) mide el mismo proceso por
tiempo.

## Frío de disco y memoria

```
python3 tools/medir/frio.py $B/shard-ui-bench <copia> /usr/share/fonts   # antes de una corrida en frío
python3 tools/medir/frio.py --residente <copia>                           # comprobar cuánto sigue en memoria
python3 tools/medir/muestreo.py --lanzar --csv memoria.csv -- env SHARD_TIMING=1 SHARD_BENCH=memoria $B/shard-ui-bench --data-dir <copia>
python3 -m unittest discover -s tools/medir                               # pruebas de estas herramientas (también en CI, job de Linux)
```

`muestreo.py` mide el proceso que lanza: sin `timeout` ni `taskset` por medio (el PID sería el de ellos; con `taskset` basta `-- taskset … `, que hace `exec`). `frio.py` no puede soltar nada en tmpfs: los datos van en un disco de verdad.
Su prueba solo corre en ext4/xfs y fuera de CI; en otro sitio se salta.
