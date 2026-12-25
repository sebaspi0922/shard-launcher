[English](README.md) | Español

# Shard

Shard es un launcher de Minecraft de código abierto (GPL-3.0) para Linux, Windows y macOS, con núcleo en Rust y UI nativa en Slint. Web: [shardlauncher.com](https://shardlauncher.com).

- Cuentas de Microsoft (código de dispositivo) y offline, y un servidor de autenticación propio compatible con Yggdrasil (Drasl, ver `deploy/drasl/`).
- Instancias con Fabric, Quilt, Forge y NeoForge, Java gestionado, y mods y modpacks de Modrinth y CurseForge.
- El Doctor diagnostica los crasheos con mods: señala el mod que falla, muestra la línea del log que lo prueba y propone el arreglo, con backup y deshacer. La bisección va en el CLI: `shard doctor <instancia> --bisect`.
- CLI con salida `--json` y servidor MCP para agentes de IA como Claude Code o Codex: ver [Con agentes de IA](#con-agentes-de-ia).
- Importa instancias de Prism Launcher, PolyMC, MultiMC, ATLauncher, el `.minecraft` del launcher oficial (también instalados por Flatpak), de TLauncher y de SKlauncher, y Roxy Launcher.

La [guía de usuario](docs/guide.md) (en inglés) explica cómo instalar Shard, crear una instancia y usar el Doctor. Las notas de diseño están en `docs/`.

<!-- HOLD: Linux repositories. Hidden until they are on: docs/linux-repo.md#turn-them-on

## Instalar y actualizar en Debian, Ubuntu y Fedora

Con nuestro repositorio, las versiones nuevas de Shard llegan con las demás actualizaciones del sistema. Para añadirlo e instalar Shard en Debian 12, Ubuntu 22.04 o cualquier versión más nueva:

```sh
sudo wget -O /etc/apt/sources.list.d/shard-launcher.sources https://packages.shardlauncher.com/shard-launcher.sources
sudo apt update
sudo apt install shard-launcher
```

En Fedora 44 o más nueva:

```sh
sudo curl -fLo /etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher https://packages.shardlauncher.com/shard-launcher.asc
sudo curl -fLo /etc/yum.repos.d/shard-launcher.repo https://packages.shardlauncher.com/shard-launcher.repo
sudo dnf install shard-launcher
```

La primera vez, dnf pregunta si confías en la llave de Shard. Si ya tenías el `.deb` o el `.rpm`, haz lo mismo: no hace falta quitarlo. Desde ahí, `sudo apt upgrade` o `sudo dnf upgrade` traen las versiones nuevas, y también la aplicación de software del sistema. Lo que Debian y Ubuntu actualizan solos, sin ti, son nada más sus propios paquetes.

| Para… | Debian, Ubuntu | Fedora |
| --- | --- | --- |
| Ver las versiones que hay (las últimas cinco) | `apt list -a shard-launcher` | `dnf list --showduplicates shard-launcher` |
| Volver a una | `sudo apt install shard-launcher=<v>` | `sudo dnf downgrade shard-launcher-<v>` |
| Quedarte en ella | `sudo apt-mark hold shard-launcher` | `sudo dnf versionlock add shard-launcher` |
| Actualizar otra vez | `sudo apt-mark unhold shard-launcher` | `sudo dnf versionlock delete shard-launcher` |
| Quitar Shard | `sudo apt purge shard-launcher` | `sudo dnf remove shard-launcher` |
| Quitar el repositorio | `sudo rm -f /etc/apt/sources.list.d/shard-launcher.sources` | `sudo rm -f /etc/yum.repos.d/shard-launcher.repo /etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher` |

Nada de esto toca tus instancias, mundos y ajustes, que siguen en `~/.local/share/shard`.

Después de pasar a una versión nueva de Ubuntu, repite la primera orden: ese cambio apaga los repositorios que no son de Ubuntu. En Fedora, si después de volver a una versión anterior no llegan las nuevas, repite las dos órdenes de `curl`.

HOLD ends -->

## Con agentes de IA

Shard maneja las tres ediciones (Java, Bedrock y Horizon) con las mismas órdenes. Resumen para agentes, en inglés: [llms.txt](llms.txt).

El CLI `shard` está pensado para que un agente lo use con `--json` (contrato en
`docs/cli-json.md`). Viene en todos los paquetes junto a la app, pero ninguno lo
pone en el PATH: en el AppImage es `Shard-<v>-linux-x86_64.AppImage --cli` (o un
enlace al AppImage llamado `shard`), en Windows
`%LOCALAPPDATA%\Programs\Shard\shard.exe` y en macOS
`/Applications/Shard.app/Contents/MacOS/shard`. Detalles en [docs/releases.md](docs/releases.md#the-cli).

La skill `skills/shard/SKILL.md` (en inglés, como todo lo que lee el agente) le
enseña los flujos habituales (por qué crashea, actualizar sin romper, montar un
modpack), por el CLI y por el MCP:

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

## Contribuir

Lee [CONTRIBUTING.md](CONTRIBUTING.md) (en inglés) antes de abrir un pull request. Ahí también se explica qué idioma va en cada parte del repo.

## Licencia

GNU General Public License v3.0 (GPL-3.0). Ver `LICENSE`.
