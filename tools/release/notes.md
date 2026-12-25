**Versión de prueba.** Entra al mundo de un amigo con el código que te manda, y Shard descarga Java aunque Adoptium no responda.

## Qué trae

- **Unirme a un amigo.** En **Servidores → Unirme a un amigo**, pega lo que te mandó y Shard abre el juego en su mundo, con la versión correcta. Si no tienes esa versión, te ofrece crear la instancia. Si el mundo usa mods que añaden bloques u objetos y te faltan, te dice cuáles; los añades tú. Para entrar necesitas una cuenta de Microsoft con Minecraft comprado. En el CLI es `shard lan join <código>`.
- **Copiar invitación.** En la pestaña «Amigos», la invitación lleva también la lista de esos mods, si los hay. Para un amigo que no usa Shard está «Copiar solo la dirección».
- **Java.** Si Adoptium no responde o no tiene la versión que hace falta, Shard baja Java de Azul y, si también falla, de Amazon Corretto. El 24 de diciembre de 2026 el servicio de Adoptium está caído, así que con la 0.2.0 no puede jugar quien no tenga ya un Java que sirva. Cada descarga se comprueba con el SHA-256 que publica su sitio.
- **Java en Mac con chip Apple.** Las versiones de Minecraft que piden Java 8 o 16 (hasta la 1.17.1) solo traen archivos para Intel. Para ellas, Shard baja ahora el Java de Intel, que necesita Rosetta.
- **Doctor, menos avisos falsos.** Ya no toma por un cierre los datos del equipo que escribe Forge 1.7.10 a 1.12.2, ni lee el informe de la partida anterior si vuelves a jugar enseguida. Tampoco pide mods que ya vienen dentro de otro o que un modpack de Fabric marca como innecesarios, ni avisa por los paquetes de recursos que traen los mods.
- **Doctor, la causa correcta.** Si el Java es demasiado nuevo para el juego, lo dice en vez de culpar a un mod. Si un mod no acepta Java 16 o posterior, ya no propone justo el 16. Si a un modpack de Fabric le falta un mod, ya no instala además un Java que no hace falta. Con Sinytra Connector no acusa a los mods de Fabric que NeoForge se salta, y ya no confunde un mod con otro de nombre parecido, como Sodium y Sodium Extra.
- **Doctor, arreglos.** En Forge hasta la 1.12.2 dice qué mod falta y propone instalarlo. Si una librería se descargó a medias, pone una copia buena en su lugar y deja activado el mod que la necesita.
- **Cuenta de Microsoft en Windows.** Una sesión larga no cabía en el Administrador de credenciales. Ahora Shard la guarda en varias partes.
- **La app y el CLI a la vez.** Instalar desde los dos el mismo Forge, NeoForge, build de Horizon o modpack con link ya no hace que uno falle. Si dos Shard con la misma carpeta de datos actualizan el mismo AppImage, queda la versión más nueva.
- **Copias y papelera.** Si Shard se cierra a mitad de una restauración, la termina al volver a abrir, salvo que ya hayas abierto el juego. Duplicar una instancia espera a que acabe la copia o la restauración en curso. Borrar y recuperar una instancia funciona también si la papelera está en otro disco.
- **Tareas canceladas.** Si cancelas una descarga de contenido o de Java, una copia o una importación, la tarea ya no se queda «en curso».
- **Importar de Prism y ATLauncher.** Shard dice qué instancias dejó fuera y por qué, cuando la carpeta es un enlace o su nombre tiene caracteres que no puede leer.
- **Forge y NeoForge.** Si su sitio contesta con una página web, por ejemplo por mantenimiento, Shard sigue usando la lista de versiones que ya tenía.
- **Archivos.** Un mod con caracteres ilegibles en el nombre se puede desactivar y borrar. Desactivar un datapack que es un enlace relativo ya no rompe el enlace. El servidor propio arranca aunque su `server.properties` esté en Latin-1, una codificación antigua.

## Qué falta por probar

- Entrar a la partida de un amigo con dos cuentas compradas. En Linux el juego llegó al mundo, que rechazó la cuenta de prueba por no ser comprada. En Windows solo pasaron las pruebas automáticas, y en macOS no se ha probado.
- Abrir Minecraft con el Java de Azul o de Corretto en un Windows o un Mac reales. Sus descargas se comprobaron en Linux, y ahí el juego abrió con el Java de Azul.
- En un Mac con chip Apple sin Rosetta, Java 8 y 16 probablemente no arranquen, y el mensaje de error no dirá que falta Rosetta.
- Iniciar sesión con una cuenta de Microsoft real en Windows. El guardado se probó con textos igual de largos.
- Actualizar con dos Shard abiertos, o instalar de verdad lo mismo desde los dos a la vez.
- Un apagón real a mitad de una restauración o al mover una instancia a la papelera de otro disco. En Windows tampoco se ha probado la papelera en otro disco.

Si algo de esto te falla, abre un issue.

## Qué falta todavía

- Al entrar con una instancia recién creada, Minecraft muestra primero su pantalla de bienvenida. Pulsa «Continuar» y entra al mundo.
- Si tu amigo pierde la conexión, e4mc cierra el mundo sin avisar: Shard le sigue mostrando el link viejo. Tiene que volver a abrirlo y mandarte el nuevo.
- Si un mod dañado no lo necesita ningún otro, el Doctor solo lo desactiva: no pone una copia buena.
- Lo que faltaba en la [0.2.0](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.0) sigue pendiente.

Si tienes la 0.1.5 o la 0.2.0, puedes recibir esta versión desde Shard: elige Beta en **Ajustes → Acerca de → Canal de actualizaciones**.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.1-beta.1-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Shard aún no tiene firma oficial: si Windows muestra un aviso, pulsa **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La primera vez, intenta abrirlo y luego pulsa **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. En macOS 14 o anterior, haz clic derecho en Shard y elige **Abrir**.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** Join a friend's world with the code they send you, and Shard downloads Java even when Adoptium doesn't respond.

## What's new

- **Join a friend.** In **Servers → Join a friend**, paste what they sent you and Shard opens the game in their world, with the right version. If you don't have that version, it offers to create the instance. If the world uses mods that add blocks or items and you don't have them, it tells you which ones; you add them yourself. To get in you need a Microsoft account that owns Minecraft. In the CLI it is `shard lan join <code>`.
- **Copy invite.** In the "Friends" tab, the invite also carries the list of those mods, if there are any. For a friend who doesn't use Shard there is "Copy only the address".
- **Java.** If Adoptium doesn't respond or lacks the version you need, Shard downloads Java from Azul and, if that fails too, from Amazon Corretto. On 24 December 2026 Adoptium's service is down, so with 0.2.0 anyone who doesn't already have a suitable Java can't play. Each download is checked against the SHA-256 its site publishes.
- **Java on Macs with an Apple chip.** The Minecraft versions that ask for Java 8 or 16 (up to 1.17.1) only bring files for Intel. For those, Shard now downloads the Intel Java, which needs Rosetta.
- **Doctor, fewer false alarms.** It no longer takes the computer details that Forge 1.7.10 to 1.12.2 writes for a crash, or reads the report of the previous game if you play again right away. It also stops asking for mods that already come inside another one or that a Fabric modpack marks as not needed, and stops warning about the resource packs that mods bring.
- **Doctor, the right cause.** If the Java is too new for the game, it says so instead of blaming a mod. If a mod doesn't accept Java 16 or later, it no longer suggests exactly 16. If a Fabric modpack is missing a mod, it no longer also installs a Java that isn't needed. With Sinytra Connector it doesn't accuse the Fabric mods that NeoForge skips, and it no longer mistakes a mod for another with a similar name, such as Sodium and Sodium Extra.
- **Doctor, fixes.** On Forge up to 1.12.2 it says which mod is missing and suggests installing it. If a library was only half downloaded, it puts a good copy in its place and leaves the mod that needs it turned on.
- **Microsoft account on Windows.** A long session didn't fit in the Credential Manager. Shard now saves it in several parts.
- **The app and the CLI at once.** Installing the same Forge, NeoForge, Horizon build or modpack from a link in both no longer makes one of them fail. If two Shards with the same data folder update the same AppImage, the newer version stays.
- **Backups and trash.** If Shard closes halfway through a restore, it finishes it when you open it again, unless you have already opened the game. Duplicating an instance waits for the backup or restore in progress. Deleting and recovering an instance also works when the trash is on another disk.
- **Cancelled tasks.** If you cancel a content or Java download, a backup or an import, the task no longer stays "in progress".
- **Importing from Prism and ATLauncher.** Shard says which instances it left out and why, when the folder is a link or its name has characters it can't read.
- **Forge and NeoForge.** If their site answers with a web page, for example during maintenance, Shard keeps using the version list it already had.
- **Files.** A mod with unreadable characters in its name can be turned off and deleted. Turning off a datapack that is a relative link no longer breaks the link. Your own server starts even if its `server.properties` is in Latin-1, an old encoding.

## Not tested yet

- Getting into a friend's game with two accounts that own Minecraft. On Linux the game reached the world, which rejected the test account because it doesn't own the game. On Windows only the automatic tests passed, and macOS hasn't been tested.
- Opening Minecraft with the Java from Azul or Corretto on a real Windows PC or Mac. Their downloads were checked on Linux, and there the game opened with the Java from Azul.
- On a Mac with an Apple chip and no Rosetta, Java 8 and 16 will probably not start, and the error won't say that Rosetta is missing.
- Signing in with a real Microsoft account on Windows. Saving was tested with texts just as long.
- Updating with two Shards open, or really installing the same thing from both at once.
- A real power cut halfway through a restore, or while an instance moves to a trash on another disk. The trash on another disk hasn't been tested on Windows either.

If any of this fails for you, please open an issue.

## Not there yet

- When you join with an instance that was just created, Minecraft shows its welcome screen first. Press "Continue" and it joins the world.
- If your friend's connection drops, e4mc closes the world without a warning: Shard keeps showing them the old link. They have to open it again and send you the new one.
- If no other mod needs a damaged mod, the Doctor only turns it off: it doesn't put a good copy in its place.
- What was missing in [0.2.0](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.0) is still pending.

If you have 0.1.5 or 0.2.0, you can get this version from Shard: choose Beta in **Settings → About → Update channel**.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.1-beta.1-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. Shard doesn't have an official signature yet: if Windows shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The first time, try to open it and then press **Open Anyway** in **System Settings → Privacy & Security**. On macOS 14 or earlier, right-click Shard and choose **Open**.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
