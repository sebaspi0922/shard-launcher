**Nuevo:** Minecraft Bedrock junto a tus instancias de Java, jugar con amigos con un link, parar la partida desde Shard y un Doctor que arregla más fallos.

## Qué trae

- **Bedrock.** Crea instancias de Minecraft Bedrock y ábrelas desde Shard. En Windows se abren con el juego de la Microsoft Store; en Linux, con BedrockOnLinux, y en macOS, con Blockintosh: Shard instala estos dos y comprueba la descarga. En Linux y macOS también abre la versión de Android si ya tienes mcpelauncher, con un aviso porque suele ir atrasada. Shard no guarda tu cuenta de Xbox ni de Google: el inicio de sesión lo hace cada motor.
- **Contenido de Bedrock.** Instala add-ons, texturas y mundos desde un archivo (`.mcpack`, `.mcaddon`, `.mcworld`…) o búscalos en CurseForge con tu clave de API. En macOS se importan desde el propio motor.
- **Jugar con amigos.** Las instancias Java tienen una pestaña «Amigos»: Shard instala el mod e4mc y, cuando abres tu mundo en LAN, el link para invitar aparece ahí y en `shard lan link`. Funciona con Fabric, Quilt, Forge y NeoForge. En Minecraft 26.3, abrir en LAN está en **Esc → Opciones del mundo**. Tus amigos no tienen que instalar e4mc y no hay que abrir puertos. La conexión suele pasar por los servidores de e4mc. Si tú y tu amigo tienen una versión reciente del mod, puede ser directa, y cada uno podría ver la IP del otro.
- **Parar una partida.** «Jugar» pasa a ser «Parar» mientras el juego está abierto. Shard pregunta antes, le pide al juego que guarde y se cierre, y espera hasta un minuto antes de cerrarlo a la fuerza. Con BedrockOnLinux sal antes del mundo: lo último que hiciste puede no guardarse. Si Bedrock se abre con la Microsoft Store, Blockintosh o mcpelauncher, ciérralo desde el propio juego.
- **Interfaz.** Hay menos recuadros, la barra lateral muestra el nombre de cada sección, Ajustes tiene un índice y los avisos salen en una franja abajo, sin tapar nada. Las instalaciones nuevas empiezan con el estilo Shard, negro cálido y ámbar. Si ya usabas Shard, conservas el tuyo; el nuevo está en Ajustes.
- **Crear y encontrar instancias.** Al crear una instancia eliges primero la edición (Java, Bedrock u Horizon) y después solo ves sus opciones. Si tienes de más de una, puedes filtrar la lista.
- **Explorar.** Así se llama ahora la sección «Contenido» de la barra lateral. «Instalar en» dice a qué instancia va lo que instalas. La ficha de un proyecto marca la versión que tienes y deja cambiarla; antes ese botón no hacía nada.
- **Modpacks.** Un modpack puede seguir instalándose en segundo plano y solo aparece como instancia cuando está completo. Los archivos que un pack de CurseForge marca como opcionales se instalan desactivados. Un pack que declara mal el tamaño de un archivo ya se instala si el hash coincide, como Better MC BMC2 v40 y BMC4 v59.
- **Forge y NeoForge.** En Windows, NeoForge y Forge para Minecraft 1.17 o posterior ya se instalan sin tener Java 25. En todos los sistemas, Shard instala también las versiones de Forge cuyo instalador solo funcionaba desde su ventana, como la 1.20.1-47.2.0. Si una instalación se corta a la mitad, se repite en el siguiente inicio.
- **Java y loaders.** Con un loader, Shard usa la versión de Java que pide Minecraft, no una más nueva que tengas instalada, y la descarga si te falta. La versión del loader ya no cambia sola: subes a la nueva con «Actualizar loader». En Quilt, «La más reciente» elige la versión estable más nueva.
- **Doctor, arreglos.** Si un arreglo no se puede hacer o no sirvió, propone otro. Actualiza el loader cuando un mod pide uno más nuevo y, si instala Java, la instancia empieza a usarlo. También reconoce configuraciones y mundos dañados; los mundos no los toca. «Deshacer» devuelve solo los mods y los ajustes, así que ya no pierdes lo que jugaste después del arreglo.
- **Doctor, diagnóstico.** Acierta más con el mod culpable, dice qué pasó y qué hacer, y ya no da por ausentes mods que sí están, como Kotlin for Forge. Reconoce Sinytra Connector y entiende los errores de Fabric también en español, japonés, coreano, vietnamita y chino. Si no reconoce la causa, te dice qué mods desactivar para encontrarla. Si el juego se cierra sin dejar un informe, dice cómo se cerró.
- **Horizon.** Shard ya encuentra e instala la build más reciente de este cliente de Minecraft escrito en Rust, también en macOS, y comprueba su firma. Además, busca e instala mods, shaders y texturas de su registro oficial. Para jugar necesitas una cuenta de Microsoft con Minecraft: Java Edition.
- **Copias.** Si una instancia tiene activadas las copias automáticas, la app las hace mientras está abierta; en la 0.1.5 el ajuste no hacía nada. Restaurar una copia completa devuelve también la versión de Minecraft y el loader que tenía. Restaurar ya no borra los mundos que las copias no guardan, como una carpeta terminada en `.tmp`.
- **Papelera.** Las instancias que llevan más de 30 días en la papelera se borran para siempre al abrir Shard. Si quieres conservar alguna, recupérala antes de actualizar.
- **Cortes y disco lleno.** Si un apagón deja vacío un archivo del juego o del loader, Shard lo vuelve a descargar. Si no hay espacio para guardar, da el error y conserva el archivo anterior.
- **Ajustes.** Lo que cambias justo antes de cerrar Shard se guarda, también en macOS al salir con ⌘Q o desde el Dock. Elegir otro fondo ya no borra las fotos que pusiste en la carpeta de fondos de Shard.
- **Primer inicio.** Shard encuentra también la carpeta `.minecraft` de TLauncher, de SKlauncher y del launcher oficial en Flatpak, y si el perfil que importas tiene su propia carpeta de juego, copia de ahí los mundos y los mods. Si la importación falla, «Reintentar» trae solo lo que falta.
- **Lectura y teclado.** Ningún texto mide menos de 12 px, y los textos y los bordes de los controles tienen más contraste en todos los estilos. Los avisos, Skins, Registros y las opciones de aspecto se alcanzan con Tab.
- **Ventana.** Se abre entera en pantallas pequeñas o con mucha escala. En Linux con X11, cambiar la escala del escritorio ya no cierra Shard.
- **Memoria.** La pestaña Capturas gasta bastante menos en Linux, y el visor de skins pinta más rápido.
- **Minecraft 1.7.2 a 1.18.1.** El juego abre con una copia corregida de Log4j, que escribe los mensajes como texto, sin interpretarlos.
- **CLI y MCP.** Manejan las tres ediciones con `--edition` y los motores con `shard engines`. Hay comandos nuevos como `shard instance stop`, `shard instance update-loader` y `shard lan`. El MCP hace casi todo lo que hace el CLI fuera del juego y pide `confirm: true` antes de instalar, borrar o restaurar. `shard import` encuentra por su cuenta la carpeta de Prism y PolyMC, también en Flatpak, y trae instancias de ATLauncher. Los mensajes del CLI ahora salen en inglés. Lo que cambias desde la app, el CLI y el MCP a la vez ya no se pisa, y la misma instancia no se abre dos veces.
- **Servidor propio (experimental).** Desde el CLI y el MCP, `shard host` crea y enciende un servidor Java, Vanilla o Fabric, con los mods y un mundo de tu instancia.

## Qué falta todavía

- El link de «Amigos» se probó con juegos reales solo en Linux. Si no aparece en Windows o macOS, abre un issue.
- En Windows, con Minecraft 1.20.4 o anterior y el juego en español o francés, el link puede seguir a la vista después de `/e4mc stop`, hasta que salgas del mundo.
- Bedrock y Horizon todavía no se han jugado en un equipo real con Windows. Si algo falla, abre un issue.
- En Windows, Bedrock abre la versión que tengas de la Store: Shard no elige otra. La versión de Android (mcpelauncher) no está en Windows.
- Blockintosh en macOS está menos probado que el resto, y «Parar» todavía no se ha probado con juegos reales en macOS.
- El servidor propio solo está en el CLI y el MCP, y puede cambiar.
- La instalación de un modpack todavía no se puede cancelar.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.0-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`. Si ya tienes el AppImage de una versión anterior, Shard se actualiza solo desde el aviso.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Shard aún no tiene firma oficial: si Windows muestra un aviso, pulsa **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La primera vez, intenta abrirlo y luego pulsa **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. En macOS 14 o anterior, haz clic derecho en Shard y elige **Abrir**.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**New:** Minecraft Bedrock next to your Java instances, playing with friends through a link, stopping the game from Shard, and a Doctor that fixes more problems.

## What's new

- **Bedrock.** Create Minecraft Bedrock instances and open them from Shard. On Windows they open with the Microsoft Store game; on Linux, with BedrockOnLinux, and on macOS, with Blockintosh: Shard installs these two and checks the download. On Linux and macOS it also opens the Android version if you already have mcpelauncher, with a notice because it usually lags behind. Shard doesn't store your Xbox or Google account: each engine handles the sign-in.
- **Bedrock content.** Install add-ons, texture packs and worlds from a file (`.mcpack`, `.mcaddon`, `.mcworld`…) or search for them on CurseForge with your API key. On macOS you import them from the engine itself.
- **Playing with friends.** Java instances have a "Friends" tab: Shard installs the e4mc mod and, when you open your world to LAN, the invite link appears there and in `shard lan link`. It works with Fabric, Quilt, Forge and NeoForge. In Minecraft 26.3, opening to LAN is under **Esc → World Options**. Your friends don't have to install e4mc, and there are no ports to open. The connection usually goes through e4mc's servers. If you and your friend both have a recent version of the mod, it can be direct, and each of you could see the other's IP address.
- **Stopping a game.** "Play" turns into "Stop" while the game is open. Shard asks first, tells the game to save and close, and waits up to a minute before forcing it to close. With BedrockOnLinux, leave the world first: the last thing you did may not be saved. If Bedrock opens with the Microsoft Store, Blockintosh or mcpelauncher, close it from the game itself.
- **Interface.** There are fewer boxes, the sidebar shows the name of each section, Settings has an index, and notices appear in a strip at the bottom without covering anything. New installs start with the Shard style, warm black and amber. If you already used Shard, you keep yours; the new one is in Settings.
- **Creating and finding instances.** When you create an instance you first choose the edition (Java, Bedrock or Horizon) and then see only its options. If you have more than one edition, you can filter the list.
- **Explore.** This is the new name of the "Content" section in the sidebar. "Install in" says which instance gets what you install. A project's page marks the version you have and lets you change it; before, that button did nothing.
- **Modpacks.** A modpack can keep installing in the background, and only shows up as an instance when it is complete. Files that a CurseForge pack marks as optional are installed turned off. A pack that declares the wrong size for a file now installs if the hash matches, such as Better MC BMC2 v40 and BMC4 v59.
- **Forge and NeoForge.** On Windows, NeoForge and Forge for Minecraft 1.17 or later now install without having Java 25. On every system, Shard also installs the Forge versions whose installer only worked from its own window, such as 1.20.1-47.2.0. If an install is cut halfway, it runs again on the next launch.
- **Java and loaders.** With a loader, Shard uses the Java version Minecraft asks for, not a newer one you have installed, and downloads it if it's missing. The loader version no longer changes by itself: you move to the new one with "Update loader". On Quilt, "Latest" picks the newest stable version.
- **Doctor, fixes.** If a fix isn't possible or didn't help, it suggests another one. It updates the loader when a mod asks for a newer one and, if it installs Java, the instance starts using it. It also recognizes damaged settings files and worlds; it never touches the worlds. "Undo" puts back only the mods and settings, so you no longer lose what you played after the fix.
- **Doctor, diagnosis.** It is better at finding the mod to blame, says what happened and what to do, and no longer reports mods as missing when they are there, such as Kotlin for Forge. It recognizes Sinytra Connector and also understands Fabric's errors in Spanish, Japanese, Korean, Vietnamese and Chinese. If it doesn't recognize the cause, it tells you which mods to turn off to find it. If the game closes without leaving a report, it says how it closed.
- **Horizon.** Shard now finds and installs the latest build of this Minecraft client written in Rust, on macOS too, and checks its signature. It also searches and installs mods, shaders and texture packs from its official registry. To play you need a Microsoft account that owns Minecraft: Java Edition.
- **Backups.** If an instance has automatic backups turned on, the app makes them while it is open; in 0.1.5 the setting did nothing. Restoring a full backup also brings back the Minecraft version and loader it had. Restoring no longer deletes the worlds that backups don't store, such as a folder ending in `.tmp`.
- **Trash.** Instances that have been in the trash for more than 30 days are deleted for good when Shard opens. If you want to keep one, restore it before you update.
- **Power cuts and full disks.** If a power cut leaves a file of the game or the loader empty, Shard downloads it again. If there is no room to save, it reports the error and keeps the previous file.
- **Settings.** What you change right before closing Shard is saved, also on macOS when you quit with ⌘Q or from the Dock. Choosing another background no longer deletes the photos you put in Shard's backgrounds folder.
- **First start.** Shard also finds the `.minecraft` folder of TLauncher, SKlauncher and the official launcher on Flatpak, and if the profile you import has its own game folder, it copies the worlds and mods from there. If the import fails, "Retry" brings only what is missing.
- **Reading and keyboard.** No text is smaller than 12 px, and texts and control edges have more contrast in every style. Notices, Skins, Logs and the appearance options can be reached with Tab.
- **Window.** It opens whole on small screens or with a high scale. On Linux with X11, changing the desktop scale no longer closes Shard.
- **Memory.** The Screenshots tab uses much less on Linux, and the skin viewer draws faster.
- **Minecraft 1.7.2 to 1.18.1.** The game opens with a corrected copy of Log4j, which writes messages as text, without interpreting them.
- **CLI and MCP.** They handle the three editions with `--edition` and the engines with `shard engines`. There are new commands such as `shard instance stop`, `shard instance update-loader` and `shard lan`. The MCP does almost everything the CLI does outside the game, and asks for `confirm: true` before installing, deleting or restoring. `shard import` finds the Prism and PolyMC folder by itself, on Flatpak too, and brings instances from ATLauncher. The CLI's messages are now in English. Changes made in the app, the CLI and the MCP at once no longer overwrite each other, and the same instance doesn't open twice.
- **Your own server (experimental).** From the CLI and the MCP, `shard host` creates and starts a Java server, Vanilla or Fabric, with the mods and a world from your instance.

## Not there yet

- The "Friends" link was tested with real games only on Linux. If it doesn't appear on Windows or macOS, please open an issue.
- On Windows, with Minecraft 1.20.4 or older and the game in Spanish or French, the link may stay in view after `/e4mc stop`, until you leave the world.
- Bedrock and Horizon haven't been played on a real Windows computer yet. If something breaks, please open an issue.
- On Windows, Bedrock opens whatever version you have from the Store: Shard doesn't pick another one. The Android version (mcpelauncher) isn't available on Windows.
- Blockintosh on macOS is less tested than the rest, and "Stop" hasn't been tested with real games on macOS yet.
- Your own server is only in the CLI and the MCP, and may change.
- A modpack install can't be cancelled yet.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.0-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`. If you already have the AppImage of an earlier version, Shard updates itself from the notice.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. Shard doesn't have an official signature yet: if Windows shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The first time, try to open it and then press **Open Anyway** in **System Settings → Privacy & Security**. On macOS 14 or earlier, right-click Shard and choose **Open**.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
