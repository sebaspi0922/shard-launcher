**Versión de prueba.** Trae tus instancias de Prism, PolyMC, MultiMC y ATLauncher desde la ventana, sin abrir la terminal.

## Qué cambia

- **Importar de otro launcher.** Pulsa «Importar» en Instancias y elige qué traer: vienen con sus mundos, sus mods, su memoria y sus argumentos de Java. Los originales no se tocan. Si Shard no encuentra el launcher, elige su carpeta. Si una instancia no se puede copiar, entran las demás y debajo de esa dice por qué.
- **Primera pantalla nueva.** Al abrir Shard por primera vez, el idioma, la importación y la cuenta salen en una página, con los botones siempre en el mismo sitio. También busca Prism, PolyMC, MultiMC y ATLauncher.
- **Debian y Ubuntu.** Hay un `.deb`, que pone Shard en el menú y el comando `shard` en la terminal. Cuando salga otra versión, Shard te da el comando para instalarla.
- **Mac.** La ventana tiene los botones de macOS, y el verde la pone en pantalla completa.
- **Argumentos de Java con comillas.** Los que llevan un espacio entre comillas llegan enteros al importar de Prism. Antes se partían en dos.
- **Doctor.** Ya no toma por vacío un mod que el juego sí carga, por un comentario raro dentro de su `.jar`.

## Fallo conocido

- **En Windows en inglés, Shard arranca en español la primera vez.** Elige «English» en esa primera pantalla.

## Qué falta por probar

La importación se probó en Linux con instancias reales de Prism, PolyMC y MultiMC y con dos públicas de ATLauncher: llegaron con los mismos archivos, y los originales no cambiaron. No se ha probado:

- Jugar con una instancia importada.
- Importar en Windows o en macOS desde un launcher de verdad. Ahí se usaron carpetas de ejemplo.
- La ventana nueva en un Mac físico. Se probó en un Mac de GitHub.
- El `.deb` en una sesión completa de GNOME o KDE.
- Iniciar sesión con Microsoft desde la primera pantalla nueva.

Si algo te falla, abre un issue.

## Qué falta todavía

- Importar de CurseForge y de Modrinth App.
- Si instalaste ATLauncher como paquete de Linux, Shard no encuentra su carpeta sola: elígela, está en `~/.local/share/atlauncher`.
- Lo que quedó pendiente en la [0.2.1-beta.2](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.2) y no sale aquí.

Si tienes la 0.1.5 o una posterior, puedes recibir esta versión desde Shard: elige Beta en **Ajustes → Acerca de → Canal de actualizaciones**.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.1-beta.3-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Debian 12, Ubuntu 22.04 o posteriores**. Descarga el `.deb` y, en esa carpeta, ejecuta `sudo apt install ./Shard-0.2.1-beta.3-linux-x86_64.deb`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Shard aún no tiene firma oficial: si Windows muestra un aviso, pulsa **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La primera vez, intenta abrirlo y luego pulsa **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. En macOS 14 o anterior, haz clic derecho en Shard y elige **Abrir**.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** Bring your instances from Prism, PolyMC, MultiMC and ATLauncher from the window, without opening a terminal.

## What changes

- **Import from another launcher.** Press "Import" in Instances and choose what to bring: they come with their worlds, mods, memory and Java arguments. The originals stay as they are. If Shard doesn't find the launcher, choose its folder. If one instance can't be copied, the others come in and the reason is under that one.
- **New first screen.** When you open Shard for the first time, the language, the import and the account are on one page, with the buttons always in the same place. It also looks for Prism, PolyMC, MultiMC and ATLauncher.
- **Debian and Ubuntu.** There is a `.deb`, which puts Shard in the menu and the `shard` command in the terminal. When there is a new version, Shard gives you the command that installs it.
- **Mac.** The window has the macOS buttons, and the green one makes it fullscreen.
- **Java arguments with quotes.** The ones with a space inside quotes come whole when you import from Prism. Before, they were split in two.
- **Doctor.** It no longer takes for empty a mod that the game does load, because of an odd comment inside its `.jar`.

## Known bug

- **On Windows in English, Shard starts in Spanish the first time.** Choose "English" on that first screen.

## Not tested yet

Importing was tested on Linux with real instances from Prism, PolyMC and MultiMC and two public ones from ATLauncher: they arrived with the same files, and the originals didn't change. Not tested:

- Playing an imported instance.
- Importing on Windows or macOS from a real launcher. Sample folders were used there.
- The new window on a physical Mac. It was tested on a Mac of GitHub.
- The `.deb` in a full GNOME or KDE session.
- Signing in with Microsoft from the new first screen.

If any of this fails for you, please open an issue.

## Not there yet

- Importing from CurseForge and Modrinth App.
- If you installed ATLauncher as a Linux package, Shard doesn't find its folder by itself: choose it, it is in `~/.local/share/atlauncher`.
- What was left pending in [0.2.1-beta.2](https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.2.1-beta.2) and isn't listed here.

If you have 0.1.5 or later, you can get this version from Shard: choose Beta in **Settings → About → Update channel**.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.1-beta.3-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Debian 12, Ubuntu 22.04 or later**. Download the `.deb` and, in that folder, run `sudo apt install ./Shard-0.2.1-beta.3-linux-x86_64.deb`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. Shard doesn't have an official signature yet: if Windows shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The first time, try to open it and then press **Open Anyway** in **System Settings → Privacy & Security**. On macOS 14 or earlier, right-click Shard and choose **Open**.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
