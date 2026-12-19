# Decisiones

## D1 – Stack (2026-10-11, revisada 2026-12-19)

**Elegido: núcleo en Rust + interfaz en Slint.** La decisión original era Flutter con flutter_rust_bridge v2; la UI pasó a Slint y la tabla de abajo conserva el análisis de entonces.

Criterios, por orden: rendimiento, que funcione igual en cualquier distro, Windows y macOS, y facilidad de desarrollo.

| Opción | Rendimiento | Igual en todos los SO | Facilidad | Veredicto |
|---|---|---|---|---|
| Tauri 2 (WebView del sistema) | Backend excelente; UI limitada por el WebView | No: WebKitGTK en Linux (lag NVIDIA/Wayland, varía por distro), WebView2 en Windows, WKWebView en macOS | Alta | Descartado; es la causa del problema actual |
| Tauri 3 + CEF | Bueno | Sí | Alta | Revisar cuando sea estable (en oct 2026 sigue en alpha) |
| Electron + núcleo Rust (napi-rs) | UI fluida, pero 250–400 MB de RAM y arranque más lento | Sí (Chromium empaquetado) | La más alta | Plan B si Flutter frena el desarrollo |
| **Flutter + núcleo Rust** | Motor de render propio (Impeller/Skia) compilado AOT, ~100 MB, arranque rápido | Sí: no depende del WebView ni del toolkit del sistema | Media-alta | Elegido en octubre; sustituido por Slint (ver arriba) |
| Slint / Iced (Rust puro) | La mejor, ~30–60 MB | Sí | Baja para una UI con blur, animaciones y tema adaptativo | Descartado entonces; Slint se adoptó después |
| Qt/QML (como Prism) | Muy buena | Sí | Media-baja (C++) | No compensa |

Consecuencias:
- `core/` (crate Rust, sin UI y con tests):
  - auth de Microsoft;
  - manifiestos de Mojang;
  - loaders (Fabric, Quilt, Forge, NeoForge);
  - descargas paralelas con verificación de hash;
  - Java gestionado;
  - instancias;
  - Modrinth y CurseForge;
  - lanzamiento del proceso;
  - Rich Presence.

  Debe funcionar también desde CLI.
- `ui/` (Slint): solo UI y estado. Le habla al núcleo con la misma fachada que usa la CLI.
- `server/` (opcional, más adelante): servicios propios en home-server para sincronización de instancias, amigos y relay de LAN por internet.
- Referencias legales de solo lectura: el código de Modrinth App (`theseus`, GPL-3) y de Prism Launcher (GPL-3) para auth y loaders. Si se copia código, el proyecto pasa a ser GPL-3 (aceptable mientras sea privado/personal).
- Empaquetado:
  - Linux: Flatpak y AppImage.
  - Windows: instalador.
  - macOS: dmg. Sin firma de Apple hay que abrirlo con clic derecho la primera vez.
- Durante la partida, el launcher se puede cerrar o minimizar sin dejar procesos pesados.

## D2 – Nombre e identidad (2026-10-11)

**Elegido por el usuario: «Shard».**

- `APP_ID` = `shard`: directorio de datos `~/.local/share/shard` (Windows `%APPDATA%\shard`, macOS `~/Library/Application Support/shard`), servicios del keyring `shard.msa`, `shard.mc` y `shard.curseforge`, y variables `SHARD_DATA_DIR` y `SHARD_MSA_CLIENT_ID`.
- La CLI se llama `shard`. El crate del núcleo conserva el nombre interno `lcore`, que no se ve.
- Los datos importados que estaban en `~/.local/share/lcore` se movieron con `mv` y se conservan los enlaces duros con Roxy.

## D3 – Cuentas sin servidor propio (2026-10-11)

**Elegido: el launcher no tiene cuenta propia. Las cuentas son de Microsoft (app de Azure propia) u offline, y los secretos solo se guardan en el keyring del sistema.**

- El original bloqueaba todo el launcher si su servidor no respondía y guardaba el refresh token de Microsoft en su backend. Las dos cosas se eliminan.
- Login por device code (igual que el original y apto para la CLI). El login con navegador y redirect a `localhost` queda como mejora de la UI.
- Alternativa descartada: reutilizar el client ID de Roxy o de otro launcher. No es nuestro, puede revocarse y va contra las reglas del proyecto.

## D4 – Migración no destructiva (2026-10-11)

**Elegido: importar desde `.roxy` en modo solo lectura, copiando las instancias y enlazando con enlaces duros el contenido inmutable (libraries, assets, jars del cliente y backups).**

- Instancias copiadas (2,7 GB) en vez de enlazadas: el juego modifica mundos y configs en el sitio y un enlace duro alteraría también la copia de Roxy.
- Mismo sistema de archivos (ext4, sin reflinks): los enlaces duros no ocupan espacio extra.
- Alternativa descartada: mover las carpetas. Es irreversible y deja a Roxy inservible si su servidor vuelve.
- Detalle en `docs/migracion.md`.

## D5 – Layout de datos propio (2026-10-11)

**Elegido: metadatos del launcher fuera del `gameDir` (`instances/<id>/{instance.json, content.json, game/}`) y backups en `backups/<id>/`, fuera de la instancia.**

- En Roxy el directorio de la instancia era el `gameDir` y los backups vivían dentro, así que cada backup podía incluir los anteriores si cambiaba la exclusión, y los mods veían archivos del launcher.
- `libraries/`, `assets/` y `versions/` siguen el layout estándar de Mojang, compatible con lo que ya hay en `.roxy`.
- Detalle en `docs/arquitectura.md` §4.

## D6 – Forge y NeoForge con el instalador oficial (2026-10-11)

**Elegido para empezar: ejecutar el instalador oficial con `--installClient` sobre el directorio de datos, como el original.**

- Es lo más rápido y lo que soportan los propios proyectos.
- Riesgo: depende del comportamiento del instalador en cada versión y SO. Si falla en alguna combinación, se pasa a ejecutar los processors del `install_profile.json` en el núcleo, como Prism Launcher o Modrinth App.

## D7 – Frontera Rust/Flutter (2026-10-11)

**Elegido: `core/` no depende de Flutter ni de flutter_rust_bridge. Un crate puente aparte (`app/rust`) adapta la fachada `Core` a tipos planos y expone los eventos como stream.**

- La CLI y la app usan la misma fachada, así que todo se puede probar y depurar sin UI.
- Si algún día se cambia la UI (plan B de D1: Electron), el núcleo no cambia.

## D8 – Actualizaciones firmadas desde GitHub Releases (2026-10-12, revisada 2026-11-28)

**Elegido: cada release de GitHub trae un `latest.json` con, por paquete, la URL de descarga de la release, el tamaño, el SHA-256 y la firma minisign del archivo. La app lo lee de `https://github.com/sebaspi0922/shard-launcher/releases/latest/download/latest.json` al arrancar y cada 6 horas (desactivable). Solo el AppImage se sustituye solo; con el instalador o el ZIP de Windows, el DMG de macOS y el `.tar.gz` avisa y enlaza el archivo de ese mismo paquete (desde 2026-12-04; antes, `https://shardlauncher.com/#descargas`, que sigue siendo el enlace de las compilaciones propias). Paquetes, claves y avisos de SmartScreen y Gatekeeper: `docs/releases.md`.**

- `/releases/latest` es la última release que no es prerelease. Por eso, desde la v0.1.1, las releases se publican como normales y las notas dicen que es beta. Se descartó leer la API `/repos/…/releases` y filtrar por canal: obliga a parsear la respuesta de la API, tiene un límite de 60 consultas por hora e IP y no hay más canal que la beta. GitHub redirige el asset a su CDN y el cliente HTTP sigue la redirección (test `consulta_el_manifiesto`).
- El comentario confiable de cada firma es `shard <versión> <paquete>` (`linux-x86_64-appimage`, `windows-x86_64-nsis`…). La app lo compara con el manifiesto, así que reutilizar una firma vieja para hacer pasar otra versión u otro paquete no funciona.
- `release.yml` construye los paquetes de los tres sistemas. En el trabajo de publicar, `tools/shard-release` firma cada paquete, comprueba la firma con `tools/release/minisign.pub` y escribe `latest.json`. Después sube los paquetes, los `.minisig`, `SHA256SUMS.txt` y `latest.json` a la release. Lanzado a mano (`workflow_dispatch`) firma igual y deja todo como artefacto del workflow, sin release. Su test lee el manifiesto con `lcore::update::Manifest` y verifica las firmas con el código de la app.
- Clave pública incorporada en el núcleo (`PUBLIC_KEY`, igual que `tools/release/minisign.pub`). La privada, sin contraseña, solo está en el secreto de Actions `MINISIGN_KEY` y en una copia fuera del repo. El par se cambió el 2026-11-28: la privada anterior no estaba disponible y nadie había instalado la v0.1.0. Si se pierde la actual, las instalaciones existentes ya no aceptarán actualizaciones y habrá que reinstalar a mano.
- Cada paquete trae también el CLI `shard` (desde 2026-12-10). Dentro del AppImage se actualiza con él; en los demás paquetes se sustituye con la app al reinstalar o descomprimir la versión nueva (`docs/releases.md`, «El CLI»).
- Versión = `version` de `[workspace.package]` en `Cargo.toml`, que entra en la compilación con la variable `SHARD_VERSION`. Las compilaciones propias (sin esa variable) no buscan solas.
- Descartado: R2 en `dl.shardlauncher.com` (otra cuenta y otra subida por release para lo mismo que ya da GitHub), `AppImageUpdate`/zsync (depende de una herramienta externa) y un repositorio Flatpak propio.

## D9 – Renderer de Slint por defecto: software (2026-12-04)

**Elegido: el renderer por software sigue siendo el predeterminado. `SLINT_BACKEND` fuerza otro.**

- Medido en la GPU real (RTX 4070, 144 Hz, Wayland) con un criterio fijado antes: los tres renderers hacen scroll sin perder frames; al cambiar de página, software tarda 8,3 ms (p50, clic → fin del render), Skia 8,7 ms y femtovg 50,5 ms. Software usa ~93 MB de RAM frente a 260–300 MB con OpenGL.
- Descartado: femtovg por defecto (6–8 frames perdidos en cada cambio de página) y Skia (empata con software, pero triplica la RAM y agrega una dependencia nativa al build).
- Tabla, método y criterio en `docs/renderers.md`; herramientas en `tools/medir-renderers/`.

## D10 – Jugar con amigos: servicios de terceros, EULA y secretos (2026-12-19)

**Elegido: e4mc y playit son servicios de terceros y Shard no tiene relay propio. El EULA lo acepta siempre el usuario y se guarda como consentimiento. Los secretos de playit viven en el keyring y no pasan por el MCP.**

- e4mc (Java, sin servidor) y playit (túnel del servidor propio) los llevan terceros. Shard los instala o los baja de la fuente oficial, comprobando el hash de la fuente (e4mc) o uno fijado en Shard (playit), avisa de lo que implican y no los empaqueta ni los espeja. Sin relay propio, en línea con D3; el relay de `docs/hosting.md` sigue siendo otra etapa.
- El EULA de Mojang lo lee y lo acepta el usuario con una casilla. Shard guarda esa aceptación (qué EULA, versión y fecha) y nunca escribe `eula=true` por su cuenta. El MCP no puede aceptarlo; la CLI solo desde una terminal interactiva (`shard host eula`). Sin consentimiento previo, `start` devuelve `consent_required`.
- La clave de playit se guarda en el keyring del sistema, como los tokens de cuenta. No va en JSON, logs, CLI ni MCP, y el MCP solo devuelve si hay o no vinculación. Lo que llega de un log o de una web es dato, nunca una orden ni una URL que se abra sola.
- Detalle, plan por PR y riesgos en `docs/jugar-con-amigos.md`.
