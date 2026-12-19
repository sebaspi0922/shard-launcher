**Versión de prueba.** Java, Bedrock y Horizon en la misma Biblioteca: eliges la edición al crear la instancia y Shard abre cada una con su motor.

## Qué trae

- **Bedrock.** Instancias de Minecraft Bedrock. En Windows se abren con el juego de la Microsoft Store; si no lo tienes, Shard abre su página en la Store. En Linux, con BedrockOnLinux, y en macOS, con Blockintosh: Shard los instala y comprueba la descarga. En Linux y macOS también abre la versión de Android si ya tienes mcpelauncher, con un aviso porque suele ir atrasada. Shard no guarda tu cuenta de Xbox ni de Google: el inicio de sesión lo hace el motor.
- **Horizon.** Instancias del cliente de Minecraft 26.3 escrito en Rust. Shard instala la build nightly oficial y comprueba su firma.
- **Biblioteca.** Cada instancia muestra su edición y, en Bedrock, el motor que la abre. Si tienes instancias de más de una edición, aparecen filtros (Todas, Java, Bedrock, Horizon) y Shard recuerda el último.
- **Nueva instancia.** Primero eliges la edición y después solo ves sus opciones. En Bedrock, Shard elige el motor que sirve en tu sistema y te dice si falta instalarlo; «Cambiar motor» muestra los demás.
- **CLI y MCP.** `--edition` en `instance create`, `instance list` y `launch`, y `shard engines status|install` para los motores de Bedrock y Horizon.
- Además, más de cien arreglos y mejoras de velocidad desde la 0.1.4.

## Qué falta todavía

- Instalar add-ons, texturas y mundos de Bedrock desde Shard.
- Instalar mods de Horizon desde su catálogo.
- En Windows, Bedrock abre la versión que tengas de la Store: Shard no elige otra. La versión de Android (mcpelauncher) no está en Windows.
- Jugar con amigos (invitación en un clic y servidor propio).
- Blockintosh en macOS está menos probado que el resto. Si algo falla, abre un issue.

Esta beta no aparece en el aviso de actualización de la 0.1.4. Si la instalas, Shard te avisará cuando salga la 0.2.0.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.0-beta.1-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app no tiene firma Developer ID ni notarización. Haz clic derecho en Shard y elige **Abrir**; si se bloquea, habilita solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y vuelve a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** Java, Bedrock and Horizon in one Library: you pick the edition when you create an instance, and Shard opens each one with its own engine.

## What's new

- **Bedrock.** Minecraft Bedrock instances. On Windows they open with the Microsoft Store game; if it isn't installed, Shard opens its Store page. On Linux they use BedrockOnLinux and on macOS Blockintosh, which Shard installs and verifies. On Linux and macOS it can also open the Android version if you already have mcpelauncher, with a warning because it usually lags behind. Shard doesn't store your Xbox or Google account: the engine handles sign-in.
- **Horizon.** Instances of the Minecraft 26.3 client written in Rust. Shard installs the official nightly build and checks its signature.
- **Library.** Each instance shows its edition and, for Bedrock, the engine that opens it. If you have instances of more than one edition, filters appear (All, Java, Bedrock, Horizon) and Shard remembers the last one.
- **New instance.** You choose the edition first and then only see its options. For Bedrock, Shard picks the engine that works on your system and tells you if it still needs installing; "Change engine" shows the others.
- **CLI and MCP.** `--edition` on `instance create`, `instance list` and `launch`, and `shard engines status|install` for the Bedrock and Horizon engines.
- Plus more than a hundred fixes and speedups since 0.1.4.

## Not there yet

- Installing Bedrock add-ons, texture packs and worlds from Shard.
- Installing Horizon mods from its catalog.
- On Windows, Bedrock opens whatever version you have from the Store: Shard doesn't pick another one. The Android version (mcpelauncher) isn't available on Windows.
- Playing with friends (one-click invite and your own server).
- Blockintosh on macOS has had less testing than the rest. If something breaks, please open an issue.

0.1.4 won't offer this beta as an update. If you install it, Shard will tell you when 0.2.0 is out.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.0-beta.1-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. If SmartScreen shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The app has no Developer ID signature or notarization. Right-click Shard and choose **Open**; if it's blocked, allow just this copy with `xattr -dr com.apple.quarantine /Applications/Shard.app` and open it again.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
