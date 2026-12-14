# Shard Launcher by sebaspi

**Shard Launcher by sebaspi**: an open-source Minecraft launcher for Linux, Windows and macOS. / Launcher de Minecraft de código abierto para Linux, Windows y macOS. Web: [shardlauncher.com](https://shardlauncher.com)

> Not affiliated with other projects named Shard. / Sin relación con otros proyectos llamados Shard.

Launcher de Minecraft de escritorio (Linux, Windows y macOS) con núcleo en Rust y UI en Slint.

- Cuentas de Microsoft (código de dispositivo) y offline; servidor de autenticación propio compatible con Yggdrasil (Drasl, ver `deploy/drasl/`).
- Instancias con Fabric, Quilt, Forge y NeoForge, Java gestionado, mods de Modrinth y CurseForge.
- Importa instancias de Prism y de Roxy Launcher.

[Guía de usuario](docs/guia.md) para instalar Shard, crear una instancia y usar el Doctor.
Documentación en `docs/` (arquitectura, plan, guía de Azure, hosting).

## Con agentes de IA

El CLI `shard` está pensado para que un agente lo use con `--json` (contrato en
`docs/cli-json.md`). Viene en todos los paquetes junto a la app, pero ninguno lo
pone en el PATH: en el AppImage es `Shard-<v>-linux-x86_64.AppImage --cli` (o un
enlace al AppImage llamado `shard`), en Windows
`%LOCALAPPDATA%\Programs\Shard\shard.exe` y en macOS
`/Applications/Shard.app/Contents/MacOS/shard`. Detalles en `docs/releases.md`.

La skill `skills/shard/SKILL.md` le enseña los flujos habituales (por qué
crashea, actualizar sin romper, montar un modpack):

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

## Compilar

```sh
cargo build --release -p shard-ui -p lcore   # la app (shard-ui) y el CLI (shard)
cargo test -p shard-ui -p lcore
```

Sin `-p` también se compila `app/rust`, el puente de la UI Flutter antigua (ver
`docs/slint/F7-corte.md`).

## Licencia

GNU General Public License v3.0 (GPL-3.0). Ver `LICENSE`.
