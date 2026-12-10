# Releases

Cómo se publica una versión y qué ve quien la descarga. La decisión de fondo está en D8 (`docs/decisiones.md`).

## Paquetes

| Plataforma | Archivo | Clave en `latest.json` | Se actualiza |
|---|---|---|---|
| Linux x86_64 | `Shard-<v>-linux-x86_64.AppImage` | `linux-x86_64-appimage` | Sola, desde el aviso |
| Linux x86_64 | `Shard-<v>-linux-x86_64.tar.gz` | `linux-x86_64-tar` | Aviso con enlace al `.tar.gz` |
| Windows x86_64 | `Shard-<v>-windows-x86_64-setup.exe` (NSIS, sin admin) | `windows-x86_64-nsis` | Aviso con enlace al instalador |
| Windows x86_64 | `Shard-<v>-windows-x86_64.zip` (portable) | `windows-x86_64-zip` | Aviso con enlace al ZIP |
| macOS universal (arm64 + x86_64) | `Shard-<v>-macos-universal.dmg` | `macos-universal-dmg` | Aviso con enlace al DMG |

Cada archivo lleva su `.minisig` y su entrada en `latest.json` con tamaño, SHA-256 y firma. La app sabe qué paquete es por dónde está el ejecutable (`Package::detect` en `core/src/update.rs`):

- Junto a `Uninstall.exe` → instalador de Windows.
- Dentro de `*.app/Contents/MacOS` → DMG de macOS.
- En una carpeta `Shard-<versión>-…` → ZIP o `.tar.gz` descomprimido.
- Si no encaja en nada (compilación propia), el aviso enlaza `https://shardlauncher.com/#descargas`.

## Publicar

1. Sube `version` en `[workspace.package]` de `Cargo.toml` y actualiza `tools/release/notes.md`.
2. Tag `v<versión>` en `main` y push. `release.yml` compila los tres sistemas, arranca cada paquete (AppImage, ZIP, instalador y DMG) contra un `latest.json` local y, en el trabajo «Publicar release», firma con el secreto `MINISIGN_KEY`, escribe `latest.json` y crea la release como **borrador y prerelease**. Así nadie la descarga ni el actualizador la ve mientras se prueba.
3. Prueba los paquetes del borrador. Para publicarla: `gh release edit v<versión> --draft=false --prerelease=false --latest`. Tiene que quedar como `Latest`: la app lee `latest.json` de `/releases/latest`, que no ve borradores ni prereleases (D8).
4. Después de publicar, el redeploy de la web.

### Probar sin publicar

`gh workflow run release.yml --ref <rama>` hace lo mismo pero no crea ninguna release: sube los paquetes (`shard-linux`, `shard-windows`, `shard-macos`) y las firmas con `latest.json` y `SHA256SUMS.txt` (`shard-release-prueba`) como artefactos del workflow. Las URL del manifiesto apuntan al tag de la versión de `Cargo.toml`, que en una prueba no existe.

## Sin firma de código

Shard no paga certificados de firma de código. minisign protege las actualizaciones (la app rechaza un archivo que no firmó la clave de releases), pero Windows y macOS no conocen esa firma y avisan al abrir la app por primera vez.

### Windows: SmartScreen

Al abrir el instalador o `shard-ui.exe` del ZIP, SmartScreen muestra «Windows protegió su PC» porque el archivo no tiene firma Authenticode ni reputación.

- Haz clic en **Más información → Ejecutar de todas formas**. Solo hace falta una vez por archivo.
- Si el navegador bloquea la descarga, elige **Conservar**.
- Con el ZIP, si Windows marca los archivos extraídos: clic derecho en el ZIP → **Propiedades → Desbloquear** antes de extraer.

Opción gratis para más adelante (paso 5d): [SignPath Foundation](https://signpath.org/) firma proyectos de código abierto sin costo. Pide que el repo sea público con licencia OSI (GPLv3 cumple), que la compilación salga de CI y que se firme desde su acción de GitHub. Con un certificado, SmartScreen sigue avisando hasta que el archivo gana reputación, pero el aviso muestra el editor.

### macOS: Gatekeeper

El DMG trae una firma ad hoc (Apple Silicon no arranca binarios sin ninguna firma), pero no tiene Developer ID ni notarización. Gatekeeper dice que «no se puede abrir porque Apple no puede comprobar que no contenga software malicioso».

- **macOS 14 o anterior**: en Aplicaciones, clic derecho en Shard → **Abrir** → **Abrir**.
- **macOS 15 o posterior**: intenta abrirla una vez, después ve a **Ajustes del Sistema → Privacidad y seguridad** y pulsa **Abrir igualmente** junto al aviso de Shard.
- Por terminal, sin pasar por los menús: `xattr -dr com.apple.quarantine /Applications/Shard.app`.

No hay opción gratis: notarizar exige el Apple Developer Program (99 USD al año). Sin esa cuenta, el DMG sigue sin notarizar.
