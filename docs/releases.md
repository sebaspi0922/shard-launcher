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

Todos traen la app (`shard-ui`) y el CLI (`shard`, el de `core/src/bin/shard.rs`, de la misma versión): ver [El CLI](#el-cli). Cada archivo lleva su `.minisig` y su entrada en `latest.json` con tamaño, SHA-256 y firma. La app sabe qué paquete es por dónde está el ejecutable (`Package::detect` en `core/src/update.rs`):

- Junto a `Uninstall.exe` → instalador de Windows.
- Dentro de `*.app/Contents/MacOS` → DMG de macOS.
- En una carpeta `Shard-<versión>-…` → ZIP o `.tar.gz` descomprimido.
- Si no encaja en nada (compilación propia), el aviso enlaza `https://shardlauncher.com/#descargas`.

En Linux, `shard-ui` y `shard` solo enlazan glibc y libgcc (`tools/release/check-needed.sh` lo comprueba en `release.yml`). El AppImage no lleva bibliotecas: X11, Wayland, xkbcommon y fontconfig se abren con dlopen desde las del sistema. Sin libfontconfig la UI arranca igual, con sus fuentes integradas (Inter, JetBrains Mono), pero sin las del sistema: los caracteres que no estén en ellas (CJK, por ejemplo) se quedan sin fuente.

Dependencias de sistema de la UI en Linux (el CLI no necesita ninguna):

| Sesión | Bibliotecas | Debian/Ubuntu | Fedora | Arch |
|---|---|---|---|---|
| X11 | libX11.so.6, libX11-xcb.so.1, libXcursor.so.1, libXi.so.6, libxkbcommon.so.0, libxkbcommon-x11.so.0 | `libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon0 libxkbcommon-x11-0` | `libX11 libX11-xcb libXcursor libXi libxkbcommon libxkbcommon-x11` | `libx11 libxcursor libxi libxkbcommon libxkbcommon-x11` |
| Wayland | libwayland-client.so.0, libxkbcommon.so.0 | `libwayland-client0 libxkbcommon0` | `libwayland-client libxkbcommon` | `wayland libxkbcommon` |
| Opcional | libfontconfig.so.1 (fuentes del sistema) | `libfontconfig1` | `fontconfig` | `fontconfig` |

Antes de abrir la ventana, `ui/src/libs_linux.rs` mira la sesión (la misma regla que winit) y abre esas bibliotecas con dlopen. Si no hay sesión gráfica o falta alguna, lo dice por stderr con la orden para instalarlas según `/etc/os-release` (y con un diálogo de zenity, kdialog, notify-send o xmessage si hay sesión) y sale con código 3. En Wayland sin libwayland-client, si hay `DISPLAY` y X11 completo, abre con X11. Con `SLINT_BACKEND` de otro backend que no sea winit no comprueba nada. El AppRun comprueba antes la glibc (la mínima sale de los binarios al empaquetar; con una más vieja el cargador abortaría antes de main) y sale también con código 3; con `--cli` o el enlace `shard`, solo por stderr, sin diálogo y con 127 (el 3 es «no existe» en el contrato del CLI, `docs/cli-json.md`).

`tools/release/smoke-minimal.sh` lo prueba en `release.yml` con docker y `ubuntu:24.04` (sin X11, xkbcommon ni fontconfig): `--cli` funciona, sin `DISPLAY` y sin bibliotecas sale con 3 y el mensaje, y con las de X11 instaladas llega al primer frame. En local, `smoke-minimal.sh --rootfs <rootfs de Ubuntu> <AppImage>` hace lo mismo con unshare y chroot (`SMOKE_DISPLAY=:N` usa un display que ya esté abierto).

## Publicar

1. Sube `version` en `[workspace.package]` de `Cargo.toml` y actualiza `tools/release/notes.md`.
2. Tag `v<versión>` en `main` y push. `release.yml` compila los tres sistemas, arranca cada paquete (AppImage, ZIP, instalador y DMG) contra un `latest.json` local, prueba el CLI de los cinco (`tools/release/smoke-cli.sh`: `shard --version` y que `shard update` detecta su paquete), desinstala el instalador de Windows y, en el trabajo «Publicar release», firma con el secreto `MINISIGN_KEY`, escribe `latest.json` y crea la release como **borrador y prerelease**. Así nadie la descarga ni el actualizador la ve mientras se prueba.
3. Prueba los paquetes del borrador. Para publicarla: `gh release edit v<versión> --draft=false --prerelease=false --latest`. Tiene que quedar como `Latest`: la app lee `latest.json` de `/releases/latest`, que no ve borradores ni prereleases (D8).
4. Después de publicar, el redeploy de la web.

### Pre-releases

Para una versión de prueba (`0.2.0-beta.1`, `0.2.0-rc.1`), los mismos pasos con `version = "x.y.z-beta.N"` en `Cargo.toml` y el tag `vx.y.z-beta.N`: el workflow y los paquetes son los de siempre. El DMG lleva la versión completa en el nombre, pero en el `Info.plist` solo va `x.y.z` (macOS no admite otra cosa). Al publicarla, que siga como prerelease y no como `Latest`:

```sh
gh release edit v<versión> --draft=false --prerelease --latest=false
```

Así la web, AUR, Glama y el actualizador siguen en la última estable: `/releases/latest` no ve prereleases. `server.json`, el `Dockerfile`, `glama.json` y `deploy/mcpb/*` no cambian hasta la estable. Una app con una pre-release instalada recibe el aviso de la estable de esa versión (`0.2.0-beta.1` → `0.2.0`), porque el actualizador ordena las versiones como semver.

### Probar sin publicar

`gh workflow run release.yml --ref <rama>` hace lo mismo pero no crea ninguna release: sube los paquetes (`shard-linux`, `shard-windows`, `shard-macos`) y las firmas con `latest.json` y `SHA256SUMS.txt` (`shard-release-prueba`) como artefactos del workflow. Las URL del manifiesto apuntan al tag de la versión de `Cargo.toml`, que en una prueba no existe.

## El CLI

Cada paquete trae el CLI `shard` junto a la app. Ningún paquete lo pone en el PATH: hazlo a mano si lo quieres usar desde la terminal o desde un agente (`shard mcp`, `skills/shard/SKILL.md`).

| Paquete | Dónde está | Para tenerlo en el PATH |
|---|---|---|
| AppImage | Dentro del AppImage (`usr/bin/shard`) | `ln -s /ruta/a/Shard-<v>-linux-x86_64.AppImage ~/.local/bin/shard`, o llamarlo como `Shard-<v>-linux-x86_64.AppImage --cli <orden>` |
| `.tar.gz` | `Shard-<v>-linux-x86_64/shard` | `ln -s /ruta/a/Shard-<v>-linux-x86_64/shard ~/.local/bin/shard` |
| Instalador de Windows | `%LOCALAPPDATA%\Programs\Shard\shard.exe` | Añadir esa carpeta al PATH del usuario o usar la ruta completa |
| ZIP de Windows | `Shard-<v>-windows-x86_64\shard.exe` | Igual, con la carpeta donde lo descomprimiste |
| DMG de macOS | `/Applications/Shard.app/Contents/MacOS/shard` | `mkdir -p ~/.local/bin && ln -s /Applications/Shard.app/Contents/MacOS/shard ~/.local/bin/shard` (y `~/.local/bin` en el PATH) |

- **AppImage.** `AppRun` abre el CLI si el primer argumento es `--cli` (se quita y el resto va al CLI) o si el AppImage se llama a través de un enlace llamado `shard`. Un AppImage **renombrado** a `shard` sigue abriendo la UI, igual que el reinicio tras actualizar y el autoarranque, que usan la ruta de `$APPIMAGE`. El enlace apunta al archivo, así que el CLI se actualiza con el AppImage (también con `shard update --install`). Si borras el AppImage y descargas otro con otro nombre, rehaz el enlace.
- **`shard launch --detach` desde el AppImage** funciona: el proceso que se queda leyendo el log hereda el pipe con el que el runtime del AppImage mantiene el montaje, así que el montaje dura lo que dure la partida (comentario en `spawn_log_relay`, `core/src/launch.rs`).
- **`.tar.gz` y ZIP.** Cada versión se descomprime en una carpeta nueva (`Shard-<v>-…`): un enlace o un PATH a la carpeta vieja se queda en la versión vieja. Rehazlo al actualizar.
- **Instalador de Windows.** Reinstalar sustituye `shard.exe` en la misma carpeta y desinstalar lo borra. No toca el PATH (NSIS sin plugins puede truncarlo). SmartScreen también puede avisar la primera vez que se ejecuta `shard.exe`. Si `shard.exe` está abierto (por ejemplo `shard mcp` de un agente), el instalador no puede sustituirlo y el desinstalador deja la carpeta: cerrar el agente antes.
- **macOS.** El CLI va firmado ad hoc como la app. Si macOS lo bloquea al ejecutarlo desde la terminal, abre la app una vez desde el Finder (ver [Gatekeeper](#macos-gatekeeper)) o quita la cuarentena: `xattr -dr com.apple.quarantine /Applications/Shard.app`.
- Si copias el binario fuera de su paquete (por ejemplo a `~/.local/bin`), `shard update` ya no sabe de qué paquete viene y enlaza la página de descargas.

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
