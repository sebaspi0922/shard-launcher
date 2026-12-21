**Versión de prueba.** Canal Beta en Ajustes, contenido para Bedrock y Horizon, y jugar con amigos con un link.

## Qué trae

- **Canal de actualizaciones.** En **Ajustes → Acerca de → Canal de actualizaciones** eliges Estable o Beta. En Beta, Shard te avisa de las próximas versiones de prueba; si vuelves a Estable, sigues en la que tienes hasta que salga una estable más nueva. En el CLI: `shard settings set update-channel beta` o `shard update --channel beta`.
- **Contenido de Bedrock.** Instala add-ons, texturas y mundos desde un archivo (`.mcpack`, `.mcaddon`, `.mcworld`…) o búscalos en CurseForge. En Windows, Shard distingue Minecraft de Minecraft Preview y avisa si la instalación está rota.
- **Contenido de Horizon.** Busca e instala mods, shaders y texturas del registro de Horizon.
- **Jugar con amigos.** Las instancias Java tienen una pestaña «Amigos»: Shard instala e4mc y, cuando abres tu mundo en LAN, copia el link de invitación. No hay que abrir puertos.
- **Servidor propio (experimental).** Desde el CLI y el MCP, `shard host` crea y enciende un servidor Java (Vanilla o Fabric) con los mods y un mundo de tu instancia. Todavía no está en la interfaz.
- **Importar.** Shard encuentra Prism, PolyMC y el launcher oficial también si los instalaste con Flatpak, y sigue la carpeta de juego que tenga cada perfil o instancia.
- **CLI y MCP.** El MCP hace todo lo que hace el CLI fuera del juego, y trae tres skills cortas.
- **Aspecto.** Fondo más tranquilo, textos revisados y el botón Jugar sin brillo.
- Además, decenas de arreglos desde la 0.2.0-beta.1.

## Qué falta todavía

- En Windows, Bedrock abre la versión que tengas de la Store: Shard no elige otra. La versión de Android (mcpelauncher) no está en Windows.
- El servidor propio solo está en el CLI y el MCP, y puede cambiar.
- Blockintosh en macOS está menos probado que el resto. Si algo falla, abre un issue.

La 0.2.0-beta.1 no tiene el canal Beta, así que no te ofrece esta versión: instálala a mano. Desde la 0.1.5, elige Beta en Ajustes y Shard te la ofrece.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.0-beta.2-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app no tiene firma Developer ID ni notarización. Haz clic derecho en Shard y elige **Abrir**; si se bloquea, habilita solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y vuelve a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** A Beta channel in Settings, content for Bedrock and Horizon, and playing with friends through a link.

## What's new

- **Update channel.** In **Settings → About → Update channel** you choose Stable or Beta. On Beta, Shard tells you about the next test versions; if you go back to Stable, you keep the version you have until a newer stable one is out. From the CLI: `shard settings set update-channel beta` or `shard update --channel beta`.
- **Bedrock content.** Install add-ons, texture packs and worlds from a file (`.mcpack`, `.mcaddon`, `.mcworld`…) or find them on CurseForge. On Windows, Shard tells Minecraft and Minecraft Preview apart and warns you if the install is broken.
- **Horizon content.** Find and install mods, shaders and texture packs from the Horizon registry.
- **Play with friends.** Java instances have a "Friends" tab: Shard installs e4mc and, when you open your world to LAN, copies the invite link. No ports to open.
- **Your own server (experimental).** From the CLI and the MCP, `shard host` creates and starts a Java server (Vanilla or Fabric) with your instance's mods and one of its worlds. It isn't in the app yet.
- **Import.** Shard finds Prism, PolyMC and the official launcher when you installed them with Flatpak too, and follows the game folder each profile or instance sets.
- **CLI and MCP.** The MCP does everything the CLI does outside the game, and ships three short skills.
- **Look.** A quieter background, reviewed texts and a Play button without the glow.
- Plus dozens of fixes since 0.2.0-beta.1.

## Not there yet

- On Windows, Bedrock opens whatever version you have from the Store: Shard doesn't pick another one. The Android version (mcpelauncher) isn't available on Windows.
- Your own server is only in the CLI and the MCP, and may change.
- Blockintosh on macOS has had less testing than the rest. If something breaks, please open an issue.

0.2.0-beta.1 has no Beta channel, so it won't offer this version: install it by hand. From 0.1.5 on, choose Beta in Settings and Shard offers it.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.0-beta.2-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. If SmartScreen shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The app has no Developer ID signature or notarization. Right-click Shard and choose **Open**; if it's blocked, allow just this copy with `xattr -dr com.apple.quarantine /Applications/Shard.app` and open it again.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
