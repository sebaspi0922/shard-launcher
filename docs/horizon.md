# Instancias Horizon

[Horizon](https://github.com/rdbtCVS/horizon) es un cliente de Minecraft Java
26.3 escrito en Rust (LGPL-3.0-or-later). Shard lo lanza como un programa
aparte con su *Launch API* (experimental, línea 0.1): no lo incluye ni lo
redistribuye, y no usa `horizon-launcher`.

## Qué hace Shard

| Paso | Cómo |
| --- | --- |
| Build | `horizon install` baja `horizon-<plataforma>` de las releases de GitHub, comprueba `SHA256SUMS.sig` (Ed25519 sobre `horizon release <tag>\n` + `SHA256SUMS`; las nightlies con fecha se firman como `nightly`) con la clave de `crates/horizon-release-sign/release-keys.txt` y el SHA-256 del archivo. `horizon import` acepta una carpeta o archivo local, sin firma. |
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

`horizon update` no borra la build anterior: las `nightly-<fecha>` desaparecen
de GitHub a los 7 días y conviene poder volver.

## Origen de las builds

Por defecto `https://api.github.com/repos/horizon-rust/horizon/releases`. El
ajuste `horizon_releases_url` de `settings.json` lo cambia si el origen se
muda; la firma se sigue comprobando con la clave de Horizon. El 4-dic-2026 ese
repositorio seguía dando 404 y el fork `rdbtCVS/horizon` no publicaba builds,
así que solo funcionaba `horizon import`.
