**Versión de prueba.** Corrige fallos que podían borrar mundos, copias o instancias, y otros que cerraban Shard o no dejaban abrir el juego.

## Qué cambia

### Mundos, copias y papelera

- **Restaurar una copia.** Si juegas mientras se restaura, la restauración se detiene y no toca nada. Antes se perdía lo que habías jugado. Tampoco deja ya archivos vacíos si se va la luz segundos después.
- **Copias automáticas.** Si un mundo está en un disco desconectado, ya no se borran las últimas copias que lo tienen. Si una copia automática falla, un aviso dice en qué instancia y por qué.
- **Dobles clics.** Un doble clic en la papelera o en «Eliminar» podía borrar para siempre una instancia o una copia antes de que leyeras la pregunta. Ahora el segundo clic no cuenta.
- **Borrar un mundo.** Si la lista cambiaba con la pregunta abierta, podías borrar el mundo de al lado. Ahora la pregunta se cierra.
- **Papelera.** Una instancia vuelve entera: si algo falla al borrarla o recuperarla, no queda a medias. Si Shard se cerró mientras la recuperaba, sus copias vuelven a su sitio al abrirlo.
- **Mundos compartidos.** Si dos instancias comparten mundos con un enlace y juegas en una, la otra ya no los copia a medias, ni los cambia o borra.
- **Un mundo que faltaba.** Si el juego se cortó al guardar y solo quedó `level.dat_old`, el mundo sale en la lista.

### Abrir el juego e instalar

- **Shard ya no se cierra en Explorar.** Bajar mucho en la lista lo cerraba de golpe. Si vuelve a cerrarse por un error, deja la razón en `logs/launcher-crash.log`, dentro de la carpeta de datos, y no la envía a nadie.
- **Java.** Shard lo pide primero a Azul, luego a Amazon Corretto y de último a Adoptium. El Java que ya tienes se queda. Además, elige mejor entre los Java del equipo: deja para el final los de 32 bits y, hasta Minecraft 1.12.2, los que no pueden abrir ventanas.
- **Forge y NeoForge.** Si se pierde un archivo de la instalación, Shard lo repone. Antes el juego no volvía a abrir. Forge para Minecraft 1.6.4 ya se instala.
- **Sin internet.** Un juego ya instalado abre tras un solo intento de conexión. Antes esperaba entre 8 segundos y 2 minutos.
- **Minecraft 1.12.2 o anterior en Mac.** La ventana ya responde al ratón y al teclado.
- **Mover la carpeta de datos.** Las instancias a las que el Doctor les había cambiado el Java vuelven a abrir.

### Mods y modpacks

- **Actualizar no rompe lo que funcionaba.** Si la versión nueva de un mod necesita otra librería, Shard la trae, y ya no pone una segunda copia de la que añadiste a mano. Actualizar un paquete de recursos o un shader no instala mods.
- **Lo que hagas mientras tanto se respeta.** Si desactivas o quitas un mod mientras se actualiza, se queda así. Si restauras una copia durante «Actualizar todo», la actualización se detiene.
- **Avisos antes de jugar.** Al instalar o actualizar, Shard avisa si falta otro mod, si dos no son compatibles o si hace falta un loader más nuevo.
- **Paquetes de recursos y shaders.** El que tienes puesto sigue puesto al actualizarlo, y el shader conserva sus opciones.
- **Datapacks.** Los de Modrinth se instalan en el mundo que elijas, también en un segundo mundo.
- **NeoForge 1.20.1** encuentra también los mods hechos para Forge, que funcionan en esa versión.
- **Modpacks.** Se instalan los que repiten un archivo en su lista o escriben las rutas con `\`. Si una dirección de descarga falla, Shard prueba las otras del modpack.

### Bedrock y Horizon

- **Mapas de Bedrock.** Se instalan todos los mundos del archivo. Antes, con algunos mapas, Shard decía «instalado» y el mundo no estaba.
- **BedrockOnLinux.** Si lo instalas desde Shard, el primer «Jugar» descarga Minecraft y te ofrece iniciar sesión si hace falta. Ninguna instancia de Bedrock pide ya una cuenta de Java.
- **Packs de Bedrock.** Con varias cuentas, actualizar o quitar un pack cambia los mundos de todas. No se tocan con el juego abierto.
- **Horizon.** «Cambiar versión» convertía la instancia en una Vanilla. Ahora no sale. Si hay una build más nueva, el menú ofrece «Actualizar loader»: hace una copia y cambia la build con su Minecraft.
- **Copias de Bedrock.** El CLI ya no las hace, porque salían sin los mundos. Shard todavía no sabe copiar mundos de Bedrock.

### Cuentas

- Si cambias tu nombre de Minecraft, el juego abre con el nuevo.
- El inicio de sesión espera los 15 minutos que dura el código, no 5.
- Una cuenta que quitas ya no vuelve a la lista.
- En Linux, si no hay un llavero donde guardar la sesión, Shard lo dice antes de que inicies sesión.

### Servidores y amigos

- **Entrar.** «Entrar» funciona con direcciones IPv6 y con más servidores que usan un dominio sin puerto. Si falla, dice por qué, y «Reintentar» vuelve al mismo servidor o mundo.
- **Estado.** Un servidor que se encendió después deja de salir como «No responde» cuando vuelves a la ventana.
- **Amigos.** «Listo» ya no aparece si Fabric API falta, está desactivada o es de otra versión. Shard reconoce el e4mc que añadiste a mano, y el link cambia si abres el mundo otra vez.
- **Tu propio servidor.** Actualizar sus mods ya no lo deja sin mods ni con unos que no le sirven. Si ya funcionó una vez, un servidor de Fabric arranca sin internet.

### Doctor

- **Menos acusaciones falsas.** Si el juego abrió un mundo y cerró bien, no dice que un mod impide abrirlo. En 100 modpacks populares que no se usaron para hacer estos arreglos, acusó a un mod en 16 que funcionaban; antes, en 25.
- **Acierta más.** En 327 cierres reales que solo se midieron al final, da la causa correcta en 70 de cada 100; antes, en 57. Se equivoca en 17 de cada 100; antes, en 20.
- **Juego congelado.** Si pulsas «Parar» con un mundo abierto, sale «¿Se congeló?» durante 30 segundos. Púlsalo si fue así, y el Doctor lo tendrá en cuenta. Si el juego no responde y Shard tiene que cerrarlo, lo sabe solo.
- **Causas nuevas.** Conoce más librerías que faltan en mods viejos, dice qué dos archivos son el mismo mod en Forge antiguo y reconoce cuándo hace falta un Forge más nuevo.

### Ventana y diálogos

- **Datos al día.** La ventana muestra lo que cambias desde el comando `shard`, un agente u otro Shard. Guardar los ajustes de una instancia ya no borra los argumentos de Java añadidos desde fuera.
- **Ajustes dañados.** Si `settings.json` está dañado, Shard abre con los ajustes de siempre y lo dice. Antes no abría.
- **Teclado y lector de pantalla.** Se llega a las versiones, los menús y las capturas con el teclado, y el lector de pantalla lee nombres y opciones que faltaban.
- **Menús y capturas.** Los menús ya no se salen de la ventana, y las capturas se ven grandes.
- **Registros.** Puedes subir a leer sin que la lista vuelva al final.
- **Windows.** Shard ya no abre una consola negra. El instalador actualiza Shard en la carpeta donde está, sin dejar dos.
- **Mac.** Si Shard está en segundo plano, su icono del Dock vuelve a abrir la ventana.
- **CLI y agentes.** Muchos comandos que decían que todo había salido bien ahora dicen qué falló.

## Fallo conocido

- **En Windows en inglés, Shard arranca en español la primera vez.** Elige «English» en esa primera pantalla. La 0.2.1-beta.1 hace lo mismo.

## Qué falta por probar

La ventana se probó en Linux y en un Windows sin tarjeta gráfica, y en los dos se jugó Minecraft 1.21.1. En Linux, pasar de la 0.2.1-beta.1 a esta versión no perdió nada. No se ha probado:

- La ventana en macOS. Ahí solo pasaron pruebas automáticas.
- Una cuenta de Microsoft real: iniciar sesión, cambiar la skin y entrar a un servidor.
- Jugar en Bedrock o en Horizon.
- Jugar con un amigo de verdad por e4mc.
- Windows con una tarjeta gráfica real. Tampoco, en la ventana de Windows, la papelera, parar un juego congelado ni actualizar contenido.
- Actualizar desde la propia app. En la prueba de Linux se abrió cada paquete a mano.
- Buscar en CurseForge desde una instancia de Quilt con el servicio real.
- Un apagón real, un disco desconectado de verdad o un lector de pantalla real.

Si algo de esto te falla, abre un issue.

## Qué falta todavía

- Restaurar varias veces seguidas puede borrar copias automáticas viejas, porque la copia que se hace antes de restaurar cuenta para el límite.
- Si un juego sano tarda más de 60 segundos en guardar tras «Parar», Shard lo cierra y el Doctor dice que no respondía.
- Al cambiar la build de Horizon, Shard no avisa si un mod instalado no tiene versión para ella.
- Si ya usabas «Abrir al iniciar sesión» con otra carpeta de datos, apágalo y vuelve a encenderlo para que abra esa carpeta.
- Lo que quedó pendiente en la [0.2.1-beta.1](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.1) y no sale aquí no se ha vuelto a revisar.

Si tienes la 0.1.5 o una posterior, puedes recibir esta versión desde Shard: elige Beta en **Ajustes → Acerca de → Canal de actualizaciones**.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.1-beta.2-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Shard aún no tiene firma oficial: si Windows muestra un aviso, pulsa **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La primera vez, intenta abrirlo y luego pulsa **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. En macOS 14 o anterior, haz clic derecho en Shard y elige **Abrir**.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** It fixes bugs that could delete worlds, backups or instances, and others that closed Shard or kept the game from opening.

## What changes

### Worlds, backups and trash

- **Restoring a backup.** If you play while it is being restored, the restore stops and touches nothing. Before, what you had played was lost. It also no longer leaves empty files if the power goes out seconds later.
- **Automatic backups.** If a world is on a disk that isn't connected, the last backups that have it are no longer deleted. If an automatic backup fails, a notice says for which instance and why.
- **Double clicks.** A double click in the trash or on "Delete" could delete an instance or a backup for good before you read the question. Now the second click doesn't count.
- **Deleting a world.** If the list changed with the question open, you could delete the world next to it. Now the question closes.
- **Trash.** An instance comes back whole: if something fails while deleting or recovering it, it isn't left half done. If Shard closed while recovering it, its backups go back to their place when you open it.
- **Shared worlds.** If two instances share worlds through a link and you play in one, the other no longer copies them half saved, or changes or deletes them.
- **A world that was missing.** If the game was cut while saving and only `level.dat_old` was left, the world is in the list.

### Opening the game and installing

- **Shard no longer closes in Explore.** Scrolling far down the list closed it at once. If an error closes it again, it leaves the reason in `logs/launcher-crash.log`, inside the data folder, and sends it to nobody.
- **Java.** Shard asks Azul first, then Amazon Corretto, and Adoptium last. The Java you already have stays. It also chooses better among the ones on the computer: 32-bit ones come last and so do, up to Minecraft 1.12.2, the ones that can't open windows.
- **Forge and NeoForge.** If a file of the install is lost, Shard puts it back. Before, the game never opened again. Forge for Minecraft 1.6.4 now installs.
- **Without internet.** A game that is already installed opens after a single connection attempt. Before, it waited from 8 seconds to 2 minutes.
- **Minecraft 1.12.2 or older on Mac.** The window now answers to the mouse and keyboard.
- **Moving the data folder.** Instances whose Java the Doctor had changed open again.

### Mods and modpacks

- **Updating doesn't break what worked.** If the new version of a mod needs another library, Shard brings it, and it no longer adds a second copy of one you added by hand. Updating a resource pack or a shader doesn't install mods.
- **What you do meanwhile is respected.** If you turn off or remove a mod while it updates, it stays that way. If you restore a backup during "Update all", the update stops.
- **Warnings before you play.** When you install or update, Shard warns you if another mod is missing, if two aren't compatible or if a newer loader is needed.
- **Resource packs and shaders.** The one you have chosen stays chosen when it updates, and the shader keeps its options.
- **Data packs.** The ones from Modrinth install in the world you choose, also in a second world.
- **NeoForge 1.20.1** also finds the mods made for Forge, which work in that version.
- **Modpacks.** The ones that repeat a file in their list or write paths with `\` now install. If one download address fails, Shard tries the others in the modpack.

### Bedrock and Horizon

- **Bedrock maps.** Every world in the file is installed. Before, with some maps, Shard said "installed" and the world wasn't there.
- **BedrockOnLinux.** If you install it from Shard, the first "Play" downloads Minecraft and offers to sign you in if needed. No Bedrock instance asks for a Java account any more.
- **Bedrock packs.** With several accounts, updating or removing a pack changes the worlds of all of them. They aren't touched while the game is open.
- **Horizon.** "Change version" turned the instance into a Vanilla one. Now it isn't there. If there is a newer build, the menu offers "Update loader": it makes a backup and changes the build together with its Minecraft.
- **Bedrock backups.** The CLI no longer makes them, because they came out without the worlds. Shard can't back up Bedrock worlds yet.

### Accounts

- If you change your Minecraft name, the game opens with the new one.
- The sign-in waits the 15 minutes the code lasts, not 5.
- An account you remove no longer comes back to the list.
- On Linux, if there is no keyring to save the session in, Shard says so before you sign in.

### Servers and friends

- **Join.** "Join" works with IPv6 addresses and with more servers that use a domain without a port. If it fails, it says why, and "Retry" goes back to the same server or world.
- **Status.** A server that was turned on later no longer stays as "Not responding" when you come back to the window.
- **Friends.** "Ready" no longer shows if Fabric API is missing, turned off or for another version. Shard recognizes the e4mc you added by hand, and the link changes if you open the world again.
- **Your own server.** Updating its mods no longer leaves it without mods or with ones that don't work there. If it has run once, a Fabric server starts without internet.

### Doctor

- **Fewer false accusations.** If the game opened a world and closed well, it doesn't say that a mod keeps it from opening. In 100 popular modpacks that weren't used to make these fixes, it accused a mod in 16 that worked; before, in 25.
- **Right more often.** In 327 real crashes that were only measured at the end, it gives the right cause in 70 out of 100; before, in 57. It is wrong in 17 out of 100; before, in 20.
- **Frozen game.** If you press "Stop" with a world open, "Did it freeze?" shows for 30 seconds. Press it if it did, and the Doctor will take it into account. If the game doesn't respond and Shard has to close it, it knows by itself.
- **New causes.** It knows more libraries that old mods are missing, says which two files are the same mod in old Forge, and recognizes when a newer Forge is needed.

### Window and dialogs

- **Up-to-date data.** The window shows what you change from the `shard` command, an agent or another Shard. Saving the settings of an instance no longer erases the Java arguments added from outside.
- **Damaged settings.** If `settings.json` is damaged, Shard opens with the default settings and says so. Before, it didn't open.
- **Keyboard and screen reader.** You can reach the versions, the menus and the screenshots with the keyboard, and the screen reader reads names and options that were missing.
- **Menus and screenshots.** Menus no longer go out of the window, and screenshots are shown large.
- **Logs.** You can scroll up to read without the list going back to the end.
- **Windows.** Shard no longer opens a black console. The installer updates Shard in the folder where it is, without leaving two.
- **Mac.** If Shard is in the background, its Dock icon opens the window again.
- **CLI and agents.** Many commands that said all had gone well now say what failed.

## Known bug

- **On Windows in English, Shard starts in Spanish the first time.** Choose "English" on that first screen. 0.2.1-beta.1 does the same.

## Not tested yet

The window was tested on Linux and on a Windows machine without a graphics card, and Minecraft 1.21.1 was played on both. On Linux, going from 0.2.1-beta.1 to this version lost nothing. Not tested:

- The window on macOS. Only automatic tests passed there.
- A real Microsoft account: signing in, changing the skin and joining a server.
- Playing Bedrock or Horizon.
- Playing with a real friend through e4mc.
- Windows with a real graphics card. Nor, in the Windows window, the trash, stopping a frozen game or updating content.
- Updating from the app itself. In the Linux test each package was opened by hand.
- Searching CurseForge from a Quilt instance with the real service.
- A real power cut, a disk that is really unplugged or a real screen reader.

If any of this fails for you, please open an issue.

## Not there yet

- Restoring several times in a row can delete old automatic backups, because the backup made before each restore counts toward the limit.
- If a healthy game takes more than 60 seconds to save after "Stop", Shard closes it and the Doctor says it wasn't responding.
- When the Horizon build changes, Shard doesn't warn you if an installed mod has no version for it.
- If you already used "Open at login" with another data folder, turn it off and on again so that it opens that folder.
- What was left pending in [0.2.1-beta.1](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.1) and isn't listed here hasn't been checked again.

If you have 0.1.5 or later, you can get this version from Shard: choose Beta in **Settings → About → Update channel**.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.1-beta.2-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. Shard doesn't have an official signature yet: if Windows shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The first time, try to open it and then press **Open Anyway** in **System Settings → Privacy & Security**. On macOS 14 or earlier, right-click Shard and choose **Open**.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
