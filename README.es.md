<div align="center">

<img src="ui/img/shard-512.png" alt="Shard" width="112">

# Shard

**Un launcher de Minecraft nativo que te dice qué mod rompió tu juego.**

[Web](https://shardlauncher.com) · [Descargar](#descargar) · [Guía de usuario](docs/guide.md) · [Reportar un error](https://github.com/sebaspi0922/shard-launcher/issues)

[![Última versión](https://img.shields.io/github/v/release/sebaspi0922/shard-launcher?style=flat-square&label=versi%C3%B3n&color=F9AE24)](https://github.com/sebaspi0922/shard-launcher/releases/latest)
[![Licencia: GPL-3.0](https://img.shields.io/github/license/sebaspi0922/shard-launcher?style=flat-square&label=licencia&color=555)](LICENSE)

[English](README.md) · **Español**

<img src="docs/screenshots/es/home.webp" alt="Inicio de Shard: la última instancia jugada, instancias recientes y servidores" width="860">

</div>

## Descargar

| Sistema | Paquete |
| --- | --- |
| **Windows** (x86_64) | [Instalador o ZIP portable](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| **Linux** (x86_64) | [AppImage o `.tar.gz`](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| **macOS** (Intel, Apple Silicon) | [DMG universal](https://github.com/sebaspi0922/shard-launcher/releases/latest) |

Windows y macOS avisan la primera vez que abres Shard, porque no tiene un certificado de firma pagado. La [guía](docs/guide.md#install) (en inglés) explica qué hacer, y cada archivo trae una [suma y una firma](docs/releases.md) que puedes comprobar.

¿Quieres probar lo que viene? Las betas están en [Releases](https://github.com/sebaspi0922/shard-launcher/releases).

## Qué hace

- **Instancias** con Fabric, Quilt, Forge o NeoForge. Shard descarga el Java que necesita cada una.
- **Mods, modpacks, resource packs y shaders** de Modrinth y CurseForge, sin salir de la app.
- **El Doctor** encuentra la causa de un crasheo y propone un arreglo que se puede deshacer.
- **Copias de seguridad** de tus mundos o de la instancia completa.
- **Importar** desde Prism Launcher, MultiMC, el launcher oficial y otros.
- **Cuentas** de Microsoft y sin conexión.
- **Bedrock y Horizon** junto a tus instancias de Java (beta 0.2).
- **Nativo**: Rust y Slint, sin un navegador por dentro.

### Cuando el juego se cierra

El Doctor lee los registros, señala el mod que causó el crasheo y muestra la línea que lo prueba. Si aceptas el arreglo, Shard guarda antes una copia.

<p align="center"><img src="docs/screenshots/es/doctor.webp" alt="El Doctor explica un crasheo y propone un arreglo" width="760"></p>

### Todo en un solo lugar

<p align="center">
<img src="docs/screenshots/es/instances.webp" alt="Instancias" width="49%">
<img src="docs/screenshots/es/content.webp" alt="Mods de una instancia" width="49%">
</p>

<p align="center"><sub>Capturas de la próxima 0.2, con datos de ejemplo.</sub></p>

## Línea de comandos

Todos los paquetes traen `shard`, una línea de comandos con salida JSON, y un servidor MCP. Ver [Línea de comandos y agentes de IA](docs/ai-agents.md) (en inglés).

## Compilar

Necesitas un Rust estable reciente. En Debian o Ubuntu, instala antes estos paquetes:

```sh
sudo apt install pkg-config libfontconfig1-dev libxkbcommon-dev libwayland-dev libdbus-1-dev
cargo run --release -p shard-ui
```

## Contribuir

Los errores y las ideas van en [Issues](https://github.com/sebaspi0922/shard-launcher/issues). Lee [CONTRIBUTING.md](CONTRIBUTING.md) antes de abrir un pull request.

## Licencia

[GPL-3.0](LICENSE).

Shard no es un producto oficial de Minecraft. No está aprobado por Mojang ni por Microsoft, ni asociado con ellos.
