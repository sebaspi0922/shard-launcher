**Versión de prueba.** Una interfaz más clara, un botón para parar la partida sin perder lo jugado y arreglos para modpacks, Forge y el Doctor.

## Qué trae

- **Parar una partida.** «Jugar» pasa a ser «Parar» mientras el juego está abierto, y la barra de título dice qué está corriendo. Shard pregunta antes, le pide al juego que guarde y se cierre, y espera hasta un minuto antes de cerrarlo a la fuerza. Antes lo cerraba de golpe y se perdía lo jugado desde el último guardado. Con BedrockOnLinux sal antes del mundo: lo último que hiciste puede no guardarse.
- **Estilo nuevo.** Las instalaciones nuevas empiezan con el estilo Shard, negro cálido y ámbar. Si ya usabas Shard, conservas el tuyo; el nuevo está en Ajustes.
- **Interfaz.** Inicio, la Biblioteca, la página de cada instancia, Skins, las cuentas, el Doctor y Ajustes tienen menos recuadros y dicen cada dato una sola vez. La barra lateral muestra el nombre de cada sección y Ajustes tiene un índice. Los avisos salen en una franja abajo, sin tapar nada.
- **Lectura y teclado.** Ningún texto mide menos de 12 px, y los textos y los bordes de los controles tienen más contraste en todos los estilos. Una foto clara de fondo se ve bastante más oscura para que se lea lo que hay encima. Las cuentas, las capas y la elección del loader se manejan con el teclado.
- **Explorar.** Así se llama ahora la página para buscar contenido. «Instalar en» dice a qué instancia va lo que instalas, y la búsqueda sigue su versión. La ficha de un proyecto marca la versión que tienes y deja cambiarla; antes ese botón no hacía nada.
- **Modpacks.** Un modpack puede seguir instalándose en segundo plano, y solo aparece como instancia cuando está completo. Los archivos que un pack de CurseForge marca como opcionales se instalan desactivados. Un pack que declara mal el tamaño de un archivo ya se instala si el hash coincide, como Better MC BMC2 v40 y BMC4 v59.
- **Forge y NeoForge.** Shard instala también las versiones de Forge cuyo instalador solo funcionaba desde su ventana, como la 1.20.1-47.2.0, y encuentra las que un pack nombra de forma incompleta. Si una instalación se corta a la mitad, se repite en el siguiente inicio.
- **Java.** Con un loader, Shard usa la versión de Java que pide Minecraft, no una más nueva que tengas instalada. Si no la tienes, la descarga una vez. La que elegiste a mano en una instancia no cambia.
- **Doctor.** Acierta más con el mod culpable y culpa menos a los que no tienen que ver. Si lo viejo es el loader, lo dice en vez de culpar al mod. También entiende errores de servidores y argumentos de memoria mal escritos, como `-Xmx4GB`. En Forge 1.12.2 y anteriores ya no dice que un mod es para otra versión cuando sí funciona.
- **Doctor, avisos falsos.** Ya no da por ausentes mods que sí están, como Kotlin for Forge, y compara las versiones igual que Forge.
- **Importar.** Si falla la importación del primer inicio, «Reintentar» trae solo lo que falta. Si cierras Shard a la mitad, el asistente vuelve al abrirlo. Dos importaciones a la vez ya no pueden vaciar un archivo original de Roxy.
- **Bedrock en Linux.** Si BedrockOnLinux perdió la sesión de Xbox, Shard lo avisa en la instancia y ofrece «Iniciar sesión en Xbox». Sin ella no hay Realms, servidores, amigos ni Marketplace.
- **Horizon en macOS.** Ya se instala: antes fallaba con «Permission denied».
- **Ventana.** Se abre entera en pantallas pequeñas o con mucha escala, y vuelve bien desde la bandeja aunque cambies de monitor. En Linux con X11, cambiar la escala del escritorio ya no cierra Shard.
- **Versiones y ajustes.** Volver a elegir la versión o el loader que ya tenía una instancia no le cambia la versión del loader. Los avisos al cambiar de versión o restaurar una copia salen solo cuando hacen falta. Los deslizadores responden al primer clic.
- **CLI y MCP.** `shard instance stop` y la herramienta del MCP también esperan a que el juego guarde, así que pueden tardar más de un minuto. Hay un comando nuevo, `shard bedrock login`, y `shard instance set <id> jvm-args "-XX:+UseG1GC"` funciona tal como lo muestra la ayuda. Una segunda importación a la vez falla con `import_running`.

## Qué falta todavía

- En Windows, Bedrock y Horizon son experimentales: todavía no los hemos probado jugando en un equipo real.
- En Windows, Bedrock abre la versión que tengas de la Store: Shard no elige otra. La versión de Android (mcpelauncher) no está en Windows.
- El servidor propio solo está en el CLI y el MCP, y puede cambiar.
- La instalación de un modpack todavía no se puede cancelar.
- «Parar» se probó con juegos reales solo en Linux. Si falla en Windows o macOS, abre un issue.
- Blockintosh en macOS está menos probado que el resto. Si algo falla, abre un issue.

Desde la 0.1.5, la 0.2.0-beta.2 o la 0.2.0-beta.3, elige Beta en **Ajustes → Acerca de → Canal de actualizaciones** y Shard te ofrece esta versión. La 0.2.0-beta.1 no tiene el canal Beta: instálala a mano.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.0-beta.4-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app no tiene firma Developer ID ni notarización. Haz clic derecho en Shard y elige **Abrir**; si se bloquea, habilita solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y vuelve a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** A clearer interface, a button that stops the game without losing your progress, and fixes for modpacks, Forge and the Doctor.

## What's new

- **Stopping a game.** "Play" turns into "Stop" while the game is open, and the title bar says what is running. Shard asks first, tells the game to save and close, and waits up to a minute before forcing it. Before, it closed the game at once and you lost what you had played since the last save. With BedrockOnLinux, leave the world first: the last thing you did may not be saved.
- **New style.** New installs start with the Shard style, warm black and amber. If you already used Shard, you keep yours; the new one is in Settings.
- **Interface.** Home, the Library, each instance's page, Skins, accounts, the Doctor and Settings have fewer boxes and say each thing once. The sidebar shows the name of each section and Settings has an index. Notices appear in a strip at the bottom, without covering anything.
- **Reading and keyboard.** No text is smaller than 12 px, and texts and control edges have more contrast in every style. A light background photo looks quite a bit darker so you can read what sits on it. Accounts, capes and the choice of loader work with the keyboard.
- **Explore.** That is now the name of the page where you look for content. "Install in" says which instance gets what you install, and the search follows its version. A project's page marks the version you have and lets you change it; before, that button did nothing.
- **Modpacks.** A modpack can keep installing in the background, and only shows up as an instance when it is complete. Files that a CurseForge pack marks as optional are installed turned off. A pack that declares the wrong size for a file now installs if the hash matches, like Better MC BMC2 v40 and BMC4 v59.
- **Forge and NeoForge.** Shard also installs the Forge versions whose installer only worked from its window, such as 1.20.1-47.2.0, and finds the ones a pack names incompletely. If an install is cut short, it is repeated on the next launch.
- **Java.** With a loader, Shard uses the Java version Minecraft asks for, not a newer one you have installed. If you don't have it, Shard downloads it once. The one you picked by hand for an instance doesn't change.
- **Doctor.** It finds the mod at fault more often and blames unrelated ones less. If the loader is what's old, it says so instead of blaming the mod. It also understands server errors and mistyped memory arguments, such as `-Xmx4GB`. On Forge 1.12.2 and older it no longer says a mod is for another version when it works.
- **Doctor, false warnings.** It no longer reports mods as missing when they are there, such as Kotlin for Forge, and compares versions the way Forge does.
- **Import.** If the first-run import fails, "Retry" brings only what is missing. If you close Shard halfway, the wizard comes back when you open it. Two imports at once can no longer empty one of Roxy's original files.
- **Bedrock on Linux.** If BedrockOnLinux lost its Xbox session, Shard says so on the instance and offers "Sign in to Xbox". Without it there are no Realms, servers, friends or Marketplace.
- **Horizon on macOS.** It installs now: before, it failed with "Permission denied".
- **Window.** It opens whole on small screens or with a high scale, and comes back properly from the tray even if you change monitors. On Linux with X11, changing the desktop scale no longer closes Shard.
- **Versions and settings.** Choosing again the version or loader an instance already had doesn't change its loader version. The warnings when changing version or restoring a backup appear only when they apply. Sliders respond to the first click.
- **CLI and MCP.** `shard instance stop` and the MCP tool also wait for the game to save, so they can take more than a minute. There is a new command, `shard bedrock login`, and `shard instance set <id> jvm-args "-XX:+UseG1GC"` works as the help shows it. A second import at the same time fails with `import_running`.

## Not there yet

- On Windows, Bedrock and Horizon are experimental: we haven't played them on a real computer yet.
- On Windows, Bedrock opens whatever version you have from the Store: Shard doesn't pick another one. The Android version (mcpelauncher) isn't available on Windows.
- Your own server is only in the CLI and the MCP, and may change.
- A modpack install can't be cancelled yet.
- "Stop" was tested with real games only on Linux. If it fails on Windows or macOS, please open an issue.
- Blockintosh on macOS has had less testing than the rest. If something breaks, please open an issue.

From 0.1.5, 0.2.0-beta.2 or 0.2.0-beta.3, choose Beta in **Settings → About → Update channel** and Shard offers you this version. 0.2.0-beta.1 has no Beta channel: install it by hand.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.0-beta.4-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. If SmartScreen shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The app has no Developer ID signature or notarization. Right-click Shard and choose **Open**; if it's blocked, allow just this copy with `xattr -dr com.apple.quarantine /Applications/Shard.app` and open it again.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
