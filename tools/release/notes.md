Trae tus instancias de Prism, PolyMC, MultiMC y ATLauncher, entra al mundo de un amigo con un código y juega con menos fallos.

## Qué trae

- **Importar de otro launcher.** Pulsa «Importar» en Instancias y elige qué traer de Prism, PolyMC, MultiMC o ATLauncher. Vienen con sus mundos, sus mods, su memoria y sus argumentos de Java, y los originales no se tocan. Si Shard no encuentra el launcher, elige su carpeta.
- **Unirme a un amigo.** En **Servidores → Unirme a un amigo**, pega lo que te mandó y Shard abre el juego en su mundo, con la versión correcta. Si te faltan mods, te dice cuáles. Necesitas una cuenta de Microsoft con Minecraft comprado.
- **Primera pantalla nueva.** El idioma, la importación y la cuenta salen en una página. En Windows y Mac, Shard abre ya en el idioma de tu equipo si es español o inglés.
- **Debian y Ubuntu.** Hay un `.deb`, que pone Shard en el menú y el comando `shard` en la terminal.
- **Mac.** La ventana tiene los botones de macOS, y el verde la pone en pantalla completa. En Minecraft 1.12.2 o anterior, el ratón y el teclado ya responden. En chips Apple, Shard baja el Java que piden las versiones hasta la 1.17.1.

## Qué se arregló

- **Mundos y copias.** Si juegas mientras se restaura una copia, la restauración se detiene y no pierdes nada. Un doble clic ya no borra para siempre una instancia, una copia o el mundo de al lado. Las copias automáticas ya no borran las últimas de un mundo que está en un disco desconectado.
- **Papelera.** Una instancia vuelve entera aunque algo falle a la mitad, y también desde otro disco.
- **Explorar.** Bajar mucho en la lista ya no cierra Shard.
- **Java.** Si un sitio de descarga no responde, Shard prueba otros dos.
- **Forge y NeoForge.** Si se pierde un archivo de la instalación, Shard lo repone. Forge para Minecraft 1.6.4 ya se instala.
- **Sin internet.** Un juego ya instalado abre enseguida, sin esperar hasta 2 minutos.
- **Mods.** Al actualizar uno, Shard trae la librería que necesite y avisa si falta algo o si dos no son compatibles. Lo que desactives o quites mientras tanto se respeta.
- **Datapacks y modpacks.** Los datapacks de Modrinth se instalan en el mundo que elijas. Si una descarga de un modpack falla, Shard prueba las otras direcciones.
- **Doctor.** Acusa menos a mods que funcionan y acierta más con la causa. Si pulsas «Parar» porque el juego se congeló, díselo y lo tiene en cuenta.
- **Bedrock y Horizon.** Se instalan todos los mundos de un mapa de Bedrock. Con BedrockOnLinux, el primer «Jugar» descarga el juego. Horizon se actualiza sin convertir la instancia en otra.
- **Cuentas.** El inicio de sesión espera los 15 minutos que dura el código, y en Windows ya se guardan las sesiones largas.
- **Servidores.** «Entrar» funciona con más direcciones y, si falla, dice por qué.
- **Teclado y lector de pantalla.** Se llega con el teclado a las versiones, los menús y las capturas, y el lector lee los nombres que faltaban.
- **Windows.** Shard ya no abre una consola negra, y el instalador actualiza en la misma carpeta.

El detalle está en las notas de las versiones de prueba: [beta 1](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.1), [beta 2](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.2) y [beta 3](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.3).

## Qué falta todavía

- Importar de CurseForge y de Modrinth App.
- Entrar al mundo de un amigo no se ha probado con dos cuentas compradas.
- Si tu amigo pierde la conexión, Shard le sigue mostrando el link viejo. Tiene que volver a abrir el mundo y mandarte el nuevo.
- Restaurar varias veces seguidas puede borrar copias automáticas viejas.
- Shard todavía no hace copias de los mundos de Bedrock.
- En Windows, si sales de Shard con un juego abierto, su ventana se queda quieta hasta que cierres el juego. No se pierde nada.
- Si instalaste ATLauncher como paquete de Linux, elige su carpeta: `~/.local/share/atlauncher`.

Shard está en beta. Si algo te falla, abre un issue.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.1-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`. Si ya tienes el AppImage de una versión anterior, Shard se actualiza solo desde el aviso.
- **Debian 12, Ubuntu 22.04 o posteriores**. Descarga el `.deb` y, en esa carpeta, ejecuta `sudo apt install ./Shard-0.2.1-linux-x86_64.deb`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Shard aún no tiene firma oficial: si Windows muestra un aviso, pulsa **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La primera vez, intenta abrirlo y luego pulsa **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. En macOS 14 o anterior, haz clic derecho en Shard y elige **Abrir**.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

Bring your instances from Prism, PolyMC, MultiMC and ATLauncher, join a friend's world with a code and play with fewer bugs.

## What's new

- **Import from another launcher.** Press "Import" in Instances and choose what to bring from Prism, PolyMC, MultiMC or ATLauncher. They come with their worlds, mods, memory and Java arguments, and the originals stay as they are. If Shard doesn't find the launcher, choose its folder.
- **Join a friend.** In **Servers → Join a friend**, paste what they sent you and Shard opens the game in their world, with the right version. If you are missing mods, it says which ones. You need a Microsoft account that owns Minecraft.
- **New first screen.** The language, the import and the account are on one page. On Windows and Mac, Shard now opens in the language of your computer if it is Spanish or English.
- **Debian and Ubuntu.** There is a `.deb`, which puts Shard in the menu and the `shard` command in the terminal.
- **Mac.** The window has the macOS buttons, and the green one makes it fullscreen. In Minecraft 1.12.2 or earlier, the mouse and the keyboard now respond. On Apple chips, Shard downloads the Java that versions up to 1.17.1 need.

## What was fixed

- **Worlds and backups.** If you play while a backup is being restored, the restore stops and you lose nothing. A double click no longer deletes an instance, a backup or the world next to it for good. Automatic backups no longer delete the last ones of a world that is on a disk that isn't connected.
- **Trash.** An instance comes back whole even if something fails halfway, also from another disk.
- **Explore.** Scrolling far down the list no longer closes Shard.
- **Java.** If one download site doesn't respond, Shard tries two others.
- **Forge and NeoForge.** If a file of the installation is lost, Shard puts it back. Forge for Minecraft 1.6.4 now installs.
- **Offline.** A game that is already installed opens right away, without waiting up to 2 minutes.
- **Mods.** When you update one, Shard brings the library it needs and says if something is missing or if two are not compatible. What you turn off or remove meanwhile stays that way.
- **Datapacks and modpacks.** Datapacks from Modrinth are installed in the world you choose. If a download of a modpack fails, Shard tries the other addresses.
- **Doctor.** It blames working mods less often and finds the right cause more often. If you press "Stop" because the game froze, tell it and it takes that into account.
- **Bedrock and Horizon.** All the worlds of a Bedrock map are installed. With BedrockOnLinux, the first "Play" downloads the game. Horizon updates without turning the instance into another one.
- **Accounts.** Signing in waits the 15 minutes the code lasts, and long sessions are now saved on Windows.
- **Servers.** "Join" works with more addresses and, if it fails, says why.
- **Keyboard and screen reader.** You can reach the versions, the menus and the screenshots with the keyboard, and the screen reader reads the names that were missing.
- **Windows.** Shard no longer opens a black console, and the installer updates it in the same folder.

The details are in the notes of the test versions: [beta 1](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.1), [beta 2](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.2) and [beta 3](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.3).

## Not there yet

- Importing from CurseForge and Modrinth App.
- Joining a friend's world hasn't been tested with two accounts that own the game.
- If your friend loses the connection, Shard still shows them the old link. They have to open the world again and send you the new one.
- Restoring several times in a row can delete old automatic backups.
- Shard doesn't back up Bedrock worlds yet.
- On Windows, if you quit Shard with a game open, its window stays still until you close the game. Nothing is lost.
- If you installed ATLauncher as a Linux package, choose its folder: `~/.local/share/atlauncher`.

Shard is in beta. If something fails for you, please open an issue.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.1-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`. If you already have the AppImage of an earlier version, Shard updates itself from the notice.
- **Debian 12, Ubuntu 22.04 or later**. Download the `.deb` and, in that folder, run `sudo apt install ./Shard-0.2.1-linux-x86_64.deb`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. Shard doesn't have an official signature yet: if Windows shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The first time, try to open it and then press **Open Anyway** in **System Settings → Privacy & Security**. On macOS 14 or earlier, right-click Shard and choose **Open**.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
