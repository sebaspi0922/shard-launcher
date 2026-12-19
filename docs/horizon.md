# Instancias Horizon

[Horizon](https://github.com/horizon-rust/horizon) es un cliente de Minecraft Java
26.3 escrito en Rust (LGPL-3.0-or-later). Shard lo lanza como un programa
aparte con su *Launch API* (experimental, línea 0.1): no lo incluye ni lo
redistribuye, y no usa `horizon-launcher`.

## Qué hace Shard

| Paso | Cómo |
| --- | --- |
| Build | `horizon install` baja `horizon-<plataforma>` de las releases de GitHub y comprueba la firma de `SHA256SUMS` (Ed25519 sobre `horizon release <versión>\n` + `SHA256SUMS`) con la clave de `crates/horizon-release-sign/release-keys.txt`, y después el SHA-256 del archivo. Una release normal firma su tag en `SHA256SUMS.sig`. La nightly (tag móvil `nightly`) se instala como la versión de su título (`Nightly 2026-12-13 · 7ec3f5b` → `nightly-2026-12-13-7ec3f5b`) y solo con `SHA256SUMS.v2.sig`, firmada para esa versión exacta; su `SHA256SUMS.sig` firma el canal y la tiene cualquier nightly vieja. `horizon import` acepta una carpeta o archivo local, sin firma. |
| Compatibilidad | `horizon-client --launch-api` y `horizon-prepare --launch-api` antes de usar la build. Solo la línea 0.1 y solo opciones que la build lista. |
| Preparar | `horizon-prepare --prepare --minecraft-dir <datos de Shard> --server-jar … --java-home … --output horizon/prepared/<tag> --complete --progress json`, con los archivos de 26.3 y la Java 25 de Shard. Mojang republica el JSON de una versión (cambia el índice de assets y a veces librerías, como `lwjgl-freetype` en 26.3; los jars no) y una build solo acepta los que fija su `research-lock.json`: si el de Shard no es uno de esos, se baja de piston-meta el que fija la build, por su SHA-1, con las librerías que pida y falten, y se pasa con `--version-json`, como hace horizon-launcher. Antes de cada inicio, `--check`. |
| Lanzar | `horizon-client --resources … --game-dir <inst>/game --home <inst>/game … --session-stdin`. El JSON de sesión (`name`, `uuid`, `access_token`, `user_type: "msa"`) se escribe en la entrada estándar y se cierra; el log de Shard oculta el token. |
| Fin | Código 0, 1, 2, 101 o 75. `Horizon: crash report saved to <ruta>` cuenta como crash report. |

## Cuenta

Solo cuentas Microsoft (`microsoft_required` con offline o Shard). Es la
condición que Horizon pide a los launchers externos: arrancar solo para quien
tiene Minecraft: Java Edition, y bajar el jar del servidor solo para esa
persona. Shard ya comprueba que la cuenta tiene el juego al iniciar sesión.

## Disco

```
horizon/builds/<tag>/        la build entera (horizon-client, horizon-prepare, research-lock.json, exporters/)
horizon/builds/<tag>.json    origen (release o import), sha256 y la respuesta de --launch-api
horizon/prepared/<tag>/      recursos que escribe horizon-prepare (~1 GB con los sonidos)
horizon/server/<mc>.jar      jar del servidor para la primera preparación
horizon/versions/<mc>/<sha1>.json  JSON de la versión que fija la build, si el de Shard es otro
instances/<id>/game/         saves, options.txt, resourcepacks/, shaderpacks/, horizon-mods/, horizon-mods.txt, logs/
```

`horizon update` no borra la build anterior: GitHub solo tiene la nightly de
hoy y conviene poder volver.

## Origen de las builds

Por defecto `https://api.github.com/repos/horizon-rust/horizon/releases`. El
ajuste `horizon_releases_url` de `settings.json` lo cambia si el origen se
muda; la firma se sigue comprobando con la clave de Horizon. Las releases
`launcher@…`, `sdk-…` y `mod-index-…` no traen el archivo de la build y no se
eligen. Probado el 17-dic-2026 con la nightly del 13-dic (`7ec3f5b`): instala,
crea la instancia y `prepare`/`launch` piden la cuenta Microsoft.

## CLI y MCP

```
shard horizon install [latest|<tag>] [--dry-run]
shard engines status --edition horizon
shard engines install horizon [--build latest|<tag>] [--dry-run]
shard instance create <nombre> --edition horizon [--build latest|<tag>] [--dry-run]
shard instance list --edition horizon
shard launch --edition horizon
```

`instance create --edition horizon` hace lo mismo que `shard horizon create` (que
sigue existiendo) y da la misma salida. `launch --edition horizon` abre la
instancia Horizon jugada más recientemente. En el MCP, `create_instance` con
`edition: "horizon"` (y `build`) descarga la build si falta y crea la instancia;
`launch_instance` la abre. `engines status` y `engines install horizon` repiten
`horizon builds` e `install` junto a los motores de Bedrock (MCP: `engines_status`,
`install_engine`). El resto de órdenes, en [cli-json.md](cli-json.md#horizon).

## Mods

Shard instala mods, shaders, paquetes de recursos y datapacks del registro
oficial de Horizon ([horizon-rust/horizon-mods](https://github.com/horizon-rust/horizon-mods)),
sin el launcher de Horizon. Lee su `index.json`
(`https://horizon-rust.github.io/horizon-mods/index.json`, schema 1; el ajuste
`horizon_mods_index_url` de `settings.json` lo cambia) y lo guarda unos minutos
en memoria, no en disco. Un schema mayor que 1 es un error: Shard no lo lee a
medias. Código en `core/src/content/horizon.rs`.

| `kind` del registro | Se instala en `instances/<id>/game/` |
| --- | --- |
| `mod` (`.hmod` de contenido o wasm) | `horizon-mods/<id>.hmod`, activo con `mod.<id>:true` en `horizon-mods.txt` |
| `shader` (`.hshader`) y `shaderpack` (zip con `shaders/`) | `shaderpacks/` (se activa eligiéndolo, como los locales) |
| `resourcepack` | `resourcepacks/` |
| `datapack` | `saves/<mundo>/datapacks/` (con `--world`) |

No se ofrecen: `native-mod` (se compila contra la build y corre con los permisos
del jugador, sin sandbox), `modpack` (`.hpack`), los tipos que Shard no conoce, lo
que el índice marca en `revoked` (el proyecto entero o un archivo) ni las
versiones con `capabilities` distintas de `registries`, como el launcher oficial.

**Compatibilidad.** La versión tiene que ser del Minecraft de la instancia
(`game`, hoy `26.3`) y, en mods y `.hshader`, de una línea de la API de contenido
que la build cargue: Shard guarda `content` de `horizon-client --launch-api` en
`horizon/builds/<tag>.json`. Una build instalada antes de guardarlo, o que no lo
declara, se toma como que carga solo la `0.2`: es la única que publica el
registro hoy y lo prudente es no ofrecer otra a ciegas. Sin instancia
(`content search --source horizon`) se usa esa misma línea.

**Al instalar**, cada archivo:

1. Solo se baja por https de un asset de una release de GitHub
   (`https://github.com/<dueño>/<repo>/releases/download/<tag>/<archivo>`, lo
   único que publica el registro; las redirecciones a `*.githubusercontent.com`
   ya las permite la red del núcleo). Con un índice propio, también de su
   mismo servidor. Un índice propio y sus archivos van por https; por http
   solo en loopback (`localhost`, `127.0.0.1`, `::1`): sin TLS, el SHA-256 del
   índice no protege nada.
2. Se baja a un temporal oculto junto al destino, con el tamaño y el SHA-256 del
   índice (el registro no pasa de 64 MiB por archivo).
3. Si el proyecto tiene `key`, la firma minisign (`signature`) tiene que valer con
   esa clave y ser con prehash (la de `minisign` desde la 0.8; la antigua se
   rechaza, como en el launcher oficial). Si no tiene `key`, una versión firmada
   no se ofrece (no hay con qué comprobarla) y una sin firmar se instala avisando
   de que solo se comprobó el hash.
4. Un `.hmod` tiene que traer un `horizon-mod.toml` con el mismo `id`, `version`
   y `api` que el índice.
5. Solo entonces se mueve a su sitio y se registra en `content.json` con
   `"source": "horizon"`. Si algo falla no queda nada: ni el archivo, ni la
   línea, ni la entrada.

**Activar y desactivar.** Un `.hmod` no se renombra: activarlo escribe
`mod.<id>:true` en `horizon-mods.txt` y desactivarlo quita esa línea (Horizon
deja apagado todo mod sin ella). El `<id>` es, como en Horizon, el de su
`horizon-mod.toml` (si no se puede leer, el nombre sin `.hmod`, si es un id
válido). Las demás líneas (otros mods, teclas, límites) quedan tal cual.
Quitarlo borra el archivo y su línea. `content list` muestra los `.hmod` de
`horizon-mods/` como mods, también los que no instaló Shard (con
`source: "unknown"`); la extensión distingue mayúsculas, como en Horizon.

**Actualizar.** `content updates` ofrece, de lo instalado del registro, la
versión más nueva que la instancia puede cargar (nunca una anterior a la
instalada) y `--apply` la instala con las mismas comprobaciones, tras el backup
de siempre. El nombre de un shader del registro lleva la versión: si el que se
actualiza era el elegido, la elección pasa al archivo nuevo.

**Pendiente.** No se aplican revocaciones a lo ya instalado (el launcher
oficial apaga el mod y explica el motivo), no se rechaza una versión firmada con
otra clave que la anterior, y no se verifica el sobre firmado `dist/registry.json`
del launcher oficial: la confianza es https desde GitHub más el SHA-256 y la
firma del autor.

```
shard content search <texto> --source horizon [--type mod|shader|resourcepack|datapack]
shard content search <texto> --instance <inst Horizon>     # el registro por defecto
shard content versions <proyecto> --source horizon [--instance <inst>]
shard content install <inst Horizon> <proyecto>... [--version V] [--world W] [--dry-run]
shard content list|enable|disable|remove|updates <inst Horizon> ...
```

En el MCP, `search_content` acepta `source: "modrinth" | "horizon"` y con una
instancia Horizon busca en el registro por defecto; `install_content` con una
instancia Horizon instala del registro. Formato JSON en
[cli-json.md](cli-json.md#registro-de-mods-de-horizon).

## UI (Slint)

- **Nueva instancia**: «Horizon» es la sexta opción de loader. En lugar de la
  lista de versiones de Minecraft explica qué es Horizon, y el campo «Build»
  ofrece «La más reciente» (la descarga) o las builds instaladas. Las escenas
  de paridad con Flutter no la muestran (`CreateActions::horizon`), porque la
  app de Flutter no tiene Horizon.
- **Contenido** de una instancia Horizon: los `.hshader` cuentan como shaders;
  el interruptor de un shader elige el shader activo (`pickedShaderPack` de
  `horizon-graphics.txt`; Horizon carga uno solo) y una nota lo explica en el
  filtro «Shaders». «Añadir archivo» copia `.zip` y `.hshader` locales (los
  shaders de Horizon no están en Modrinth). El tipo sale del filtro o, en
  «Todo», de la extensión.
- En Explorar, una instancia Horizon de destino (o el chip «Horizon») busca en el
  registro de Horizon: mods, shaders, paquetes de recursos y datapacks, sin filtro de
  versión ni de loader. «Añadir» en Contenido abre Explorar así. Los `.hmod` no cuentan
  como «origen desconocido» (no están en Modrinth ni en CurseForge). En Ajustes no salen
  la memoria ni los argumentos de la JVM.
- En el núcleo: `content().add_file`, `horizon_shader` / `set_horizon_shader`.
  `shard content enable <inst> shader/<archivo>` hace lo mismo en la CLI.
- Capturas: `cargo test -p shard-ui --test horizon` las deja en
  `target/horizon-capturas/`.
