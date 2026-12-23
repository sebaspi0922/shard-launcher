<div align="center">

<img src="ui/img/shard-512.png" alt="Shard" width="96">

# Shard

**Todo tu Minecraft, en un solo launcher.**

</div>

Abre Java o Bedrock desde la misma lista, en Windows, Linux y macOS. Para Java también instala mods, modpacks y shaders, y si el juego se cierra solo, su **Doctor** busca qué pasó, qué mod fue y cómo arreglarlo. Shard es gratis y de código abierto; Minecraft lo pones tú.

<div align="center">

**[Descargar](#descargar)** · [Guía](docs/guide.md) · [Web](https://shardlauncher.com) · [Reportar un problema](https://github.com/sebaspi0922/shard-launcher/issues)

[English](README.md) · **Español**

<img src="docs/screenshots/es/instances.webp" alt="La biblioteca de Shard: ocho juegos en una sola lista, seis de Java y dos de Bedrock, cada uno con su versión" width="860">

</div>

## Descargar

| Tu sistema | Baja este archivo de la [última versión](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| --- | --- |
| **Windows** | El instalador, `…-windows-x86_64-setup.exe` |
| **Linux** (x86_64) | El AppImage, `…-linux-x86_64.AppImage` |
| **macOS** (Intel y Apple Silicon) | La imagen de disco, `…-macos-universal.dmg` |

También hay un ZIP portable para Windows y un `.tar.gz` para Linux. Windows y macOS pueden avisarte la primera vez que abras Shard, porque no tiene un certificado de firma de pago: [qué hacer](docs/guide.md#install) (en inglés).

Shard está en beta. Si algo no funciona, [cuéntanoslo](https://github.com/sebaspi0922/shard-launcher/issues) y lo miramos.

## Java y Bedrock juntos

Cada juego que preparas es una **instancia**, con su nombre y su botón de **Jugar**.

**Java.** Eliges la versión de Minecraft y juegas sin mods o con Fabric, Quilt, Forge o NeoForge. Shard descarga el Java que necesita esa versión. Puedes usar una cuenta de Microsoft, o una sin conexión para jugar solo.

**Bedrock.** Shard abre el juego con otro programa, que depende de tu sistema:

| Tu sistema | Bedrock se abre con |
| --- | --- |
| Windows | Minecraft de la Microsoft Store |
| Linux | [BedrockOnLinux](https://github.com/Wyze3306/BedrockOnLinux), que Shard puede instalar |
| macOS | [Blockintosh](https://blockintosh.multision.dev), que Shard puede instalar |

En Bedrock inicias sesión dentro del juego o de ese programa, no en Shard. El Doctor y las copias de seguridad no cubren Bedrock.

## El Doctor

Pones un mod, le das a Jugar y el juego se cierra. Esto es lo que pasa en Shard, con un [cierre real](https://github.com/barribob/bosses-of-mass-destruction/issues/46) que reportó un jugador: Bosses of Mass Destruction en Minecraft 1.16.5.

**1. Shard te avisa de que el juego se cerró.** Pulsa **Diagnosticar**.

<p align="center"><img src="docs/screenshots/es/crash.webp" alt="Inicio después del cierre: «El juego se cerró con un error», con los botones Diagnosticar y Ver registros" width="640"></p>

**2. El Doctor te dice por qué.** Lee el registro del juego y tus mods, y te enseña la línea en la que se basa. Aquí el mod necesita otro, Fabric Language Kotlin, y no está instalado.

<p align="center"><img src="docs/screenshots/es/doctor.webp" alt="El Doctor: «Falta una dependencia de un mod», la línea del registro y el arreglo, «Instalar fabric-language-kotlin desde Modrinth», con el botón Aplicar" width="640"></p>

**3. Pulsa Aplicar.** Shard hace una copia de seguridad e instala desde Modrinth el mod que falta. Luego vuelves a jugar. En el reporte original, instalar ese mod fue lo que lo arregló.

Si hay varios problemas a la vez, **Revisar arreglos** te enseña la lista completa antes de tocar nada, y después puedes **Deshacer**: vuelven tus mods y tus ajustes, y los mundos se quedan como están.

El diagnóstico se hace en tu computadora, con reglas escritas y sin IA. No siempre acierta: de 62 cierres reales sacados de GitHub, encontró la causa de 51, y en 34 propuso además el tipo de arreglo correcto ([cómo lo medimos](docs/doctor-bench.md#real-crashes-corpus), en inglés). Si no sabe explicar el tuyo, [mándanoslo](https://github.com/sebaspi0922/shard-launcher/issues): así aprende casos nuevos.

## Mods, modpacks y shaders

En **Explorar** buscas en Modrinth e instalas mods, modpacks, paquetes de recursos, shaders y datapacks. Shard elige la versión que va con tu instancia y añade los otros mods que hagan falta. Cuando hay actualizaciones, las instalas una por una o todas juntas, y Shard hace antes una copia de seguridad.

<p align="center"><img src="docs/screenshots/es/explore.webp" alt="Explorar: mods de Modrinth, listos para instalar en la instancia elegida" width="860"></p>

- **CurseForge** también funciona, para Java y para los add-ons de Bedrock, pero te pide una clave de API tuya. Se pone una sola vez en **Ajustes › Integraciones**.
- **Los shaders de Java** necesitan un mod que los cargue, como Iris. También está en Explorar.

## Si vienes de otro launcher

La primera vez que lo abres, Shard busca el launcher oficial, TLauncher, SKlauncher y Roxy Launcher, y te ofrece traer tus mundos, mods y ajustes. Los copia: tu launcher de antes se queda como estaba.

Las instancias de **Prism Launcher, PolyMC, MultiMC y ATLauncher** se importan desde la terminal, con el [comando `shard`](docs/releases.md#the-cli) que viene en todas las descargas:

```sh
shard import prism        # Prism, PolyMC o MultiMC
shard import atlauncher
```

Añade `--dry-run` para ver antes qué copiaría.

## Rápido y ligero

Shard está escrito en Rust y dibuja su propia ventana, sin un navegador web dentro. Las descargas de Windows y Linux ocupan menos de 50 MB cada una. La de macOS ocupa menos de 100, porque incluye la versión de Intel y la de Apple Silicon.

## Hazlo tuyo

Cinco estilos, o tu propia imagen de fondo, con el desenfoque y el oscurecido que quieras.

<p align="center">
<img src="docs/screenshots/es/style-landscape.webp" alt="Inicio con el estilo Paisaje" width="49%">
<img src="docs/screenshots/es/style-aurora.webp" alt="Inicio con el estilo Aurora" width="49%">
</p>

## Copias de seguridad y amigos

- **Copias de seguridad.** Guarda una instancia de Java completa y luego recupera todo o solo sus mundos. También puedes activar copias automáticas, que se hacen mientras Shard está abierto.
- **Jugar con amigos.** La pestaña **Amigos** de una instancia de Java prepara [e4mc](https://modrinth.com/mod/e4mc), un mod gratuito. Abres tu mundo en LAN, mandas el link y tus amigos entran, sin abrir puertos. Necesitan la misma versión de Minecraft y los mismos mods.

## Horizon

[Horizon](https://github.com/horizon-rust/horizon) es un cliente de Minecraft: Java Edition escrito en Rust por otro proyecto. Shard lo instala y lo abre como una instancia más, y Explorar tiene un apartado con los mods, shaders y paquetes hechos para él. Necesitas una cuenta de Microsoft que tenga Java Edition, y los mods normales de Java no funcionan ahí.

## Para quien programa

Todas las descargas traen `shard`, una línea de comandos con salida JSON, y un servidor MCP, para que un script o un agente de IA pueda crear instancias, instalar mods o usar el Doctor: [línea de comandos y agentes de IA](docs/ai-agents.md) (en inglés).

Para compilar la app necesitas un Rust estable reciente. En Debian o Ubuntu:

```sh
sudo apt install build-essential pkg-config libfontconfig1-dev libxkbcommon-dev libwayland-dev libdbus-1-dev
cargo run --release -p shard-ui
```

Lee [CONTRIBUTING.md](CONTRIBUTING.md) (en inglés) antes de abrir un pull request.

## Licencia

[GPL-3.0](LICENSE). Shard no es un producto oficial de Minecraft. No está aprobado por Mojang ni por Microsoft, ni asociado con ellos.

<sub>Las capturas son de la versión 0.2, con datos de ejemplo.</sub>
