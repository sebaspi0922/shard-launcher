**Versión de prueba.** Forge y NeoForge se instalan en Windows, el Doctor arregla más fallos y tus mundos, copias e instalaciones quedan mejor protegidos.

## Qué trae

- **Forge y NeoForge en Windows.** Se instalan con la versión de Java que pide cada Minecraft. Antes, los Forge modernos y NeoForge fallaban si no tenías Java 25.
- **Doctor, arreglos.** Si un arreglo no se puede hacer o no sirvió, propone otro, y no repite lo que acabas de arreglar. Actualiza el loader cuando un mod pide uno más nuevo. Si instala Java, la instancia empieza a usarlo. También reconoce configuraciones y mundos dañados; los mundos no los toca.
- **Doctor, explicaciones.** Cada texto dice qué pasó y qué hacer, y nombra el mod cuando lo sabe. Si no reconoce la causa, te dice qué mods desactivar para encontrarla.
- **Doctor, cierres sin informe.** Si el juego se cierra sin dejar un informe, el Doctor dice cómo se cerró: lo cerró el sistema, lo cerró otro programa, dejó de responder o falló fuera del código del juego.
- **Doctor, idiomas.** Entiende los errores de Fabric también en español, japonés, coreano, vietnamita y chino. Antes solo los leía en inglés.
- **Doctor, Sinytra Connector.** Reconoce este mod, que hace funcionar mods de Fabric en Forge y NeoForge, y ya no dice que esos mods son de otro loader.
- **Restaurar copias.** Restaurar solo los mundos ya no borra los que las copias no guardan, como una carpeta terminada en `.tmp`. Si Shard se cierra a mitad de una restauración, la instancia no queda con los mundos de una versión y el Minecraft de otra. En Linux y macOS ya se restauran copias con archivos que llevan dos puntos en el nombre, como `c:ores.json`.
- **Copias automáticas.** Si el disco donde tienes los mundos está desconectado, las copias nuevas no reemplazan a las últimas que sí los tienen.
- **Instalaciones cortadas.** Si un apagón deja vacío un archivo del juego o del loader, Shard lo vuelve a descargar en vez de fallar al abrir.
- **Disco lleno.** Si no hay espacio para guardar, Shard da el error y conserva el archivo anterior. Antes podía dejarlo cortado.
- **App, CLI y MCP a la vez.** Los cambios de uno ya no borran los del otro, y la misma instancia no se abre dos veces.
- **Ajustes.** Lo que cambias justo antes de cerrar Shard se guarda. Elegir otro fondo ya no borra las fotos que pusiste en la carpeta de fondos de Shard.
- **macOS.** Salir con ⌘Q, desde el Dock o al cerrar sesión ya guarda los ajustes y termina la copia que se esté escribiendo. Si se está instalando un modpack, Shard pregunta antes de salir, y la pregunta se ve aunque la app esté oculta.
- **Minecraft 1.7.2 a 1.18.1.** El juego abre con una copia corregida de Log4j, que escribe los mensajes como texto, sin interpretarlos.
- **Quilt.** «La más reciente» elige el loader estable más nuevo, y «Actualizar loader» ya no ofrece uno más viejo. Las instancias que ya tienes conservan el suyo hasta que lo actualices.
- **Amigos.** Shard avisa de que e4mc puede conectarte directamente con tu amigo si los dos tienen una versión reciente del mod. En ese caso, cada uno podría ver la IP del otro. Si pasas una instancia con e4mc a una versión de Minecraft que el mod no admite, como la 26.4, ya no dice que está lista.
- **Servidor propio (CLI y MCP).** En Linux y macOS, detener un servidor que perdió su supervisor le da tiempo de guardar el mundo. Uno que se corta mientras se crea ya no aparece en la lista sin su mundo.

## Qué falta todavía

- Bedrock y Horizon en Windows son de lo más nuevo: si algo falla, abre un issue.
- En Windows, Bedrock abre la versión que tengas de la Store: Shard no elige otra. La versión de Android (mcpelauncher) no está en Windows.
- El servidor propio solo está en el CLI y el MCP, y puede cambiar.
- La instalación de un modpack todavía no se puede cancelar.

Desde la 0.1.5 o la 0.2.0-beta.2 en adelante, elige Beta en **Ajustes → Acerca de → Canal de actualizaciones** y Shard te ofrece esta versión. La 0.2.0-beta.1 no tiene el canal Beta: instálala a mano.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.0-beta.5-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Shard aún no tiene firma oficial: si Windows muestra un aviso, pulsa **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La primera vez, intenta abrirlo y luego pulsa **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. En macOS 14 o anterior, haz clic derecho en Shard y elige **Abrir**.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** Forge and NeoForge install on Windows, the Doctor fixes more problems, and your worlds, backups and installs are better protected.

## What's new

- **Forge and NeoForge on Windows.** They install with the Java version each Minecraft asks for. Before, modern Forge and NeoForge failed unless you had Java 25.
- **Doctor, fixes.** If a fix isn't possible or didn't help, it suggests another one, and it doesn't repeat what you just fixed. It updates the loader when a mod asks for a newer one. If it installs Java, the instance starts using it. It also recognizes damaged settings files and worlds; it never touches the worlds.
- **Doctor, explanations.** Each text says what happened and what to do, and names the mod when it knows it. If it doesn't recognize the cause, it tells you which mods to turn off to find it.
- **Doctor, closing without a report.** If the game closes without leaving a report, the Doctor says how it closed: the system closed it, another program did, it stopped responding, or it failed outside the game's own code.
- **Doctor, languages.** It also understands Fabric's errors in Spanish, Japanese, Korean, Vietnamese and Chinese. Before, it only read them in English.
- **Doctor, Sinytra Connector.** It recognizes this mod, which makes Fabric mods work on Forge and NeoForge, and no longer says those mods are for another loader.
- **Restoring backups.** Restoring only the worlds no longer deletes the ones backups don't store, such as a folder ending in `.tmp`. If Shard closes in the middle of a restore, the instance isn't left with the worlds of one version and the Minecraft of another. On Linux and macOS, backups with files that have a colon in their name, such as `c:ores.json`, can now be restored.
- **Automatic backups.** If the disk that holds your worlds is unplugged, new backups don't replace the last ones that do have them.
- **Interrupted installs.** If a power cut leaves a file of the game or the loader empty, Shard downloads it again instead of failing to open.
- **Full disk.** If there is no room to save, Shard reports the error and keeps the previous file. Before, it could leave it cut short.
- **App, CLI and MCP at once.** Changes made in one no longer erase those of another, and the same instance doesn't open twice.
- **Settings.** What you change right before closing Shard is saved. Choosing another background no longer deletes the photos you put in Shard's backgrounds folder.
- **macOS.** Quitting with ⌘Q, from the Dock or by logging out now saves your settings and finishes the backup being written. If a modpack is being installed, Shard asks before quitting, and you see the question even if the app is hidden.
- **Minecraft 1.7.2 to 1.18.1.** The game opens with a corrected copy of Log4j, which writes messages as text, without interpreting them.
- **Quilt.** "Latest" picks the newest stable loader, and "Update loader" no longer offers an older one. Instances you already have keep theirs until you update it.
- **Friends.** Shard says that e4mc can connect you and your friend directly if you both have a recent version of the mod. In that case, each of you could see the other's IP address. If you move an instance with e4mc to a Minecraft version the mod doesn't support, such as 26.4, it no longer says it's ready.
- **Your own server (CLI and MCP).** On Linux and macOS, stopping a server that lost its supervisor gives it time to save the world. One that is cut short while being created no longer shows up in the list without its world.

## Not there yet

- Bedrock and Horizon on Windows are among the newest parts: if something breaks, please open an issue.
- On Windows, Bedrock opens whatever version you have from the Store: Shard doesn't pick another one. The Android version (mcpelauncher) isn't available on Windows.
- Your own server is only in the CLI and the MCP, and may change.
- A modpack install can't be cancelled yet.

From 0.1.5, or from 0.2.0-beta.2 onwards, choose Beta in **Settings → About → Update channel** and Shard offers you this version. 0.2.0-beta.1 has no Beta channel: install it by hand.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.0-beta.5-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. Shard doesn't have an official signature yet: if Windows shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The first time, try to open it and then press **Open Anyway** in **System Settings → Privacy & Security**. On macOS 14 or earlier, right-click Shard and choose **Open**.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
