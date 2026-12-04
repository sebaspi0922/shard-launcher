# Shard

Launcher de Minecraft de escritorio (Linux, Windows y macOS) con núcleo en Rust y UI en Slint.

- Cuentas de Microsoft (código de dispositivo) y offline; servidor de autenticación propio compatible con Yggdrasil (Drasl, ver `deploy/drasl/`).
- Instancias con Fabric, Quilt, Forge y NeoForge, Java gestionado, mods de Modrinth y CurseForge.
- Importa instancias de Prism y de Roxy Launcher.

Documentación en `docs/` (arquitectura, plan, guía de Azure, hosting).

## Con agentes de IA

El CLI `shard` está pensado para que un agente lo use con `--json` (contrato en
`docs/cli-json.md`). La skill `skills/shard/SKILL.md` le enseña los flujos
habituales (por qué crashea, actualizar sin romper, montar un modpack):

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

## Compilar

```sh
cargo build --release
cargo test
```

## Licencia

GNU General Public License v3.0 (GPL-3.0). Ver `LICENSE`.
