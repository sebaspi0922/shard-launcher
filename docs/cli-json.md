# CLI en modo `--json`

Contrato de la salida de `shard … --json` para scripts y agentes. Lo que no
aparece aquí (la forma de cada resultado) es la serialización de los tipos del
núcleo y puede ganar campos nuevos; no se quitan ni renombran sin avisar.

## Salida

- **stdout** lleva un único documento JSON: el resultado o el error.
- **stderr** lleva el progreso de descargas (solo sin `--json`) y el log de
  `tracing` (`-v`, `RUST_LOG`). No hay que parsearlo, con dos excepciones. Una:
  `account login` escribe ahí, en una línea, el código que hay que introducir
  (`{"verification_uri": "…", "user_code": "…"}`) en cuanto lo tiene, porque
  stdout no sale hasta que termina el inicio de sesión. La otra son los
  avisos de tarea (`notice`, ver «Avisos de tarea»).
- El resultado es un objeto o una lista, según la orden.
- Cada instancia que sale de `instance list|show|create` y `horizon create` lleva
  `"edition": "java" | "bedrock" | "horizon"` (se deriva de `game.loader`; no está en
  `instance.json`). `instance list --edition <e>` filtra por ella.

### `launch`

`launch` sin `--detach` espera a que se cierre el juego y da
`{"code", "seconds_played"}`. Si con Ctrl+C la CLI deja de esperar, da la
ficha del juego (la misma que `--detach`: `game_id`, `instance_id`, `pid`,
`started_at`) y sale con 0; el juego sigue abierto.

`launch [<inst>] --edition java|bedrock|horizon`: sin instancia abre la de esa
edición jugada más recientemente (`last_played`; si ninguna se jugó, la creada
más recientemente). Sin ninguna, `instance_not_found` (3) con «No <edition> instances.
Create one with `shard instance create <name> --edition <edition>`.».
Con instancia y una edición que no es la suya, `invalid_input`.

## Errores

```json
{"error": "ambiguous_instance", "exit_code": 4,
 "message": "'mi pack' is ambiguous: it could be mi-pack-2, mi-pack; use the id",
 "detail": "'mi pack' is ambiguous: it could be mi-pack-2, mi-pack; use the id",
 "candidates": ["mi-pack-2", "mi-pack"]}
```

```json
{"error": "network", "cause": "no_ca_certs", "exit_code": 5,
 "message": "could not load the system certificates, so HTTPS is unavailable: install the ca-certificates package (or point SSL_CERT_FILE at a certificate file)",
 "detail": "builder error: unexpected error: No CA certificates were loaded from the system"}
```

- `error` es estable (`lcore::Error::kind`); decide con él, no con `message`.
- `message` y `detail` van en inglés (los lee una máquina; la UI traduce por
  `error` y `cause`). Cambian de redacción sin aviso.
- `cause` afina `error` cuando se reconoce el motivo (tabla de abajo); si no
  se reconoce, no aparece. También es estable.
- `detail` es la cadena técnica completa (con lo que dijo la biblioteca de
  red, en inglés). Sirve para informes, no para decidir. En texto sale con
  `-v` como una línea `detail: …` tras `error: …`.
- `candidates` solo aparece en `ambiguous_instance`.
- `existing` solo aparece en `instance_id_case_conflict`: el nombre que ya
  está en `instances/` (casi siempre una carpeta, con instancia o sin ella) y
  solo se diferencia en mayúsculas del id que se iba a crear.
- `backup` aparece si la orden hizo un backup y falló después (`content updates
  --apply`, `doctor --fix` de `install_dependency` o `update_mod`): sirve para
  `shard backup restore`.
- `warnings` aparece si hubo avisos antes del error.
- Los errores de uso de los argumentos los imprime `clap` en texto, no en JSON
  (código 2).

### Causas

| `error` | `cause` | Qué pasó |
|---|---|---|
| `network` | `no_ca_certs` | no se cargó ningún certificado raíz del sistema: no hay HTTPS (en Linux, falta `ca-certificates`) |
| `network` | `tls_cert_time` | el certificado del servidor está caducado o aún no vale: suele ser el reloj del sistema |
| `network` | `tls_cert_untrusted` | el certificado del servidor no es de confianza (proxy o antivirus que inspecciona HTTPS) |
| `network` | `tls` | otro fallo de la conexión segura |
| `network` | `dns` | no se encontró el servidor |
| `network` | `timeout` | el servidor tardó demasiado |
| `network` | `connect` | no se pudo conectar (rechazada, red o host inalcanzable) |
| `network` | `interrupted` | la respuesta se cortó a medias |
| `http_status` | `server_error` | 5xx |
| `http_status` | `rate_limited` | 429 |
| `http_status` | `forbidden` | 401 o 403 |
| `http_status` | `not_found` | 404 |
| `io` | `disk_full` | no queda espacio en el disco |
| `io` | `quota` | se acabó la cuota de disco del usuario |
| `io` | `file_too_large` | el archivo es demasiado grande para el sistema de archivos (FAT32…) |
| `io` | `permission_denied` | no hay permiso para leer o escribir en la ruta |
| `io` | `read_only` | la ruta está en un disco de solo lectura |
| `io` | `not_found` | no existe el archivo o la carpeta |

Los errores de TLS y de certificados no se reintentan: repetir no los arregla.

## Códigos de salida

| Código | Clase | `error` |
|---|---|---|
| 0 | bien | — |
| 1 | fallo interno o de disco | `io`, `json`, `update_rejected`, `horizon_prepare_failed` |
| 2 | uso o entrada no válida | `invalid_input`, `invalid_path`, errores de `clap` |
| 3 | no existe | `instance_not_found`, `account_not_found`, `version_not_found`, `server_not_found` |
| 4 | ambigua | `ambiguous_instance` |
| 5 | red o descarga | `network`, `http_status`, `offline`, `hash_mismatch`, `signature_invalid` |
| 6 | cuenta o credenciales | errores de `auth` (también `microsoft_required`), `curseforge_key_missing`, `secrets` |
| 7 | requisito o estado | `java_required`, `game_already_running`, `instance_running`, `horizon_incompatible`, `instance_id_case_conflict`, `lan_unsupported`, `consent_required`, `server_running`, `server_not_running` |

### `--offline`

Con `--offline` el núcleo no abre ninguna conexión. Lo que necesitaría red
falla con `error: "offline"` y código 5, sin `cause` y con la URL en `message`
(`offline` no es `network`: no hubo fallo de red, se pidió no usarla). Lo que
no la necesita sigue funcionando. Cuando lo que no se hace es ejecutar un
programa y no una petición (`horizon-prepare --prepare`), `message` nombra ese
programa en vez de una URL.

Con las cuentas de Microsoft, los errores de red del login y de la renovación
de tokens (SISU) salían como `network` y ahora salen como `offline`; las
llamadas a los servicios de Minecraft ya no se hacen con `--offline`. El código
de salida es el mismo (5): un script que mire `exit_code` no nota el cambio,
pero uno que decida por `error` o por `cause` tiene que aceptar `offline`.

- `account login`: `offline`.
- `account refresh`, `account profile`, `skin set-url|upload|reset` y
  `cape use|hide` con una cuenta Microsoft: `offline`, tenga o no caducado el
  token.
- `launch` con una cuenta Microsoft: sigue si la sesión guardada tiene el
  token de Minecraft vigente y el perfil; `offline` si el token caducó (unas
  24 h) o falta algo de eso, porque renovarlo necesita red.
- `launch` de una instancia Forge o NeoForge cuyo loader no está instalado:
  `offline`. No se lanza el instalador oficial, que baja librerías por su
  cuenta.
- `horizon prepare <inst>` con la build al día: sale bien, sin cuenta. Si no
  lo está, antes que la red se comprueba la cuenta: sin una cuenta Microsoft
  da `microsoft_required` (6), también con `--dry-run`. Con ella, `--dry-run`
  sale bien y, sin `--dry-run`, es `offline`: no se ejecuta
  `horizon-prepare --prepare`. Antes de eso se instala la versión de
  Minecraft y se busca la Java de la build: si esa Java falta, el error es
  `java_required` (7) y no `offline`.
- `launch` de una instancia Horizon cuya build no está preparada: `offline`,
  por lo mismo (el inicio la prepara antes de arrancar), o `java_required` (7)
  si falta la Java de la build. Con la build al día
  sigue. `horizon-prepare --check` y `--launch-api` sí se ejecutan con
  `--offline`: se dan por modos locales de la build.

Sin cuentas de por medio, `java install` y `update` dan `offline` siempre.
`version install`, `content install|updates|identify`, `modpack install` y
`horizon install|create` dan `offline` cuando tienen que bajar algo: una
versión o un loader sin instalar, mods que consultar o identificar, un modpack
por URL o con archivos que descargar, una build de Horizon sin instalar (o
`latest`, que consulta las releases). Si no hay nada que bajar (la versión ya
está en disco, una instancia sin mods, un `.mrpack` local sin archivos, una
build ya instalada con su tag) salen bien. `version list`, `loader versions` y
`content search|versions` leen una caché en disco y sin red usan la copia
aunque esté vieja: dan `offline` solo si no hay copia (con `--source horizon`
no hay copia en disco: sin red, `offline`). `content search --source
curseforge` (o `--edition bedrock`) sin clave guardada no llega a la red: falla antes con
`curseforge_key_missing` o `secrets` (6). `servers ping` con `--offline` es
`invalid_input` (2).

En el AppImage (`Shard.AppImage --cli …` o el enlace `shard`), si la glibc del
sistema es más vieja que la que piden los binarios, el AppRun no arranca el CLI:
lo dice en stderr, no escribe JSON y sale con 127, como el cargador.

Una instancia se busca por id exacto, por nombre (sin distinguir mayúsculas) o
por prefijo de id. Si el nombre o el prefijo encajan con varias, es
`ambiguous_instance` (4): repite con uno de los `candidates`.

El id de una instancia es el nombre de su carpeta en `instances/`. Crear o
importar una cuyo id solo se diferencia en mayúsculas de una carpeta que ya
existe (`survival` y `Survival`) falla con `instance_id_case_conflict` (7): en
Windows y macOS serían la misma carpeta. Al importar (Prism, Roxy o
`.minecraft`, también con `--dry-run`) no se importa nada. Si ya hay dos así en
disco (copiadas a mano), `instance list` las lista y avisa en `warnings`.

## Avisos

Lo que no impide terminar (una versión que no se pudo comprobar, un archivo sin
hash, un log que no existe) va en `warnings`, una lista de textos:

- Si el resultado es un objeto, los avisos se añaden a su campo `warnings`
  (junto a los que ya traiga, como en `content install` o `modpack install`).
  Si no hay avisos de la CLI, el campo queda como lo da el núcleo.
- Si el resultado es una lista (`instance list`, `content list`…), la lista no
  cambia de forma y los avisos salen en stderr como una línea
  `{"warnings": [...]}`.

Los avisos de importar (`import roxy|dot-minecraft|prism`) y de instalar un
modpack (`modpack install`, con `--dry-run` también) llevan además un tipo
estable, para que una interfaz los muestre en su idioma. Junto a `warnings`
(que sigue siendo la lista de textos, en inglés) va `warning_details`, con un
objeto por aviso y en el mismo orden:

```json
"warnings": ["shaderpacks does not exist; skipped"],
"warning_details": [
  {"kind": "section_missing", "params": {"section": "shaderpacks"},
   "message": "shaderpacks does not exist; skipped"}
]
```

`kind` y los nombres de `params` son estables; `message` es el texto de
`warnings`. `warning_details` lista solo los avisos del núcleo: los que añade la
CLI misma (`out.warn`) salen únicamente en `warnings`, así que esa lista puede
ser más larga. En el plan de Roxy, cada instancia omitida lleva `skipped_notice`
(`kind`, `params`, `message`) junto a `skipped_reason`; en `world list`, un
mundo cuyo `level.dat` no se lee lleva `error_notice` junto a `error`.

## Eventos de progreso

Los eventos del núcleo (los que la CLI pinta como progreso en stderr y los que
reciben las interfaces) se serializan como objetos con `type` en `snake_case`. Por
ejemplo, `progress`:

```json
{"type": "progress", "task_id": 7, "owner": "survival-amigos", "stage": "assets",
 "done": 1834, "total": 3920, "unit": "files"}
```

- `owner` es el id de la instancia a la que pertenece la tarea, para repartir
  el progreso cuando hay dos lanzamientos a la vez. Hoy lo llevan los de la
  preparación de un lanzamiento (`libraries`, `assets` y `java`; no los de
  Horizon ni los de otras tareas como contenido o copias). Es opcional:
  si la tarea no es de una instancia o no se sabe, el campo no sale. Quien no
  lo conoce lo ignora: el resto del objeto no cambia.
- `unit` es `files`, `bytes` o `permille` (0 a 1000).

## Avisos de tarea

Una descarga que no se pudo verificar (hoy, una librería cuyo Maven responde
404 a su `.sha1` y cuyo JSON de versión tampoco trae hash) no impide terminar,
pero la CLI lo dice siempre, con `--json` o sin él, en **stderr**, según
ocurre:

- Sin `--json`, una línea de texto: `warning: <url>: Maven does not publish its SHA-1; could not verify`.
- Con `--json`, el evento del núcleo en una línea (stdout sigue llevando solo
  el resultado):

```json
{"type":"notice","task_id":4,"stage":"libraries","kind":"unverified_download","target":"https://maven.ejemplo/org/q/lib/1/lib-1.jar"}
```

- `type` es siempre `notice`; `task_id` y `stage` son los de la tarea de
  descarga que lo causó (los mismos que en sus eventos de progreso); `kind` dice
  qué avisa (hoy solo `unverified_download`: se bajó sin comprobar) y `target`
  es la URL descargada. `kind` puede ganar valores nuevos.
- Es una línea JSON por aviso, en el orden en que ocurren, mezcladas con las
  líneas del log de `tracing` (que no son JSON): quien las lea debe ignorar las
  que no empiezan por `{`.

El instalador de Forge/NeoForge es distinto: como se ejecuta con Java, su
`.sha1` es obligatorio. Si Maven da 404 a su `.sha1` pero el jar existe, la
orden falla con `invalid_input` (exit 2) y el instalador no llega a ejecutarse;
si el jar tampoco existe, la versión no existe (`version_not_found`, exit 3).
Cualquier otra respuesta al `.sha1` (403, 5xx) o un fallo de red da el error de
red de siempre (`http_status` o `network`, exit 5).

## `--dry-run`

Las órdenes que cambian contenido aceptan `--dry-run`: hacen la misma
resolución y validación, y devuelven lo que harían con `"dry_run": true`, sin
descargar ni escribir nada (salvo cachés de la API y, en `modpack install` con
URL, el propio pack).

### `content install <inst> <proyecto>... [--dry-run]`

Varios proyectos en una orden: todo o nada. Lo que ya está instalado se omite
(`skipped`), así que repetir la orden no cambia nada. `--version` solo vale con
un proyecto.

```json
{
  "instance_id": "mi-pack",
  "dry_run": true,
  "installed": [
    {"kind": "mod", "project_id": "AANobbMI", "project_name": "Sodium",
     "version_id": "SMxNOGZ6", "version_number": "mc1.21.1-0.8.13-fabric",
     "file": "sodium-fabric-0.8.13+mc1.21.1.jar",
     "dependency": false, "already_present": false}
  ],
  "skipped": [
    {"project_id": "P7dR8mSH", "project_name": "Fabric API",
     "reason": "already installed; to change version use the updates"}
  ],
  "warnings": []
}
```

### `content updates <inst> --apply [--dry-run]`

Sin `--apply` devuelve la lista de actualizaciones (`[UpdateAvailable]`). Con
`--apply` hace primero un backup de la instancia (etiqueta «antes de actualizar
contenido») y después aplica todas; si no hay nada que actualizar no hay
backup. Si el backup no se puede hacer (p. ej. con el juego abierto) no cambia
nada. Con `--dry-run` solo lista.

```json
{
  "instance_id": "mi-pack",
  "dry_run": false,
  "backup": {"id": "backup-1796386251", "created_at": 1796386252,
             "size_bytes": 3821726, "pinned": false,
             "label": "antes de actualizar contenido", "automatic": false},
  "updates": [{"kind": "mod", "file": "sodium-fabric-0.8.13+mc1.21.1.jar", "...": "..."}],
  "applied": [
    {"kind": "mod", "file": "sodium-fabric-0.8.14-beta.3+mc1.21.1.jar",
     "from_version": "mc1.21.1-0.8.13-fabric",
     "to_version": "mc1.21.1-0.8.14-beta.3-fabric"}
  ]
}
```

Para volver atrás: `shard backup restore <inst> <backup.id>`. Si una
actualización falla después del backup, el JSON de error lo lleva en `backup`.

### `content enable|disable <inst> <archivo>`

Renombra el archivo (`<f>` y `<f>.disabled`) y devuelve el contenido, sin más
campos. No hace backup ni exige el juego cerrado: es un renombrado reversible
y sin pérdida de datos, y es la acción más frecuente; un backup completo (con
mundos, varios GB) por cada cambio llenaría el disco. Es la excepción a «backup
antes de tocar `mods/`»: actualizar y los arreglos del doctor sí lo hacen. Para
deshacer, la orden contraria.

### `modpack install <archivo|url> [--name N] [--dry-run]`

Con `--dry-run` lee y valida el pack (y, en CurseForge, resuelve sus archivos)
sin crear la instancia:

```json
{
  "dry_run": true,
  "format": "modrinth",
  "name": "Fabulously Optimized",
  "game": {"mc": "1.21.1", "loader": "fabric", "loader_version": "0.19.3"},
  "files_total": 50,
  "files": ["mods/BetterGrassify-1.8.6+fabric.1.21.1.jar", "..."],
  "warnings": []
}
```

## Otras órdenes pensadas para agentes

### `logs <inst> [--tail N] [--crash]`

El final de `latest.log` (200 líneas por defecto; `--tail 0` = todo, hasta
4 MiB) o, con `--crash`, el crash report más reciente. Sin archivo no es un
error: `path` es `null` y hay un aviso. Los tokens de sesión que el juego escribe en
su log (Minecraft 1.7 pone `Session ID is token:…`; también `--accessToken …`,
`accessToken: …` y los JWT de Microsoft) salen como `***`.

```json
{
  "instance_id": "mi-pack",
  "source": "latest",
  "path": "/home/…/instances/mi-pack/game/logs/latest.log",
  "lines": ["[12:00:01] [main/INFO]: …"],
  "truncated": true
}
```

### `instance create <nombre> [--edition java|bedrock|horizon] ...`

`--edition` es `java` si no se pone. Cada edición toma sus flags y rechaza los de
las otras con `invalid_input`:

- `java`: `--mc` (obligatorio), `--loader`, `--loader-version`. `--loader bedrock` o
  `--loader horizon` junto a `--edition java` da `invalid_input` y apunta a `--edition`.
- `bedrock`: `--engine <motor>` y `--build`. Sin `--engine`, el motor del sistema:
  Windows `windows_store`, Linux `bedrock_on_linux`, macOS `blockintosh`.
  `--bedrock <motor>` es el alias de `--edition bedrock --engine <motor>`.
- `horizon`: `--build latest` (o un tag; por defecto `latest`) y `--dry-run`. Igual
  que `horizon create`, con la misma salida.

Para Java, comprueba la versión contra el manifiesto de Mojang (con caché): si no existe,
`version_not_found` (3). Sin red ni caché crea la instancia igualmente con un
aviso. Con `--offline` y el manifiesto de la caché, una versión posterior a la
última que conoce también se crea con un aviso (el manifiesto puede ser viejo).

El loader tiene que ser compatible con la versión de Minecraft, si no sale
`invalid_input` y no se guarda nada: vanilla no lleva `--loader-version` y una
compilación de NeoForge es de su Minecraft (`21.1.x` es de 1.21.1). Forge se
comprueba contra la lista de versiones: la de la caché y, si la versión no está o
no hay lista, con red la pide antes de rechazar (sin red, o si la lista no llega,
no se rechaza nada). Con
`instance set mc` en Forge o NeoForge se suelta la versión del loader (queda «la
más reciente»; `instance set loader` también la suelta). `instance set loader
horizon` se rechaza (la build fija la versión): usa `horizon create`.

`game.loader_version` en `null` es «la más reciente» solo hasta el primer
lanzamiento: Fabric, Quilt, Forge y NeoForge guardan ahí la versión que resolvió
ese lanzamiento y la usan desde entonces (un `instance.json` anterior, sin el
campo, se fija igual la próxima vez que se lanza). Una estable nueva no llega
sola: llega con `instance update-loader`.

### `instance update-loader <inst> [--dry-run]`

Pasa el loader de la instancia a su última estable para la misma versión de
Minecraft. Como un cambio de versión, comprueba antes que sea compatible
(`invalid_input` si no) y hace un backup antes de guardar (`backup`, solo si
cambia); con el juego abierto falla con `instance_running` (7) sin tocar nada.
Si ya está en ella, o en una más nueva elegida a mano, `updated` es `false`.
`from` es `null` si la instancia aún no se había lanzado. Vanilla, Horizon (usa
`horizon update`) y las versiones importadas tal cual dan `invalid_input`.

```json
{"instance_id": "mi-pack", "dry_run": false, "from": "0.16.10", "to": "0.17.0",
 "updated": true, "backup": {"id": "…", "label": "antes de actualizar el loader desde 0.16.10", "...": "..."}}
```

### `instance stop <inst>`

Cierra la partida en marcha de la instancia, también la que abrió otro proceso de
Shard (la app, `launch --detach`, otra CLI): mata su grupo de procesos entero, como
el botón «Detener» de la app, y la deja marcada como cerrada por Shard
(`stop_requested` en `.last_launch.json`) para que quien la vigila no la avise como
un fallo. Solo cierra un proceso que es el juego de esa instancia (su línea de
comandos lleva la carpeta del juego; el pid pudo reutilizarse). Lo no guardado desde
el último autoguardado se pierde. Sin partida que Shard pueda ver (o Bedrock abierto
por la Store, que no deja pid) no hace nada: `stopped` es `false`, con un aviso. Si
a los 5 s el juego sigue vivo (la señal no llegó: sin permiso, `taskkill` denegado),
quita la marca y falla con `instance_running` (7).

```json
{"instance_id": "mi-pack", "stopped": true, "pid": 12345}
```

### `instance duplicate <inst> [--name N]`

Copia la instancia en una nueva con su propio id: `game/` (mundos, mods, config),
`content.json` y los ajustes. No copia sus backups, el registro de su partida, el
deshacer de Doctor, una bisección a medias ni los enlaces simbólicos (como al
importar), y el tiempo de juego empieza de cero. El nombre por defecto es
«<nombre> (copia)»; el id sale del nombre como al crear (`-2`, `-3`… si está
ocupado), así que nunca pisa otra instancia. Con el juego abierto, `instance_running`
(7). En Bedrock solo se copia la ficha: los packs y mundos están en la carpeta del
motor, que comparten. Devuelve la instancia nueva, como `instance show`.

### `lan setup|status|link|off <inst>`

Play with friends over e4mc (`docs/jugar-con-amigos.md`): e4mc publishes a world opened
to LAN through a relay, and friends join with the domain it prints in the log.

- `lan setup <inst> [--switch-to-fabric] [--dry-run]` installs or re-enables e4mc with
  the build for the instance's loader (Fabric, Quilt, Forge or NeoForge) and Minecraft
  version, plus Fabric API where e4mc needs it, and removes an e4mc build that no longer
  fits. On a ready instance it changes nothing (`changed: false`). A Vanilla instance
  fails with `invalid_input` unless `--switch-to-fabric`, which moves it to Fabric after a
  backup. No build for that loader and version: `lan_unsupported` (7). It needs Modrinth:
  offline, `offline`.
- `lan status <inst>` reads the disk only: whether e4mc is in `mods/` and loaded.
- `lan link <inst> [--wait S]` reads the domain from the log of the running game. With
  the game closed, before the world is opened to LAN or after e4mc stops publishing,
  `domain` is `null`. `--wait` keeps checking for up to S seconds while the game runs.
- `lan off <inst>` disables e4mc (`.disabled`) without deleting it and returns the same
  as `lan status`.

```json
{"instance_id": "mi-pack", "dry_run": false, "changed": true, "switched_to_fabric": false,
 "reenabled": false, "install": {"...": "..."},
 "status": {"instance_id": "mi-pack", "installed": true, "enabled": true,
            "file": "e4mc-fabric-6.2.3.jar", "version": "6.2.3"}}
{"instance_id": "mi-pack", "running": true, "domain": "lobo-gris.cl.e4mc.link"}
```

### `host create|list|status|eula|start|stop|invite|logs|update-mods|remove`

Your own Java server for friends (`docs/jugar-con-amigos.md`), made from an instance.
It runs under its own supervisor and keeps running after Shard closes.

- `host create <inst> [--game same|vanilla] [--world W] [--name N] [--dry-run]`: `same`
  is Fabric with the instance's mods (those with `"environment": "client"` and e4mc are
  left out) or Vanilla for a Vanilla instance; other loaders only get `vanilla`. `--world`
  copies `saves/W`; without it the server makes a new world. Returns `{server, mods:
  {copied, left_out}, world}`; with `--dry-run`, the plan.
- `host eula <server>` only works in an interactive terminal: the person reads the link
  and types `yes`. Without it, `start` fails with `consent_required` (7) before
  downloading anything.
- `host start <server>` downloads `server.jar` (and Fabric's libraries) checked by sha1,
  and Java, writes Shard's keys in `server.properties` (`online-mode=true`, the
  allowlist on, `server-ip=127.0.0.1`, the port) and returns the state as soon as the
  process is open; `host status` says `ready`. A taken port moves to the next free one.
- `host stop <server>` sends `stop` and closes it by force after 60 s (`forced`).
- `host invite <server> <player>` adds the player to the allowlist of the running server
  (`server_not_running` when off); `added` is `false` if they were already there.
- `host remove <server>` moves the folder to `hosting/.trash/`.

```json
{"server_id": "con-amigos", "state": "running", "ready": true, "pid": 4242,
 "started_at": 1766250000, "supervised": true,
 "players": {"online": 1, "max": 20, "names": ["Ana"]}}
```

### `doctor <inst> --identify`

Identifica por hash los mods, resource packs y shaders de la instancia: SHA-1
contra Modrinth (`POST /version_files`, una sola consulta en lote) y, solo si
hay clave de CurseForge guardada, la huella de CurseForge de lo que Modrinth no
conoce. Las respuestas se guardan en `cache/doctor-identity.json`: lo
identificado una vez no se vuelve a preguntar, y lo desconocido se repregunta a
los 7 días. Sin red (o con `--offline`) responde con la caché y lo que Shard
anotó al instalar (`content.json`); si quedó algo sin poder consultar,
`"offline": true`.

```json
{
  "files": [
    {"kind": "mod", "file": "sodium-fabric-0.8.13+mc1.21.1.jar", "enabled": true,
     "sha1": "1f2e…", "cached": false,
     "origin": {"source": "modrinth", "project_id": "AANobbMI",
                "project_name": "Sodium", "version_id": "SMxNOGZ6",
                "version_number": "mc1.21.1-0.8.13-fabric",
                "mc_versions": ["1.21.1"], "loaders": ["fabric"]}},
    {"kind": "mod", "file": "casero.jar", "enabled": false, "sha1": "9a…",
     "cached": false, "origin": null}
  ],
  "offline": false,
  "warnings": []
}
```

`mc_versions` es lo que declara la plataforma y no siempre es fiable (un mod
puede declarar solo 26.1 y cargar bien en 26.3); el doctor no lo usa por sí
solo para culpar a un mod.

### Arreglos `install_dependency` y `update_mod`

`shard doctor <inst>` lee los metadatos de cada jar de `mods/`
(`fabric.mod.json`, `quilt.mod.json`, `META-INF/mods.toml`,
`META-INF/neoforge.mods.toml`, con sus jars anidados) y los compara con la
versión de Minecraft y el loader de la instancia antes de lanzar: dependencias
que faltan, versiones que no encajan, `breaks`/`incompatible`, duplicados, mods
de otro loader y jars dañados. Dos tipos de arreglo usan la red:

- `{"type": "install_dependency", "mod_id": "fabric-screen-api-v1"}`: busca en
  Modrinth el proyecto de ese id (con alias: los módulos de Fabric API van a
  `fabric-api`) y la versión cuyo jar trae ese id en el rango que piden los mods.
- `{"type": "update_mod", "mod_id": "sodium", "file_name": "sodium-….jar"}`:
  prueba las versiones del proyecto para la instancia (releases primero, de la
  más nueva a la más vieja), descarga cada candidata a
  `cache/doctor-candidates/` y lee su `breaks`/`depends` (la API de Modrinth no
  los da). Vale la primera que no añade problemas graves; si solo choca con
  mods que la fijan con `=`, esos mods también se cambian en bloque. Puede
  elegir una versión más vieja que la instalada.

`--fix` con estos dos tipos busca antes la versión (sin red falla sin hacer
backup). Con ellos y con `disable_mod`, `delete_instance_file`,
`select_resource_pack` y `set_shader_pack` (los que tocan `mods/`, `config/` u
`options.txt`) hace un backup («antes del doctor») justo antes del primer
cambio, y el mensaje dice su id para `shard backup restore`. Un arreglo
inválido, o que ya estaba aplicado, no hace backup. Con el juego abierto falla
sin tocar nada. Si falla después del backup, el error lleva `backup`.

### Evidencia

Cada diagnóstico puede traer `evidence`: la línea del crash report, del
`hs_err` o de `latest.log` que lo respalda (`line` cuenta desde 1 dentro de lo
leído; en `latest.log` es la cola de 400 KiB).

```json
"evidence": {"source": "latest.log", "line": 4,
             "text": "- Mod 'Sodium' (sodium) 0.9.4-beta.2+mc26.3 is incompatible with version 1.12.0 or earlier of mod 'Iris' (iris), yet a conflicting version is present: 1.11.7+mc26.3!"}
```

Arreglos de packs: `{"type": "select_resource_pack", "file": "…zip"}` añade el
pack a `resourcePacks` de `options.txt`; `{"type": "set_shader_pack", "file":
"…zip"}` cambia `shaderPack=` en `config/iris.properties` u
`optionsshaders.txt`.

### `doctor <inst> --bisect [--timeout S]`

Busca el mod que impide arrancar: lanza el juego con todos los mods, sin
ninguno y después con mitades, y espera en cada prueba a que el log diga que
llegó al menú (`Sound engine started`) o a que se cierre, con `S` segundos como
máximo (240 por defecto). La pantalla de error de carga de Forge/NeoForge cuenta
como fallo. Si una prueba no llega al menú a tiempo, la bisección se corta con
error (`invalid_input`) en vez de culpar a un mod: sube `--timeout`. Tampoco
empieza si un mod activo tiene además su copia `.disabled`. Los mods que otro
necesita (`depends`) se activan siempre con él. Si cada mitad arranca por
separado, busca la pareja que choca.

Antes guarda una instantánea en `instances/<id>/.doctor-bisect/` (qué mods
estaban activos, `options*.txt` y `config/`) y la restaura al terminar, también
si algo falla. Si el proceso muere a medias, `shard doctor`, jugar o la
siguiente bisección la restauran primero. Mientras el proceso que la guardó siga
vivo (su pid va en `state.json`), nadie más la toca: jugar u otra bisección de
esa instancia dan error (`invalid_input`). Si la instantánea tiene más de una
hora, solo se reactivan los mods: `options*.txt` y `config/` se dejan como están,
porque pueden tener cambios del usuario. Solo renombra `.jar` ↔ `.jar.disabled`; no
borra nada ni abre mundos. Esa instantánea no es un backup de la instancia: la
bisección todavía no hace uno antes de tocar `mods/`, `config/` y `options*.txt`.

```json
{"outcome": {"result": "culprits", "files": ["malo.jar"]},
 "steps": [{"enabled": 3, "disabled": [], "started": false},
           {"enabled": 0, "disabled": ["a.jar", "b.jar", "malo.jar"], "started": true}],
 "diagnosis": {"kind": "bisect_culprit", "fix": {"type": "disable_mod", "file_name": "malo.jar"}, "...": "..."}}
```

`result` puede ser `culprits`, `not_reproduced` (con todos los mods arranca),
`fails_without_mods` (no es cosa de mods) o `inconclusive` (con `suspects`).

### `doctor <inst> --auto [--dry-run]` y `doctor <inst> --undo`

«Identificar y arreglar» en una orden: identifica el contenido por hash
(con red), diagnostica y convierte cada diagnóstico con arreglo en una acción.
`install_dependency` y `update_mod` llegan resueltos a una versión exacta de
Modrinth (`changes`); si no se puede (sin red, sin versión compatible), la
acción trae `error` y no se aplica. Dos arreglos sobre el mismo archivo no se
juntan: gana el del diagnóstico más grave.

Con `--dry-run` solo devuelve el plan. Sin él, hace un backup («Doctor:
identificar y arreglar»), aplica las acciones y anota el backup en
`instances/<id>/doctor-undo.json`. `--undo` restaura ese backup completo
(mods, ajustes y mundos al momento anterior al arreglo).

```json
{"instance_id": "mi-pack", "dry_run": true, "offline": false,
 "report": {"healthy": false, "diagnoses": ["..."]},
 "actions": [
   {"diagnosis_id": "missing_dependency", "kind": "missing_dependency",
    "title": "Falta una dependencia de un mod",
    "fix": {"type": "install_dependency", "mod_id": "fabric-screen-api-v1"},
    "description": "instalar fabric-api-0.140.0+26.3.jar (0.140.0+26.3)",
    "changes": [{"replaces": null, "project_id": "P7dR8mSH", "version_id": "…",
                 "version_number": "0.140.0+26.3", "file": "fabric-api-0.140.0+26.3.jar"}],
    "error": null}],
 "backup": null, "results": []}
```

## Bedrock

Minecraft Bedrock con un motor externo. Detalle en [bedrock.md](bedrock.md).

### `bedrock engines`

Siempre los cuatro motores, en este orden. `available` dice si sirve en este
sistema; `detected` es `null` si no está instalado. `install.kind` es
`verified` (`shard bedrock install`), `store` (ficha de la Microsoft Store, `uri`)
o `page` (instrucciones, `url`). `launch` es `process` (Shard sigue el proceso)
o `handoff` (Shard lo abre y deja de seguirlo).

```json
[{"id": "bedrock_on_linux", "name": "BedrockOnLinux", "available": true,
  "detected": {"path": "/usr/bin/bedrock-on-linux", "version": "3.0.2", "via": "path"},
  "install": {"kind": "verified", "url": "https://github.com/…"}, "chooses_version": true,
  "launch": "process", "warning": null, "version_warning": null}]
```

`via` es `path`, `flatpak`, `app_image`, `app` o `store`. `version_warning` sale si
la versión detectada es de otra serie mayor que la probada (se puede lanzar igual) o,
en la Store, si un paquete está registrado pero sus archivos faltan. En la Store,
`detected.version` es la de Minecraft y `detected.preview_version` (solo si está
instalado) la de Preview. `version_warning_notice` (en `bedrock engines` y `engines
status`) es ese mismo aviso como `{kind, params, message}`, para mostrarlo en otro idioma.

### `bedrock versions <motor>`

`[{"id": "1.21.130.4", "channel": "release", "installed": true}]`. Vacía si el
motor no deja elegir (Store, Blockintosh, mcpelauncher). Motor desconocido:
`invalid_input`.

### `instance create <nombre> --edition bedrock [--engine <motor>] [--build B]`

(`--bedrock <motor>` sigue valiendo.) Sin `--mc` ni `--loader`. Guarda `game.loader: "bedrock"`, `game.loader_version`
= el motor y `game.mc` = `latest` (la que tenga el motor), `preview` o la build.
Solo un motor que deja elegir acepta una build (`invalid_input` si no). No
comprueba que el motor esté instalado: eso lo hace `launch`, que da
`invalid_input` con cómo instalarlo. Con un motor de entrega, `launch` emite
`GameStarted` y `GameExited` (código 0, 0 s) seguidos y `launch --print` da
`invalid_input` (no hay comando).

### `content import|list|enable|disable|remove` en Bedrock

Con una instancia Bedrock (`game.loader: "bedrock"`), `content` usa la instalación de
Bedrock ([bedrock.md](bedrock.md#content)); con Java y Horizon no cambia nada, salvo
que ahora `content import <inst> <archivo>` copia un `.zip` o `.hshader` (la
orden de «Añadir archivo»). `--world` con una instancia que no es Bedrock da
`invalid_input`. Con el juego abierto, `import`, `enable`, `disable` y `remove` dan
`instance_running` (código 7) si Shard puede saberlo.

`content list <inst>`: una lista con packs, mundos y plantillas.

```json
[{"type": "behavior_pack", "file": "behavior_packs/Lógica_11111111", "name": "Lógica",
  "version": "1.0.0", "uuid": "11111111-1111-4111-8111-111111111111",
  "marketplace": false, "worlds": ["minecraftWorlds/Ab12Cd34Ef56"]},
 {"type": "world", "file": "minecraftWorlds/Ab12Cd34Ef56", "name": "Survival",
  "version": null, "uuid": null, "marketplace": false,
  "packs": ["11111111-1111-4111-8111-111111111111"]}]
```

`type` es `behavior_pack`, `resource_pack`, `skin_pack`, `world` o `world_template`.
`file` es el id estable para `enable`, `disable` y `remove`. Los packs llevan
`worlds` (ids de los mundos donde están activos) y los mundos `packs` (uuids
activos). `marketplace: true` es un pack cifrado, o sin manifiesto legible: Shard no lo
toca. Sin ninguna cuenta en el motor, salen los packs y no los mundos.

`content import <inst> <archivo> [--world <mundo>]`:

```json
{"installed": [{"kind": "behavior_pack", "uuid": "11111111-1111-4111-8111-111111111111",
                "name": "Lógica", "version": "1.0.0", "folder": "Lógica_11111111",
                "file": "behavior_packs/Lógica_11111111"}],
 "skipped": [{"name": "Texturas", "reason": "Already installed (version 1.2.3)."}],
 "activated": ["behavior_packs/Lógica_11111111"],
 "world": "minecraftWorlds/Ab12Cd34Ef56"}
```

`skipped` dice lo que no se instaló y por qué (ya instalado, Marketplace, manifiesto
roto). Si no se instaló nada y todo falló, o el archivo no trae nada reconocible, da
`invalid_input`. Sin `--world`, `activated` va vacío y `world` es `null`.

`content enable|disable <inst> <id> --world <mundo>` devuelve el elemento de la lista
ya actualizado; sin `--world`, `invalid_input`. Activar activa también las
dependencias instaladas; desactivar quita solo ese pack. `content remove <inst> <id>`
devuelve lo borrado; con un mundo o un pack de Marketplace da `invalid_input`.

## Horizon

Instancias del cliente [Horizon](https://github.com/horizon-rust/horizon) (Rust,
Minecraft 26.3) por su Launch API. Detalle en [horizon.md](horizon.md).
`version_not_found` (3) si la build no está instalada o no hay release que
encaje.

### `horizon install [latest|<tag>] [--dry-run]`

Baja la build de la plataforma, comprueba `SHA256SUMS` contra su firma Ed25519
(clave de Horizon incluida en Shard) y el SHA-256 del archivo, la desempaqueta
y le pregunta `--launch-api`. Con `--dry-run` resuelve la release y comprueba la
firma, sin descargar el archivo. `tag` es la versión con la que se instala: la
de la nightly sale de su título (`nightly-<fecha>-<commit>`), aunque en GitHub
se llame `nightly`; también se puede pedir así.

```json
{"tag": "nightly-2026-12-13-7ec3f5b", "dry_run": true, "already_installed": false,
 "url": "https://github.com/…/download/nightly/horizon-linux-x86_64.tar.gz",
 "sha256": "5f1c…", "size": 98123456, "build": null}
```

### `horizon import <carpeta|.tar.gz|.zip> [--tag T] [--dry-run]`

Una build local (p. ej. `~/.local/share/horizon-launcher/versions/<tag>`). No
copia `.local/`. Sale con el aviso de que no tiene firma comprobada y
`"source": "import"`.

### `horizon builds`

```json
[{"tag": "nightly-2026-11-13-9f42064", "source": "import", "sha256": null,
  "installed_at": 1796386251, "dir": "/…/horizon/builds/nightly-2026-11-13-9f42064",
  "info": {"launch_api": "0.1.1", "horizon": "0.1.0", "minecraft": "26.3", "java_major": 25,
           "client_options": ["--resources", "…"], "prepare_options": ["--prepare", "…"]}}]
```

### `horizon create <nombre> [--build latest|<tag>] [--dry-run]`

Instala la build si falta y crea la instancia (`loader: "horizon"`,
`loader_version` = tag, `mc` = el de la build). `instance create --edition horizon [--build B]
[--dry-run]` hace lo mismo y da la misma salida; `instance create --loader
horizon` sin una build instalada da `version_not_found`.

```json
{"dry_run": false, "instance": {"id": "rust-ms", "game": {"mc": "26.3", "loader": "horizon",
 "loader_version": "nightly-2026-11-13-9f42064"}, "...": "..."}, "build": {"tag": "…", "...": "..."}}
```

### `horizon prepare <inst> [--account A] [--dry-run]`

`horizon-prepare --check`; si no está al día, asegura Minecraft y Java del
`--launch-api`, baja el jar del servidor y ejecuta `horizon-prepare --prepare
--complete --progress json`. Pide una cuenta Microsoft (`microsoft_required`,
6) salvo que ya esté al día. `messages` son las últimas líneas de la
preparación.

```json
{"tag": "…", "output": "/…/horizon/prepared/…", "up_to_date": false, "dry_run": false,
 "messages": ["…asset index Horizon does not know yet… Using it…"]}
```

### `horizon update <inst> [--dry-run]`

Pasa la instancia a la release más reciente; la build anterior se queda en
disco.

```json
{"instance_id": "rust-ms", "dry_run": true, "from": "nightly-2026-11-13-9f42064",
 "to": "nightly-2026-12-13-7ec3f5b", "updated": true}
```

### Registro de mods de Horizon

`content search|versions|install` aceptan `--source horizon` (además de
`modrinth` y `curseforge`); con `--instance` de una instancia Horizon (o, en
`install`, con una instancia Horizon) es la fuente por defecto. Qué se ofrece,
dónde va cada tipo y qué se comprueba, en [horizon.md](horizon.md#mods).
`content list|enable|disable|remove|updates` funcionan igual con los `.hmod`.

- `content search`: la misma página que con Modrinth; `source: "horizon"`, `id` y
  `slug` son el id del registro, `follows` son sus estrellas en GitHub. Con una
  instancia Horizon solo sale lo que su build carga.
- `content versions`: `id` y `version_number` son el número de versión, `loaders`
  es `["horizon"]` y cada archivo trae `sha256` (y `sha1: null`).
- `content install`: el mismo `InstallOutcome`; `file` de un mod es `<id>.hmod`
  (en `horizon-mods/`), sin dependencias. `warnings` dice qué proyectos no firma
  su autor.
- `content list`: los `.hmod` son `kind: "mod"`, `source: "horizon"` si los
  instaló Shard, y `enabled` es lo que dice `horizon-mods.txt`.

Errores: `invalid_input` (2) para un proyecto que no está en el registro, que no
se ofrece (mod nativo, modpack, revocado, otra API o capacidades de más), una
instancia que no es Horizon, un `horizon-mod.toml` que no coincide con el índice o
un índice de schema mayor que 1; `version_not_found` (3) para una `--version` que
el registro no tiene; `hash_mismatch` si el archivo no es el del índice y
`signature_invalid` si su firma no vale. En ningún caso queda nada instalado.

```json
{"instance_id": "rust-ms", "dry_run": false,
 "installed": [{"kind": "mod", "project_id": "additional_lights",
   "project_name": "Additional Lights", "version_id": "3.1.4", "version_number": "3.1.4",
   "file": "additional_lights.hmod", "dependency": false, "already_present": false}],
 "skipped": [],
 "warnings": ["additional_lights: its author does not sign it; only the registry's SHA-256 was checked"]}
```

### `launch <inst> --print` con Horizon

`program` es `horizon-client` (`java` lleva lo mismo por compatibilidad) y
`session_stdin: true`: la sesión va por la entrada estándar y nunca aparece en
`args`.

## Motores

Una lista para los motores de Bedrock y las builds de Horizon. Es la orden que
usa un agente para saber qué falta instalar antes de abrir una instancia.

### `engines status [--edition bedrock|horizon]`

Cada elemento trae `edition` y los mismos campos que `bedrock engines`. Horizon
es un solo elemento: `id: "horizon"`, `available: true`, `detected` con la build
instalada más nueva (`version` es su tag, `path` su carpeta; `null` si no hay
ninguna), `install` `{"kind": "verified", "url": <releases>}`, `chooses_version:
true`, `launch: "process"` y el campo extra `builds` con los tags instalados, del
más nuevo al más viejo. `--edition java` da `invalid_input`: Java no usa motores.

```json
[{"edition": "horizon", "id": "horizon", "name": "Horizon", "available": true,
  "detected": {"path": "/…/horizon/builds/v0.2.0", "version": "v0.2.0", "via": null},
  "install": {"kind": "verified", "url": "https://github.com/…/releases"},
  "chooses_version": true, "launch": "process", "warning": null,
  "version_warning": null, "builds": ["v0.2.0"]}]
```

### `engines install <motor> [--build <tag>] [--dry-run]`

`bedrock_on_linux` y `blockintosh` hacen lo de `bedrock install`; `horizon`, lo de
`horizon install [latest|<tag>]` (`--build`, `--dry-run`). `--build` y
`--dry-run` solo valen con `horizon`. Un motor desconocido, o uno que Shard no
instala (Store, mcpelauncher), da `invalid_input` con dónde conseguirlo.
`bedrock engines|install` y `horizon builds|install` siguen igual.

### `content search|versions|install` en Bedrock (CurseForge)

Con `--edition bedrock`, o con `--instance` de una instancia Bedrock (`content install`
con una instancia Bedrock), el contenido viene de CurseForge con la clave del usuario
([bedrock.md](bedrock.md#from-curseforge)). Sin clave: `curseforge_key_missing` antes de
la red. `--mc`, `--loader` y `--source modrinth` dan `invalid_input`, igual que un `--type`
de Java (`mod`…) en Bedrock o uno de Bedrock (`addon`, `texture`, `world`) en Java, y
`--edition` que no coincide con la de `--instance`.

`content search <texto> --edition bedrock [--type addon|texture|world]` (por defecto
`addon`): la misma página que en Java, con `kind: null` y dos campos más por proyecto.

```json
{"items": [{"source": "curseforge", "id": "123456", "slug": "armas", "kind": null,
            "title": "Armas", "description": "…", "author": "Ana", "icon_url": null,
            "downloads": 1200, "follows": 0, "categories": [], "date_modified": null,
            "type": "addon",
            "website_url": "https://www.curseforge.com/minecraft-bedrock/addons/armas"}],
 "offset": 0, "limit": 20, "total": 1}
```

`type` es `addon`, `texture`, `world` o `null` (una clase que Shard no ofrece).

`content versions <proyecto> --edition bedrock`: la lista de versiones de siempre, solo
con archivos disponibles y de Bedrock (`.mcpack`, `.mcaddon`, `.mcworld`, `.mctemplate`,
`.zip`). Si el autor no deja bajarlo desde otras apps, el archivo sale con `url: ""` y
`fallback_url: true`. Un proyecto que no es de Bedrock da `invalid_input`.

`content install <inst> <proyecto>… [--version <fileId>] [--world <mundo>] [--dry-run]`:

```json
{"instance_id": "bedrock", "dry_run": false,
 "projects": [{"project_id": "123456", "project_name": "Armas", "version_id": "5550001",
               "version_number": "Armas 1.2", "filename": "armas.mcpack",
               "sha1": "…",
               "installed": [{"kind": "behavior_pack", "uuid": "11111111-…", "name": "Armas",
                              "version": "1.2.0", "folder": "Armas_11111111",
                              "file": "behavior_packs/Armas_11111111"}],
               "skipped": [], "activated": ["behavior_packs/Armas_11111111"],
               "world": "minecraftWorlds/Ab12Cd34Ef56"}],
 "warnings": []}
```

Cada proyecto lleva lo de `content import` (`installed`, `skipped`, `activated`,
`world`). Antes de bajar nada se comprueban todos: si uno falla, no se baja ninguno. Con
`--dry-run` esas listas van vacías y no se baja nada. `warnings` avisa de los archivos sin
SHA-1 en la API. Si el autor no deja bajarlo desde otras apps, `invalid_input` con la
página del proyecto (bájalo e impórtalo con `content import`); un SHA-1 que no coincide da
`hash_mismatch` y no instala nada. Con el juego abierto, `instance_running` si Shard puede
saberlo.

## `shard mcp`

Servidor [MCP](https://modelcontextprotocol.io) por stdio con herramientas
gruesas sobre el núcleo para lo frecuente, `find_command` y `run_command` para el
resto de la CLI y la skill como recurso `shard://skill/SKILL.md`. Usa `--data-dir` y `--offline` igual que el
resto del CLI. Configuración típica de un cliente:

```json
{"mcpServers": {"shard": {"command": "shard", "args": ["mcp"]}}}
```

It also serves three short skills through the MCP Skills extension
(`io.modelcontextprotocol/skills`, SEP-2640): `create-and-launch`, `crash-doctor` and
`mods-and-packs`, each one `skill://<name>/SKILL.md` from `skills/mcp/`, read with
`resources/read`. Claude Code (generally available since 2.1.353) shows them as
`<server>:<name>`: `shard:crash-doctor` with the configuration above. Clients without the
extension get the same guidance from the tools and `shard://skill/SKILL.md`.

| Herramienta | Qué hace | Anotaciones |
|---|---|---|
| `list_instances` | instancias, cada una con su `edition`; con `edition`, solo las de esa edición | solo lectura |
| `instance_details` | ajustes, contenido y backups de una instancia. En Bedrock, `content` son los packs, mundos y plantillas del motor (lo que da `content list`); si no se pueden leer, `content` vacío y el error en `content_error` | solo lectura |
| `diagnose` | doctor + último crash report + final de `latest.log`; si una bisección quedó a medias, primero la deshace | destructiva |
| `search_content` | busca en Modrinth por versión y loader (o los de una instancia); `source: "horizon"` busca en el registro de mods de Horizon, la fuente por defecto con una instancia Horizon; con `edition: "bedrock"` o una instancia Bedrock, add-ons, texturas o mundos en CurseForge | solo lectura, red |
| `check_updates` | actualizaciones disponibles | solo lectura, red |
| `create_instance` | crea una instancia vacía (valida la versión). `edition` (`java`, `bedrock`, `horizon`), `engine` (Bedrock) y `build` (Bedrock, Horizon); `bedrock` sigue valiendo como alias de `edition: "bedrock"` con ese motor, pero ya no sale en el esquema. Con `horizon` descarga la build si falta y añade `build` al resultado | escribe, no destructiva |
| `launch_instance` | abre el juego (`instance` o `edition`: la jugada más recientemente); no espera a que se cierre y devuelve la ficha de `launch --detach`; si una bisección quedó a medias, primero la deshace | destructiva |
| `engines_status` | motores de Bedrock y builds de Horizon, con su `edition`; con `edition`, solo los de esa edición; con `engine` (un motor de Bedrock), las versiones que deja elegir (lo que daba `bedrock_engines`) | solo lectura, red con `engine` |
| `install_engine` | descarga y comprueba un motor (`engine`, `build`, `dry_run`) | escribe, no destructiva, red |
| `install_modpack` | instala un modpack en una instancia **nueva** (`dry_run`) | escribe, no destructiva |
| `install_content` | instala proyectos y dependencias (`dry_run`); en una instancia Horizon, del registro de Horizon; con una instancia Bedrock, proyectos de CurseForge (`world` los activa en ese mundo); sin `dry_run` pide `confirm: true` | backup antes (no en Bedrock), destructiva |
| `update_content` | aplica todas las actualizaciones (`dry_run`); sin `dry_run` pide `confirm: true` | backup antes, destructiva |
| `import_content` | instala un archivo local (`world` activa los packs en un mundo de Bedrock); pide `confirm: true` | escribe; destructiva porque en Bedrock reemplaza un pack con el mismo uuid |
| `set_content_enabled` | activa o desactiva un archivo (Bedrock: un pack en el mundo `world`) | backup antes si cambia algo (no en Bedrock), destructiva |
| `remove_content` | borra un archivo de contenido (en Bedrock, packs y plantillas); pide `confirm: true` | backup antes (no en Bedrock), destructiva |
| `apply_fix` | aplica el arreglo de un diagnóstico; pide `confirm: true` | backup antes si toca archivos, destructiva |
| `create_backup` | backup manual de una instancia (`label` opcional), como `backup create` | escribe, no destructiva |
| `restore_backup` | vuelve a un backup; pide `confirm: true` | guarda el estado actual antes, destructiva |
| `read_logs` | final de `latest.log` de la partida en marcha o la última (`lines`, 200 por defecto, hasta 2000) o, con `crash`, del crash report más reciente; lo mismo que `logs` (tokens de sesión como `***`), sin seguir el archivo | solo lectura |
| `stop_instance` | cierra la partida en marcha de una instancia, la haya abierto quien la haya abierto; lo mismo que `instance stop`; pide `confirm: true` | destructiva |
| `find_command` | busca en el catálogo de órdenes de la CLI que corre `run_command` (por texto con `query` o un grupo entero con `group`; sin nada, los grupos) y devuelve el esquema de cada una | solo lectura |
| `run_command` | corre una orden del catálogo en el proceso y devuelve su JSON de `--json`; las destructivas piden `confirm: true` | anotaciones del peor caso: destructiva, no idempotente, red |

`confirm` es nuevo en `remove_content`, `restore_backup`, `import_content`,
`apply_fix` y, salvo con `dry_run: true`, `install_content` y `update_content` (cambio
de contrato): sin `confirm: true` dan `invalid_input` y no tocan nada. Lo piden las
que borran, reemplazan o instalan algo; la misma operación por `run_command` lo pide
igual (un test compara cada herramienta con su orden del catálogo). `destructiveHint`
es más amplio: también lo llevan las que cambian una instancia de forma reversible
(`set_content_enabled`, `diagnose`, `launch_instance`), que no piden `confirm`. Con 22
herramientas, lo que no tiene una propia va por `find_command` + `run_command`.

### `find_command` y `run_command`

El catálogo sale del árbol de clap de la CLI: cada subcomando hoja es una orden, con
la ayuda de clap como descripción. Qué es de solo lectura, escritura o destructivo,
el ejemplo y lo que queda fuera se declaran en `core/src/bin/shard/catalog.rs`
(`TABLE`, con `ARG_RULES` para los valores de argumentos que cambian lo que se pide);
un test recorre el árbol y falla si aparece una orden sin decidir o marcada como
pendiente que ya existe, y otro guarda los argumentos de cada orden y falla si
aparece uno nuevo sin decidir.

1. `find_command` sin argumentos da `{groups: [{group, description, commands}]}`.
   Con `query` (todas sus palabras en la ruta o la descripción) o `group`, da
   `{commands, total}` y por orden: `command` (la ruta, p. ej. `instance set`),
   `description`, `status` (`available`, `use_tool`, `excluded`, `pending`),
   `access` (`read`, `write`, `destructive`), `confirm_required` (con
   `confirm_reason` si la orden no es destructiva y aun así lo pide), `tool` (una
   herramienta dedicada que hace lo mismo y conviene más), `args` (esquema JSON con
   tipo, `enum`, `default` y descripción de cada argumento), `example` y, si hay,
   `excluded_args`, `confirm_when` (valores de argumentos que también piden
   `confirm`, con `reason`) y `excluded_values` (valores que no se aceptan, con
   `reason`; tampoco salen en el `enum`). Las excluidas traen `reason`.
2. `run_command` con `command` (la ruta), `args` (objeto con los argumentos por su
   nombre del esquema: textos, números, `true`/`false` en los flags y listas en los
   repetibles) y `confirm`. Construye el argv (`shard --json <ruta> --opcion=valor
   -- <posicionales>`, sin shell) y corre la misma función que la CLI en el
   proceso del servidor. Devuelve el documento de `--json`; los avisos de un
   resultado que es una lista van en un segundo bloque `{"warnings": [...]}`, y un
   error, con el cuerpo de arriba (más `backup` si se llegó a hacer uno).
3. Antes de correr nada da `invalid_input` si la orden no está en el catálogo (o es
   inventada), si un argumento no es de su esquema o tiene un valor excluido, si
   falta `confirm: true` donde se pide o si clap no acepta los valores. Con
   `dry_run: true` nunca se pide `confirm`.

```json
{"command": "instance set", "args": {"instance": "mi-pack", "key": "memory-mb", "value": "4096"}}
{"command": "world delete", "args": {"instance": "mi-pack", "folder": "New World"}, "confirm": true}
```

Destructivas (piden `confirm: true`): `instance delete`, `instance purge`,
`instance stop`, `backup restore`, `backup delete`, `world delete` (pone el `--yes`
de la CLI), `datapack remove`, `content remove`, `content import`, `content install`
(salvo `--dry-run`) y `servers remove`. Además piden `confirm` según sus argumentos
(`confirm_when`): `doctor` con `--fix`, `--auto` o `--undo` (sin ellos diagnostica,
como `diagnose`), `content updates --apply` (como `update_content`) e `instance set
jvm-args` (los argumentos de la JVM pueden cargar código con `-javaagent`). También
`import prism` e `import roxy` (salvo `--dry-run`), con `confirm_required` y
`confirm_reason`: traen de una carpeta ajena a Shard los argumentos de la JVM de las
instancias, y Roxy además sus Java (sin `--no-link`), que luego ejecuta
`launch_instance`. `launch`
y `logs` no van por `run_command`: tienen `launch_instance` y `read_logs`.

`run_command` no acepta rutas de programas: `instance set java-path` (la Java que
luego ejecuta `launch_instance`) sale de `excluded_values` y `horizon import` (una
build local sin firma comprobada que pasa a ser el programa que se lanza) está
excluida.

Fuera a propósito, con su motivo:

| Orden | Motivo |
|---|---|
| `account *` | cuentas, inicio de sesión y tokens se quedan con el usuario |
| `settings set-curseforge-key`, `settings clear-curseforge-key` | guardan o borran la clave de CurseForge: los agentes no leen ni escriben secretos |
| `skin *`, `cape *` | cambian la skin o la capa en los servidores de Mojang |
| `mcp` | arranca este mismo servidor |
| `skill install` | escribe en las carpetas del propio agente (`~/.claude`, `~/.codex`) |
| `skill show` | es el recurso `shard://skill/SKILL.md` |
| `backup run-scheduler` | una pasada del programador, para un temporizador del sistema; para un backup ya, `create_backup` |
| `update --install` | instalar una versión nueva reemplaza el programa en marcha; comprobar sí se puede |
| `doctor --bisect` (y `--timeout`) | lanza el juego una y otra vez durante minutos: se corre en una terminal |
| `horizon import` | la build local no lleva firma comprobada y pasa a ser el programa que lanza Horizon; `horizon install` baja una firmada |
| `instance set java-path` | apunta la instancia a un programa que luego se ejecuta: lo cambia el usuario en la app o en una terminal |

Pendiente: `modpack export` (exportar una instancia Java como `.mrpack`, con los
archivos de Modrinth por hash y URL en `modrinth.index.json` y el resto en
`overrides/`) aún no existe en la CLI; el catálogo lo lista como `pending`.

Las descripciones de las herramientas y de sus parámetros, las `instructions` y
los recursos van en inglés, con `title` y las cuatro anotaciones
(`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) en cada
herramienta; los conjuntos cerrados (`edition`, `loader`, `kind`, `engine`)
salen como `enum` en el esquema, sin dejar de aceptar lo de antes. También van
en inglés las etiquetas de los backups que hace el MCP (`before removing <file>`…),
los `warnings` de `create_instance` y la skill (`skills/shard/SKILL.md`, que el
MCP sirve como recurso). El servidor se presenta como `shard` con la versión de
Shard. `bedrock_engines` y `list_content` ya no existen: sus datos están en
`engines_status` (con `engine`) y en `instance_details`.

Cada resultado es el mismo JSON que da la CLI con `--json`. Las herramientas
que hacen backup devuelven también su `backup`; `set_content_enabled` lo hace
aunque `content enable|disable` no, porque lo llama un agente y no un clic. Un
error del núcleo llega como resultado con `isError: true` y el cuerpo de arriba
(`error`, `message`, `detail` y, si se reconoce, `cause`), sin `exit_code`.
