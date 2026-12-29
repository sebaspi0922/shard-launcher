**Versión de prueba.** Trae tus instancias de CurseForge y de Modrinth App, mira tus mundos en 3D y usa Shard en seis idiomas más.

## Qué trae

- **Importar de CurseForge y de Modrinth App.** Con «Importar», en Instancias o la primera vez que abres Shard. Las instancias vienen con sus mundos, sus mods, su memoria y sus argumentos de Java, y los originales no se tocan. No hace falta clave de CurseForge.
- **Pasar una instancia a un Minecraft nuevo con sus mods.** «Actualizar a la nueva versión» mueve juntos el modpack y tus mods. Primero te dice qué pasa con cada uno, y antes de cambiar nada hace una copia. Los mods sin versión nueva se quedan apagados.
- **Ver en 3D.** En la pestaña Mundos de una instancia de Java, «Ver en 3D» abre tu mundo en el navegador, desde donde lo dejaste. No se sube nada y el mundo no cambia.
- **Seis idiomas más.** Alemán, francés, italiano, polaco, portugués de Brasil y ruso, en Ajustes o en la primera pantalla.
- **Windows.** Salir de Shard con un juego abierto ya no congela la ventana, y el juego sigue abierto.
- **Más ligero.** En Linux abre más rápido y usa menos memoria que la 0.2.0.
- **Agentes de IA.** Pueden abrir el juego con otra de tus cuentas guardadas, sin cambiar la que tienes elegida.

## Qué falta por probar

- **Los idiomas.** Ningún hablante nativo los ha leído. Si una frase suena rara, dínoslo.
- **Ver en 3D.** Se probó en Linux con Chromium. Falta en Firefox, en Safari y en un Windows o un Mac de verdad.
- **Importar de CurseForge y Modrinth App.** Se probó con carpetas de ejemplo, no con las apps instaladas.
- **Actualizar una instancia.** Se probó en Linux con un modpack de Fabric. Falta jugar en Windows y Mac, y con Forge, NeoForge, Quilt o un modpack de CurseForge.

## Límites de «Ver en 3D»

- Solo muestra el mundo normal, no el Nether ni el End, y desde Minecraft 1.13.
- Los bloques de mods salen grises.

Si algo te falla, abre un issue.

Si tienes la 0.1.5 o una posterior, puedes recibir esta versión desde Shard: elige Beta en **Ajustes → Acerca de → Canal de actualizaciones**.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.2-beta.1-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`. Si ya tienes el AppImage de una versión anterior, Shard se actualiza solo desde el aviso.
- **Debian 12, Ubuntu 22.04 o posteriores**. Descarga el `.deb` y, en esa carpeta, ejecuta `sudo apt install ./Shard-0.2.2-beta.1-linux-x86_64.deb`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Shard aún no tiene firma oficial: si Windows muestra un aviso, pulsa **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La primera vez, intenta abrirlo y luego pulsa **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. En macOS 14 o anterior, haz clic derecho en Shard y elige **Abrir**.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** Bring your instances from CurseForge and Modrinth App, see your worlds in 3D and use Shard in six more languages.

## What's new

- **Import from CurseForge and Modrinth App.** With "Import", in Instances or the first time you open Shard. The instances come with their worlds, mods, memory and Java arguments, and the originals stay as they are. You don't need a CurseForge key.
- **Move an instance to a new Minecraft with its mods.** "Upgrade to the new version" moves the modpack and your mods together. It first tells you what happens to each one, and makes a backup before changing anything. Mods without a new version are left turned off.
- **View in 3D.** In the Worlds tab of a Java instance, "View in 3D" opens your world in the browser, from where you left off. Nothing is uploaded and the world doesn't change.
- **Six more languages.** German, French, Italian, Polish, Brazilian Portuguese and Russian, in Settings or on the first screen.
- **Windows.** Quitting Shard with a game open no longer freezes the window, and the game stays open.
- **Lighter.** On Linux it opens faster and uses less memory than 0.2.0.
- **AI agents.** They can open the game with another of your saved accounts, without changing the one you have selected.

## Not tested yet

- **The languages.** No native speaker has read them. If a sentence sounds odd, tell us.
- **View in 3D.** It was tested on Linux with Chromium. Firefox, Safari and a real Windows or Mac are missing.
- **Importing from CurseForge and Modrinth App.** It was tested with sample folders, not with the apps installed.
- **Upgrading an instance.** It was tested on Linux with a Fabric modpack. Playing on Windows and Mac is missing, and so are Forge, NeoForge, Quilt and CurseForge modpacks.

## Limits of "View in 3D"

- It only shows the overworld, not the Nether or the End, and only from Minecraft 1.13.
- Blocks from mods come out gray.

If something fails for you, please open an issue.

If you have 0.1.5 or later, you can get this version from Shard: choose Beta in **Settings → About → Update channel**.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.2-beta.1-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`. If you already have the AppImage of an earlier version, Shard updates itself from the notice.
- **Debian 12, Ubuntu 22.04 or later**. Download the `.deb` and, in that folder, run `sudo apt install ./Shard-0.2.2-beta.1-linux-x86_64.deb`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. Shard doesn't have an official signature yet: if Windows shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The first time, try to open it and then press **Open Anyway** in **System Settings → Privacy & Security**. On macOS 14 or earlier, right-click Shard and choose **Open**.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
