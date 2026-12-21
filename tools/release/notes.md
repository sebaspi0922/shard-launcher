**Versión de prueba.** Arreglos para el Doctor, los ajustes de cada instancia y la importación.

## Qué trae

- **Importar.** Shard encuentra también la carpeta `.minecraft` de TLauncher y de SKlauncher, y la nombra en la tarjeta del primer inicio.
- **Doctor.** «Deshacer» devuelve solo los mods y los ajustes que tocó el arreglo, nunca los mundos. Si después cambiaste la versión de Minecraft o el loader, no deshace nada y te lo dice. «Reinstalar el loader» ya no lo borra mientras otra instancia abierta usa el mismo.
- **Mods enlazados.** Un mod puesto en `mods/` como enlace simbólico ya cuenta: el Doctor lo ve y Shard no lo vuelve a bajar como dependencia.
- **Ajustes de la instancia.** «Descartar» vuelve a lo que hay guardado en el disco, aunque haya cambiado mientras editabas. Lo que escribes mientras se guarda ya no se pierde.
- **Copias.** Si una copia automática vieja no se puede borrar (un zip abierto en Windows), sigue en la lista como automática y se borra con la próxima copia.
- **Teclado.** El lápiz para cambiar la imagen de fondo se alcanza con Tab.
- **Consola.** Si el juego escribe más rápido de lo que la consola alcanza a mostrar, Shard avisa que pueden faltar líneas en vez de perderlas sin decir nada.
- **Canal de actualizaciones.** Al cambiar de canal desaparece la oferta del canal anterior.
- **Archivos de Shard.** `accounts.json` e `instance.json` conservan los campos que esta versión no conoce, así que una versión más nueva y una más vieja pueden convivir sin borrarse datos.
- **CLI.** `shard instance set <id> mc <versión>` suelta también la versión del loader de Fabric y Quilt, como ya hacía con Forge y NeoForge. Los comandos de contenido imprimen nombres y versiones sin secuencias de escape de la terminal.
- **Seguridad.** Un inicio de sesión de Yggdrasil (cuentas de servidores propios) no sigue redirecciones a otro servidor. Las descargas sin tamaño conocido y las respuestas de los servicios de Minecraft tienen tope, así que un servidor roto no llena el disco ni la memoria. Si una respuesta llega cortada, Shard usa la copia que tenía guardada.
- Además, los textos de Horizon ya no nombran una versión fija de Minecraft.

## Qué falta todavía

- En Windows, Bedrock abre la versión que tengas de la Store: Shard no elige otra. La versión de Android (mcpelauncher) no está en Windows.
- El servidor propio solo está en el CLI y el MCP, y puede cambiar.
- Blockintosh en macOS está menos probado que el resto. Si algo falla, abre un issue.

Desde la 0.1.5 o la 0.2.0-beta.2, elige Beta en **Ajustes → Acerca de → Canal de actualizaciones** y Shard te ofrece esta versión. La 0.2.0-beta.1 no tiene el canal Beta: instálala a mano.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.2.0-beta.3-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app no tiene firma Developer ID ni notarización. Haz clic derecho en Shard y elige **Abrir**; si se bloquea, habilita solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y vuelve a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**Test build.** Fixes for the Doctor, each instance's settings and importing.

## What's new

- **Import.** Shard also finds the `.minecraft` folder of TLauncher and SKlauncher, and names them in the first-run card.
- **Doctor.** "Undo" puts back only the mods and settings the fix touched, never the worlds. If you changed the Minecraft version or the loader afterwards, it undoes nothing and tells you so. "Reinstall the loader" no longer deletes it while another open instance uses the same one.
- **Linked mods.** A mod placed in `mods/` as a symbolic link now counts: the Doctor sees it and Shard doesn't download it again as a dependency.
- **Instance settings.** "Discard" goes back to what is saved on disk, even if it changed while you were editing. What you type while a save is on its way is no longer lost.
- **Backups.** If an old automatic backup can't be deleted (a zip held open on Windows), it stays listed as automatic and goes with the next backup.
- **Keyboard.** The pencil that changes the background image is reachable with Tab.
- **Console.** If the game writes faster than the console can keep up with, Shard says lines may be missing instead of dropping them silently.
- **Update channel.** Switching channel clears the previous channel's offer.
- **Shard's files.** `accounts.json` and `instance.json` keep the fields this version doesn't know, so a newer and an older version can share them without deleting each other's data.
- **CLI.** `shard instance set <id> mc <version>` also drops the Fabric and Quilt loader version, as it already did for Forge and NeoForge. The content commands print names and versions without terminal escape sequences.
- **Security.** A Yggdrasil sign-in (accounts for your own servers) doesn't follow redirects to another server. Downloads without a known size and responses from the Minecraft services are capped, so a broken server can't fill the disk or the memory. If a response arrives cut short, Shard uses the copy it had saved.
- Also, Horizon's texts no longer name a fixed Minecraft version.

## Not there yet

- On Windows, Bedrock opens whatever version you have from the Store: Shard doesn't pick another one. The Android version (mcpelauncher) isn't available on Windows.
- Your own server is only in the CLI and the MCP, and may change.
- Blockintosh on macOS has had less testing than the rest. If something breaks, please open an issue.

From 0.1.5 or 0.2.0-beta.2, choose Beta in **Settings → About → Update channel** and Shard offers you this version. 0.2.0-beta.1 has no Beta channel: install it by hand.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.2.0-beta.3-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. If SmartScreen shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The app has no Developer ID signature or notarization. Right-click Shard and choose **Open**; if it's blocked, allow just this copy with `xattr -dr com.apple.quarantine /Applications/Shard.app` and open it again.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
