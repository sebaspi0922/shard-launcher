# Shard

Launcher de Minecraft de escritorio (Linux, Windows y macOS) con núcleo en Rust y UI en Slint: [shardlauncher.com](https://shardlauncher.com).

Shard Launcher by sebaspi is an open-source (GPL-3.0) Minecraft launcher written in Rust, with a native Slint UI, for Linux, Windows and macOS.
Its Doctor diagnoses mod crashes: it tells you which mod is broken, shows the log line that proves it and offers the fix, with a backup and undo.
It also ships a CLI with JSON output and an MCP server, so AI agents such as Claude Code or Codex can manage instances, mods and modpacks.
Fabric, Quilt, Forge and NeoForge; mods and modpacks from Modrinth.

- Cuentas de Microsoft (código de dispositivo) y offline; servidor de autenticación propio compatible con Yggdrasil (Drasl, ver `deploy/drasl/`).
- Instancias con Fabric, Quilt, Forge y NeoForge, Java gestionado, mods de Modrinth y CurseForge.
- Doctor: diagnostica los crasheos con mods, señala el mod que falla con la línea del log y propone el arreglo (con backup y deshacer). La bisección va en el CLI: `shard doctor <instancia> --bisect`.
- CLI con `--json` y servidor MCP para agentes de IA (Claude Code, Codex): ver [Con agentes de IA](#con-agentes-de-ia).
- Importa instancias de Prism Launcher y MultiMC, del `.minecraft` del launcher oficial y de Roxy Launcher.

[Guía de usuario](docs/guia.md) para instalar Shard, crear una instancia y usar el Doctor.
Documentación en `docs/` (arquitectura, plan, guía de Azure, hosting).

## Con agentes de IA

Shard maneja las tres ediciones (Java, Bedrock y Horizon) con las mismas órdenes. Resumen para agentes, en inglés: [llms.txt](llms.txt).

El CLI `shard` está pensado para que un agente lo use con `--json` (contrato en
`docs/cli-json.md`). Viene en todos los paquetes junto a la app, pero ninguno lo
pone en el PATH: en el AppImage es `Shard-<v>-linux-x86_64.AppImage --cli` (o un
enlace al AppImage llamado `shard`), en Windows
`%LOCALAPPDATA%\Programs\Shard\shard.exe` y en macOS
`/Applications/Shard.app/Contents/MacOS/shard`. Detalles en `docs/releases.md`.

La skill `skills/shard/SKILL.md` (en inglés, como todo lo que lee el agente) le
enseña los flujos habituales (por qué crashea, actualizar sin romper, montar un
modpack), por la CLI y por el MCP:

```sh
shard skill install          # en ~/.claude/skills
shard skill install codex    # en ~/.codex/skills
shard skill install <ruta>   # en cualquier carpeta de skills
```

Para clientes MCP, `shard mcp` es un servidor por stdio con herramientas sobre
el núcleo (diagnóstico, contenido, actualizaciones, backups) y la skill como
recurso:

```json
{"mcpServers": {"shard": {"command": "shard", "args": ["mcp"]}}}
```

Sin `shard` en el PATH, pon la ruta completa en `command` (con el AppImage:
`"command": "/ruta/a/Shard.AppImage", "args": ["--cli", "mcp"]`).
El `Dockerfile` de la raíz empaqueta el mismo servidor con el binario de la
release (`docker build -t shard-mcp .` y `docker run -i --rm -v shard-data:/data shard-mcp`).

### Ficha en Glama

[![Shard MCP server](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher/badges/card.svg)](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher)

En [Glama](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher) se ven las herramientas del servidor y su puntaje, y se puede probar en línea con el [MCP Inspector](https://glama.ai/mcp/inspector) antes de instalar Shard.

## Compilar

```sh
cargo build --release   # la app (shard-ui) y el CLI (shard)
cargo test
```

## Licencia

GNU General Public License v3.0 (GPL-3.0). Ver `LICENSE`.
