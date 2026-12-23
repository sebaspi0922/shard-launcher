<div align="center">

<img src="ui/img/shard-512.png" alt="Shard" width="96">

# Shard

**Todo tu Minecraft, en un solo launcher.**

</div>

Abre Java o Bedrock desde la misma lista, en Windows, Linux y macOS. Para Java también instala mods, modpacks y shaders, y si el juego se cierra solo, su **Doctor** busca qué pasó, qué mod fue y cómo arreglarlo. Shard es gratis y de código abierto. Minecraft no viene incluido: necesitas tener el tuyo.

<div align="center">

**[Descargar](#descargar)** · [Guía (en inglés)](docs/guide.md) · [Web](https://shardlauncher.com) · [Reportar un problema](https://github.com/sebaspi0922/shard-launcher/issues)

[English](README.md) · **Español**

<img src="docs/screenshots/es/instances.webp" alt="La biblioteca de Shard: ocho juegos en una sola lista, seis de Java y dos de Bedrock" width="860">

</div>

## Descargar

| Tu sistema | Baja este archivo de la [última versión](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| --- | --- |
| **Windows** | El instalador, `…-windows-x86_64-setup.exe` |
| **Linux** (x86_64) | El AppImage, `…-linux-x86_64.AppImage` |
| **macOS** (Intel y Apple Silicon) | La imagen de disco, `…-macos-universal.dmg` |

También hay un ZIP portable para Windows y un `.tar.gz` para Linux.

Windows puede decir que «protegió tu PC» la primera vez. Es porque no pagamos el certificado con el que se firman los programas. Si bajaste Shard desde esta página, pulsa **Más información → Ejecutar de todas formas**. macOS muestra un aviso parecido: [qué hacer ahí](docs/releases.md#macos-gatekeeper) (en inglés).

Shard está en beta. Si algo no funciona, [cuéntanoslo](https://github.com/sebaspi0922/shard-launcher/issues) y lo revisamos.

## Java y Bedrock juntos

Cada Minecraft que agregas a la lista es una **instancia**, con su nombre y su botón de **Jugar**.

**Java.** Eliges la versión de Minecraft y juegas sin mods o con Fabric, Quilt, Forge o NeoForge, los programas que cargan los mods (cada mod dice cuál necesita). Shard descarga también el programa Java que el juego necesita para funcionar. En los Mac con Apple Silicon, las versiones antiguas (1.18.2 y anteriores) pueden no abrir. Puedes usar una cuenta de Microsoft, o una offline para jugar solo.

**Bedrock.** Lo que Shard usa para abrir el juego depende de tu sistema:

| Tu sistema | Bedrock se abre con |
| --- | --- |
| Windows | Minecraft de la Microsoft Store |
| Linux | [BedrockOnLinux](https://github.com/Wyze3306/BedrockOnLinux), que Shard puede instalar |
| macOS | [Blockintosh](https://blockintosh.multision.dev), que Shard puede instalar |

Shard nunca ve tu cuenta de Bedrock: inicias sesión en el juego o en la ventana de ese programa. En Linux, si el juego se abrió sin sesión, la instancia muestra el botón **Iniciar sesión en Xbox**, que abre esa ventana. El Doctor y las copias de seguridad no cubren Bedrock.

## El Doctor

Pones un mod a mano, le das a Jugar y el juego se cierra. Esto es lo que hace Shard, con un [caso real](https://github.com/barribob/bosses-of-mass-destruction/issues/46) que alguien reportó con el mod Bosses of Mass Destruction en Minecraft 1.16.5.

**1. Shard te avisa de que el juego se cerró.** Pulsa **Diagnosticar**.

<p align="center"><img src="docs/screenshots/es/crash.webp" alt="Inicio después del cierre: «El juego se cerró con un error», con los botones Diagnosticar y Ver registros" width="640"></p>

**2. El Doctor te dice por qué.** Lee el registro del juego (el log) y tus mods, y te muestra la línea en la que se basa. Aquí el mod necesita otro, Fabric Language Kotlin, y no está instalado.

<p align="center"><img src="docs/screenshots/es/doctor.webp" alt="El Doctor: «Falta una dependencia de un mod», la línea del registro y el arreglo, «Instalar fabric-language-kotlin desde Modrinth», con el botón Aplicar" width="640"></p>

**3. Pulsa Aplicar**, al lado del arreglo. Shard hace una copia de seguridad e instala desde Modrinth el mod que falta. Luego vuelves a jugar. En el reporte original, instalar ese mod fue lo que lo arregló.

**Revisar arreglos** es para cuando hay varios problemas: te muestra la lista completa antes de cambiar nada. Después puedes pulsar **Deshacer**, y tus mods y tus ajustes vuelven a como estaban sin tocar los mundos. Tras un solo **Aplicar** no hay botón de Deshacer, pero la copia está en la pestaña **Copias** de la instancia.

El diagnóstico se hace en tu computadora, con reglas fijas y sin IA. No siempre acierta: de 62 cierres reales sacados de GitHub, encontró la causa de 51, y en 34 de esos 51 también propuso el tipo de arreglo correcto. La mitad de esos cierres no los miramos al escribir las reglas, y en esa mitad encontró la causa de 25 de 31 ([cómo lo medimos](docs/doctor-bench.md#real-crashes-corpus), en inglés). Si no sabe explicar el tuyo, [mándanoslo](https://github.com/sebaspi0922/shard-launcher/issues) para que podamos añadir una regla.

## Mods, modpacks y shaders

En **Explorar** buscas en Modrinth e instalas mods, modpacks, paquetes de recursos, shaders y datapacks. Shard elige la versión que va con tu instancia y añade los otros mods que hagan falta. Para los modpacks, entra en Explorar sin elegir una instancia: cada uno crea la suya.

Cuando tus mods de Modrinth tienen actualizaciones, las ves en la instancia. Las instalas una por una o todas juntas, y Shard hace antes una copia de seguridad.

<p align="center"><img src="docs/screenshots/es/explore.webp" alt="Explorar: mods de Modrinth, listos para instalar en la instancia elegida" width="860"></p>

- **CurseForge** también funciona, para Java y para los add-ons de Bedrock, pero necesitas una clave personal (clave de API), que se pide gratis en [console.curseforge.com](https://console.curseforge.com). La pones una sola vez en **Ajustes › Integraciones**. Shard no busca actualizaciones de los archivos de CurseForge.
- **Los shaders de Java** necesitan un mod que los cargue, como Iris. También está en Explorar.

## Si vienes de otro launcher

La primera vez que lo abres, Shard busca el launcher oficial, TLauncher, SKlauncher y Roxy Launcher, y te ofrece traer tus mundos, mods y ajustes. Los copia: tu launcher de antes se queda como estaba.

Las instancias de **Prism Launcher, PolyMC, MultiMC y ATLauncher** todavía no se importan desde la ventana, solo desde la terminal:

```sh
shard import prism                          # Prism, PolyMC o MultiMC
shard import atlauncher /ruta/a/ATLauncher
```

También son copias. Conservan la memoria y los argumentos de Java que le pusiste a cada instancia, y las de Prism también el tiempo jugado.

El comando `shard` viene en todas las descargas, pero tienes que [añadirlo al PATH o usar su ruta completa](docs/releases.md#the-cli) (en inglés). Con el AppImage es `./Shard-….AppImage --cli import prism`. Si no encuentra tu launcher, escribe su carpeta al final. Con `--dry-run` solo muestra lo que copiaría.

## Rápido y ligero

Shard está hecho en Rust y no lleva un navegador web dentro. Lo medimos en una máquina Linux de 4 núcleos y sin tarjeta gráfica: la ventana apareció en menos de una décima de segundo y Shard usó unos 55 MB de memoria en reposo ([cómo lo medimos](docs/performance.md), en inglés). Eso es solo el launcher; Minecraft usa su memoria de siempre.

Las descargas de Windows y Linux pesan menos de 50 MB cada una. La de macOS pesa menos de 100, porque incluye la versión de Intel y la de Apple Silicon.

## Hazlo tuyo

Shard trae cinco estilos. También puedes poner tu propia imagen de fondo y elegir cuánto desenfocarla u oscurecerla.

<p align="center"><img src="docs/screenshots/es/styles.webp" alt="Ajustes: los cinco estilos (Shard, Grafito, Sebaspi, Paisaje y Aurora) y la opción de poner una imagen de fondo" width="640"></p>

## Copias de seguridad y amigos

- **Copias de seguridad.** Guarda una instancia de Java completa y luego recupera todo o solo sus mundos. También puedes activar copias automáticas, que se hacen mientras Shard está abierto.
- **Jugar con amigos.** La pestaña **Amigos** de una instancia de Java prepara [e4mc](https://modrinth.com/mod/e4mc), un mod gratuito. Abres tu mundo en LAN, les mandas a tus amigos el link que te da e4mc y entran, sin abrir puertos. Ellos no necesitan e4mc: solo la misma versión de Minecraft y, si tu instancia tiene otros mods que añaden cosas al juego, también esos mods. La conexión pasa por los servidores de e4mc, y quien tenga el link puede entrar mientras el mundo esté abierto.

## Horizon

[Horizon](https://github.com/horizon-rust/horizon) es un cliente de Minecraft: Java Edition escrito en Rust por otro proyecto. Shard lo instala y lo abre como una instancia más, y Explorar tiene una sección con los mods, shaders y paquetes hechos para él. Necesitas una cuenta de Microsoft con Minecraft: Java Edition comprado, y los mods normales de Java no funcionan ahí.

## Para quien programa

Todas las descargas traen `shard`, una línea de comandos con salida JSON, y un servidor MCP, para que un script o un agente de IA pueda crear instancias, instalar mods o usar el Doctor: [línea de comandos y agentes de IA](docs/ai-agents.md) (en inglés).

Para compilar la app necesitas un Rust estable reciente. En Debian o Ubuntu:

```sh
sudo apt install build-essential pkg-config libfontconfig1-dev \
  libxkbcommon-dev libwayland-dev libdbus-1-dev
cargo run --release -p shard-ui
```

Lee [CONTRIBUTING.md](CONTRIBUTING.md) (en inglés) antes de abrir un pull request.

## Licencia

[GPL-3.0](LICENSE). Shard no es un producto oficial de Minecraft. No está aprobado por Mojang ni por Microsoft, ni asociado con ellos.

<sub>Las capturas son de la versión 0.2, con datos de ejemplo.</sub>
