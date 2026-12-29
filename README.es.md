<div align="center">

<img src="ui/img/shard-512.png" alt="Shard" width="96">

# Shard

**Todo tu Minecraft, en un solo launcher.**

</div>

Juega Java y Bedrock desde la misma lista, en Windows, Linux y macOS. Instala mods, modpacks y shaders, y si un mod te daña el juego, el **Doctor** lo encuentra y te lo arregla. Gratis y de código abierto.

<div align="center">

**[Descargar](#descargar)** · [Guía (en inglés)](docs/guide.md) · [Web](https://shardlauncher.com) · [Reportar un problema](https://github.com/sebaspi0922/shard-launcher/issues)

[English](README.md) · **Español**

<img src="docs/screenshots/es/instances.webp" alt="La biblioteca de Shard: ocho juegos en una sola lista, seis de Java y dos de Bedrock" width="860">

</div>

## Descargar

| Tu sistema | Baja este archivo de la [última versión](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| --- | --- |
| **Windows** | El instalador, `…-windows-x86_64-setup.exe` |
| **Debian 12, Ubuntu 22.04** o posteriores | El paquete, `…-linux-x86_64.deb` |
| **Otro Linux** (x86_64) | El AppImage, `…-linux-x86_64.AppImage` |
| **macOS** (Intel y Apple Silicon) | La imagen de disco, `…-macos-universal.dmg` |

También hay un ZIP portable para Windows y un `.tar.gz` para Linux.

Si algo no funciona, [cuéntanoslo](https://github.com/sebaspi0922/shard-launcher/issues) y lo revisamos.

**La primera vez**, Windows puede mostrar un aviso porque Shard aún no tiene firma oficial. Si lo bajaste de esta página, pulsa **Más información → Ejecutar de todas formas**. En macOS también hay que dar un paso: [cómo abrirlo en cada sistema](docs/releases.md#opening-shard-for-the-first-time) (en inglés).

## Java y Bedrock juntos

Cada Minecraft que agregas a la lista es una **instancia**, con su nombre y su botón de **Jugar**.

**Java.** Eliges la versión de Minecraft y juegas sin mods o con Fabric, Quilt, Forge o NeoForge, los programas que cargan los mods (cada mod dice cuál necesita). Shard descarga también el programa Java que el juego necesita para funcionar. Puedes usar una cuenta de Microsoft, o una offline para jugar solo. En los Mac con Apple Silicon, las versiones 1.18.2 y anteriores pueden no abrir.

**Bedrock.** Lo que Shard usa para abrir el juego depende de tu sistema:

| Tu sistema | Bedrock se abre con |
| --- | --- |
| Windows | Minecraft de la Microsoft Store |
| Linux | [BedrockOnLinux](https://github.com/Wyze3306/BedrockOnLinux), que Shard puede instalar |
| macOS | [Blockintosh](https://blockintosh.multision.dev), que Shard puede instalar |

Shard nunca ve tu cuenta de Bedrock: inicias sesión en el juego o en la ventana de ese programa. El Doctor y las copias de seguridad son solo para Java.

## El Doctor

Un doctor de mods que de verdad funciona. Si el juego se cierra con un error, lee el registro y tus mods, te dice qué lo causó y te da el arreglo para aplicarlo con un clic.

<p align="center"><img src="docs/screenshots/es/doctor.webp" alt="El Doctor: el problema, la línea del registro en la que se basa y el arreglo, con el botón Aplicar" width="640"></p>

Puede instalar un mod que falta, cambiar uno por la versión que va con tu juego, desactivar el que falla, poner el Java correcto, reinstalar el loader o quitar un ajuste malo. Si va a tocar los archivos del juego, antes hace una copia de seguridad.

Lo probamos con 62 cierres reales que reportaron otros jugadores y encontró la causa en 53, más de 8 de cada 10 ([cómo lo medimos](docs/doctor-bench.md#real-crashes-corpus), en inglés). No todos tienen arreglo de un clic. Si no sabe explicar el tuyo, [mándanoslo](https://github.com/sebaspi0922/shard-launcher/issues) para que aprenda a reconocerlo.

El Doctor funciona en tu computadora, con reglas fijas y sin IA.

## Mods, modpacks y shaders

En **Explorar** buscas en Modrinth e instalas mods, modpacks, paquetes de recursos, shaders y datapacks. Shard elige la versión que va con tu instancia y añade los otros mods que hagan falta. Para los modpacks, entra en Explorar sin elegir una instancia: cada uno crea la suya.

Cuando tus mods de Modrinth tienen actualizaciones, las ves en la instancia. Las instalas una por una o todas juntas, y Shard hace antes una copia de seguridad. Cuando sale un Minecraft nuevo, **Actualizar a la nueva versión** pasa la instancia con su modpack y los mods que añadiste, y antes te dice cuáles todavía no están listos.

<p align="center"><img src="docs/screenshots/es/explore.webp" alt="Explorar: mods de Modrinth, listos para instalar en la instancia elegida" width="860"></p>

- **CurseForge** también funciona, para Java y para los add-ons de Bedrock, con una clave personal (clave de API) que pides gratis en [console.curseforge.com](https://console.curseforge.com) y pones una sola vez en **Ajustes › Integraciones**. Shard no busca actualizaciones de los archivos de CurseForge.
- **Los shaders de Java** necesitan un mod que los cargue, como Iris. También está en Explorar.

## Si vienes de otro launcher

La primera vez que lo abres, Shard busca el launcher oficial, TLauncher, SKlauncher y Roxy Launcher, y te ofrece traer tus mundos, mods y ajustes. Los copia: tu launcher de antes se queda como estaba.

También trae tus instancias de **CurseForge, Modrinth App, Prism Launcher, PolyMC, MultiMC y ATLauncher**, ahí mismo o más tarde en **Instancias › Importar**. También puedes hacerlo [desde la terminal](docs/guide.md#import-from-curseforge-modrinth-app-prism-polymc-multimc-or-atlauncher) (en inglés).

## Rápido y ligero

Shard está hecho en Rust y no lleva un navegador web dentro. En nuestra prueba en Linux, la ventana apareció en unas dos décimas de segundo y Shard usó unos 73 MB de memoria ([cómo lo medimos](docs/performance.md), en inglés). Minecraft usa su memoria aparte.

El instalador de Windows y el AppImage de Linux pesan menos de 50 MB cada uno. La imagen de disco de macOS pesa menos de 100, porque incluye la versión de Intel y la de Apple Silicon.

## Hazlo tuyo

La app está en español, inglés, alemán, francés, italiano, polaco, portugués de Brasil y ruso.

Shard trae cinco estilos. También puedes poner tu propia imagen de fondo y elegir cuánto desenfocarla u oscurecerla.

<p align="center"><img src="docs/screenshots/es/styles.webp" alt="Ajustes: los cinco estilos (Shard, Grafito, Sebaspi, Paisaje y Aurora) y la opción de poner una imagen de fondo" width="640"></p>

## Copias de seguridad y amigos

- **Copias de seguridad.** Guarda una instancia de Java completa y luego recupera todo o solo sus mundos. También puedes activar copias automáticas, que se hacen mientras Shard está abierto.
- **Ver tu mundo en 3D.** En **Mundos**, **Ver en 3D** abre un mundo de Java en tu navegador, como mapa o en 3D, con el sitio donde quedaste. Se dibuja en tu computador: no se sube nada y el mundo no se toca. Funciona sin internet y con el juego abierto, con mundos de Minecraft 1.13 en adelante.
- **Jugar con amigos.** La pestaña **Amigos** de una instancia de Java prepara [e4mc](https://modrinth.com/mod/e4mc), un mod gratuito. Abres tu mundo en LAN, les mandas a tus amigos el link que te da e4mc y entran, sin abrir puertos. Ellos no necesitan e4mc: solo la misma versión de Minecraft y, si tu instancia tiene otros mods que añaden cosas al juego, también esos mods. La conexión suele pasar por los servidores de e4mc. Si tú y tu amigo tienen una versión reciente del mod, puede ser directa, y cada uno podría ver la IP del otro. Quien tenga el link puede entrar mientras el mundo esté abierto.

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

<sub>Las capturas son de la versión 0.2.0, con datos de ejemplo.</sub>
