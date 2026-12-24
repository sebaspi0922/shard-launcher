**Versión de prueba.** La pestaña «Amigos» ya muestra el enlace para que entren a tu mundo.

## Qué trae

- **Amigos, el enlace.** Al abrir tu mundo a LAN con e4mc, el enlace aparece en la pestaña «Amigos» y en `shard lan link`, con Fabric, Quilt, Forge y NeoForge. Antes no salía nunca, aunque e4mc ya lo hubiera creado.
- **Amigos, al dejar de compartir.** El enlace se quita después de `/e4mc stop` también con el juego en otro idioma. Antes Shard solo entendía la respuesta en inglés.
- **Amigos, errores de e4mc.** Si falla solo la conexión directa, el enlace sigue a la vista, porque todavía sirve.

En Minecraft 26.3, abrir a LAN está en **Esc → Opciones del mundo**.

## Qué falta todavía

- El enlace de «Amigos» se probó con juegos reales solo en Linux. Si no aparece en Windows o macOS, abre un issue.
- En Windows, con Minecraft 1.20.4 o anterior y el juego en español o francés, el enlace puede seguir a la vista después de `/e4mc stop`, hasta que salgas del mundo.
- Bedrock y Horizon en Windows son de lo más nuevo: si algo falla, abre un issue.
- En Windows, Bedrock abre la versión que tengas de la Store: Shard no elige otra. La versión de Android (mcpelauncher) no está en Windows.
- El servidor propio solo está en el CLI y el MCP, y puede cambiar.
- La instalación de un modpack todavía no se puede cancelar.

Desde la 0.1.5 o la 0.2.0-beta.2 en adelante, elige Beta en **Ajustes → Acerca de → Canal de actualizaciones** y Shard te ofrece esta versión. La 0.2.0-beta.1 no tiene el canal Beta: instálala a mano.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.0-beta.6-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Shard aún no tiene firma oficial: si Windows muestra un aviso, pulsa **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La primera vez, intenta abrirlo y luego pulsa **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. En macOS 14 o anterior, haz clic derecho en Shard y elige **Abrir**.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** The "Friends" tab now shows the link your friends need to join your world.

## What's new

- **Friends, the link.** When you open your world to LAN with e4mc, the link appears in the "Friends" tab and in `shard lan link`, with Fabric, Quilt, Forge and NeoForge. Before, it never showed up, even though e4mc had already created it.
- **Friends, when you stop sharing.** The link goes away after `/e4mc stop` with the game in other languages too. Before, Shard only understood the answer in English.
- **Friends, e4mc errors.** If only the direct connection fails, the link stays in view, because it still works.

In Minecraft 26.3, opening to LAN is under **Esc → World Options**.

## Not there yet

- The "Friends" link was tested with real games only on Linux. If it doesn't appear on Windows or macOS, please open an issue.
- On Windows, with Minecraft 1.20.4 or older and the game in Spanish or French, the link may stay in view after `/e4mc stop`, until you leave the world.
- Bedrock and Horizon on Windows are among the newest parts: if something breaks, please open an issue.
- On Windows, Bedrock opens whatever version you have from the Store: Shard doesn't pick another one. The Android version (mcpelauncher) isn't available on Windows.
- Your own server is only in the CLI and the MCP, and may change.
- A modpack install can't be cancelled yet.

From 0.1.5, or from 0.2.0-beta.2 onwards, choose Beta in **Settings → About → Update channel** and Shard offers you this version. 0.2.0-beta.1 has no Beta channel: install it by hand.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.0-beta.6-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. Shard doesn't have an official signature yet: if Windows shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The first time, try to open it and then press **Open Anyway** in **System Settings → Privacy & Security**. On macOS 14 or earlier, right-click Shard and choose **Open**.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
