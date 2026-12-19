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
| Preparar | `horizon-prepare --prepare --minecraft-dir <datos de Shard> --server-jar … --java-home … --output horizon/prepared/<tag> --complete --progress json`, con los archivos de 26.3 y la Java 25 de Shard. Antes de cada inicio, `--check`. |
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
instances/<id>/game/         saves, options.txt, resourcepacks/, shaderpacks/, horizon-mods/, logs/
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
- En el núcleo: `content().add_file`, `horizon_shader` / `set_horizon_shader`.
  `shard content enable <inst> shader/<archivo>` hace lo mismo en la CLI.
- Capturas: `cargo test -p shard-ui --test horizon` las deja en
  `target/horizon-capturas/`.
