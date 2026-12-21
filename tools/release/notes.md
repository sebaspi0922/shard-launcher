**Nuevo:** canal de actualizaciones Beta en Ajustes.

En **Ajustes → Acerca de → Canal de actualizaciones** eliges **Estable** (como hasta ahora) o **Beta**, que también ofrece las versiones de prueba, como la 0.2.0-beta.2. Si vuelves a Estable, sigues en la versión que tienes hasta que salga una estable más nueva: Shard nunca te ofrece una versión anterior. En el CLI: `shard settings set update-channel beta` o, para una sola consulta, `shard update --channel beta`.

No hay más cambios respecto a la 0.1.4.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.1.5-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`. Si ya tienes el AppImage de una versión anterior, Shard se actualiza solo desde el aviso.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app no tiene firma Developer ID ni notarización. Haz clic derecho en Shard y elige **Abrir**; si se bloquea, habilita solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y vuelve a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).

---

**New:** Beta update channel in Settings.

In **Settings → About → Update channel** you choose **Stable** (as before) or **Beta**, which also offers test versions such as 0.2.0-beta.2. If you go back to Stable, you keep the version you have until a newer stable one is out: Shard never offers you an older version. From the CLI: `shard settings set update-channel beta` or, for a single check, `shard update --channel beta`.

Nothing else changes from 0.1.4.

## Downloads

- **Linux x86_64**. Download the AppImage and make it executable with `chmod +x Shard-0.1.5-linux-x86_64.AppImage`. You can also extract the `.tar.gz` and run `shard-ui`. If you already have the AppImage of an earlier version, Shard updates itself from the notice.
- **Windows x86_64**. Download the installer, or extract the ZIP and run `shard-ui.exe`. If SmartScreen shows a warning, choose **More info → Run anyway**.
- **macOS Intel and Apple Silicon**. Open the DMG and drag Shard to Applications. The app has no Developer ID signature or notarization. Right-click Shard and choose **Open**; if it's blocked, allow just this copy with `xattr -dr com.apple.quarantine /Applications/Shard.app` and open it again.

Packages are built on GitHub Actions. You can check them against `SHA256SUMS.txt`, and each package has its minisign signature (`.minisig`, key in `tools/release/minisign.pub`).
