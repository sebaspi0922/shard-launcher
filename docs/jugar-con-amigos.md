# Jugar con amigos

Diseño del 2026-12-19, hecho sobre una lectura del repo en `da7e2df`; lo que cambió después en `main` es de Horizon y Bedrock y no toca este diseño. Cada dato externo lleva su fuente al final, en «Fuentes», todas consultadas el 2026-12-19. Lo que nadie comprobó va marcado [VERIFICAR] y no se construye encima sin probarlo antes.

Hay tres casos:

1. **Java sin servidor.** Shard instala e4mc en la instancia. Cuando el jugador abre su mundo a LAN, Shard muestra el link `algo-algo.cl.e4mc.link` y un botón «Copiar invitación». No hay que abrir puertos ni crear cuentas.
2. **Servidor propio de Java** (Vanilla o Fabric con los mods de la instancia; Paper más adelante). Shard lo crea, lo prende, lo apaga, muestra quién está y copia el mundo. Para que entren desde fuera lo publica con el agente oficial de playit.gg, con la cuenta de playit del usuario.
3. **Servidor de Bedrock.** Lo mismo con el Bedrock Dedicated Server (BDS) oficial y un túnel UDP de playit.

Todo se puede hacer también desde la CLI y el MCP, salvo lo que exige que el usuario lea algo y diga que sí (el EULA) o que toca secretos (vincular playit).

## Decisiones tomadas

Tres decisiones abiertas del diseño se cerraron así. Se pueden revisar: si cambian, se corrige este documento y D10.

- **A. De dónde sale el servidor de Bedrock.** Shard baja el BDS del enlace oficial de Mojang, después de que el usuario marque la casilla del EULA. «Importar zip» queda como plan B si la API de enlaces cambia o el usuario prefiere bajarlo él.
- **B. Dónde se ve.** Una pestaña «Amigos» por instancia. Los servidores propios aparecen además en Servidores, con la etiqueta «Tuyo».
- **C. Túnel de playit.** Guiado por ahora: Shard abre playit y le dice al usuario qué crear. Se automatiza solo si playit lo permite en sus términos.

## Qué ve el usuario

### Dónde está

Una pestaña nueva, **«Amigos»**, en el detalle de cada instancia (`InstanceTab.friends` en `ui/slint/screens/instance.slint`), entre «Mundos» y «Capturas». En las instancias de Bedrock, que hoy solo tienen «Registros» y «Ajustes», también aparece. Los servidores propios salen además como una tarjeta más en la pantalla Servidores, con la etiqueta «Tuyo», para que el dueño entre con el botón «Entrar» de siempre. Dónde va exactamente es la decisión B de «Decisiones tomadas».

Cada estado tiene un solo botón relleno (`FilledButton`). Lo demás va como texto, botón de contorno o en el menú «Más».

### Java con e4mc

| Estado | Lo que dice | Botón principal |
|---|---|---|
| Instancia Fabric, Quilt, NeoForge o Forge sin e4mc | **Juega en tu mundo con amigos.** Shard instala e4mc, un mod libre. Cuando abras tu mundo a LAN te da un link y tus amigos entran desde su Minecraft normal, sin mods y sin abrir puertos. La conexión pasa por los servidores de e4mc. | «Preparar para amigos» |
| Instancia Vanilla | Lo mismo, y al pulsar sale un diálogo: «Para esto la instancia necesita Fabric. Shard hace una copia de seguridad, cambia el loader a Fabric e instala e4mc. Tus mundos no cambian.» | «Preparar para amigos» → «Cambiar a Fabric e instalar» |
| Versión sin build de e4mc (Forge 1.20.5 o más nuevo, MC anterior a 1.18) | «e4mc no tiene versión para Forge 1.21.1. Puedes crear un servidor más abajo.» | ninguno en esta parte |
| e4mc instalado, juego cerrado | «Listo. Abre el juego, entra a tu mundo y pulsa Esc › Abrir a LAN. El link aparece aquí.» | «Jugar» |
| Juego abierto, todavía sin link | «Esperando el link. Dentro del juego: Esc › Abrir a LAN › Iniciar mundo en LAN.» | ninguno |
| Link recibido | El dominio en grande y en monoespaciada. Debajo: «Cambia cada vez que abres el mundo. Quien lo tenga puede entrar mientras siga abierto.» | «Copiar invitación» (aviso: «Invitación copiada») |

«Copiar invitación» copia solo la dirección, porque es lo que el amigo pega en Multijugador › Agregar servidor.

En el menú «Más» de la pestaña: «Quitar e4mc» (lo desactiva con `set_content_enabled`, no lo borra) y «Qué es e4mc» (abre https://e4mc.link).

Antes de instalar, el diálogo de confirmación dice una vez: «Mientras el mundo esté abierto a LAN, el tráfico del juego pasa por un servidor de e4mc, que lleva una sola persona. No tiene política de privacidad publicada. Con e4mc instalado, cada vez que abras a LAN el mundo queda accesible desde internet.» Esto último importa porque e4mc publica en cuanto se abre a LAN (`hostEnabled = true` por defecto).

### Servidor propio de Java

Debajo de la parte de e4mc, separada: «¿Quieres que entren aunque tú no estés jugando? Crea un servidor.» con un botón de contorno «Crear servidor». En una instancia Vanilla sin e4mc este es el único bloque con botón relleno.

**Diálogo «Crear servidor»:**

- Tipo: «Igual que esta instancia (Fabric 0.16.9, 12 mods)», «Vanilla». Paper entra en el PR 12 con el texto «Paper (plugins, sin tus mods)». Las instancias Quilt, Forge y NeoForge solo ven «Vanilla» y la nota «Tus mods no van: por ahora el servidor solo copia mods de Fabric.»
- Mundo: «Nuevo» o «Copiar "Mi casa" de esta instancia» (copia `saves/<mundo>` a la carpeta del servidor).
- Casilla sin marcar: «Acepto el EULA de Minecraft», con el enlace «Leer el EULA» a https://www.minecraft.net/en-us/eula.
- «Crear» queda desactivado hasta que el usuario marca la casilla.

**Tarjeta del servidor:**

| Estado | Lo que dice | Botón principal |
|---|---|---|
| Apagado | «Apagado · última copia hace 2 días» | «Prender» |
| Prendido, sin publicar | «Prendido · solo en este equipo» | «Invitar amigos» (la primera vez lleva a vincular playit) |
| Vinculando playit | «Se abrió tu navegador. Entra a tu cuenta de playit y aprueba este equipo. Shard no ve tu contraseña.» | ninguno (un «Cancelar») |
| Prendido y publicado | La dirección pública y «En línea: 2 de 10 · Ana, Beto» | «Invitar» |

«Invitar» abre un diálogo con un campo «Nombre de tu amigo en Minecraft» y el botón «Agregar y copiar link»: lo añade a la lista blanca (`whitelist add`) y copia la dirección. «Solo entran los que invites» viene encendido; se puede apagar en el menú «Más», con el aviso «Cualquiera que encuentre la dirección podrá entrar». Va encendido porque la dirección de playit, a diferencia de la de e4mc, no cambia y los escáneres de servidores la encuentran.

Menú «Más» de la tarjeta: «Apagar», «Copiar el mundo» («Copia guardada: 19 dic, 18:40, 124 MB»), «Ver consola», «Abrir carpeta», «Dejar de publicar», «Borrar servidor» (a la papelera, como las instancias).

Al cerrar Shard con un servidor prendido: «Tu servidor sigue prendido.» con «Apagarlo y salir» y «Dejarlo prendido». El servidor no depende de la ventana (ver «Procesos»).

### Bedrock

La pestaña «Amigos» de una instancia Bedrock empieza con una nota: «Si tus amigos tienen cuenta de Xbox y los tienes agregados, pueden entrar a tu mundo desde el juego sin servidor.» [VERIFICAR que cada motor lo permite: Store en Windows seguro; BedrockOnLinux, mcpelauncher y Blockintosh no lo probó nadie.]

Después, «Crear servidor de Bedrock» como botón principal. El diálogo es el de Java con dos diferencias: la casilla dice «Acepto el EULA de Minecraft y la Política de privacidad de Microsoft» con sus dos enlaces (los mismos que pone minecraft.net junto a la descarga), y debajo va «Si el servidor se cierra por un error, envía un informe a Microsoft», que lo dice el propio how-to del zip.

- En Mac no hay botón: «Mojang no publica el servidor de Bedrock para Mac.»
- En Linux que no sea Ubuntu sale el aviso «Mojang solo lo da por bueno en Ubuntu 22.04 o posterior. Puede funcionar igual.» y se deja seguir.
- Invitar pide el Gamertag: «Gamertag de tu amigo» y «Agregar y copiar». Bedrock pide dirección y puerto por separado, así que la tarjeta los muestra en dos líneas con un botón de copiar cada una, y «Copiar invitación» copia `dirección:puerto`.

### Pantalla Servidores

Los servidores propios salen arriba con la etiqueta «Tuyo», su estado y «Entrar» (se conecta a `127.0.0.1:<puerto>`). Pegar un link de un amigo (`*.e4mc.link` o de playit) ya funciona con el diálogo «Agregar servidor» actual: `split_address` y `valid_address` lo aceptan sin cambios.

## Cómo funciona por dentro

### Módulos nuevos del núcleo

| Módulo | Qué hace |
|---|---|
| `core/src/lan.rs` | e4mc: instalar, leer el link del log, quitar. |
| `core/src/hosting/mod.rs` | `HostedServer`, `server.json`, rutas, `list/create/remove`. No se llama `servers` porque `core/src/servers.rs` ya es la lista de servidores a los que unirse. |
| `hosting/consent.rs` | Registro del EULA aceptado. |
| `hosting/java.rs` | Descargar y preparar Vanilla y Fabric; mods de la instancia; `server.properties`. |
| `hosting/bedrock.rs` | Descargar o importar el BDS, extraer, `server.properties`, `allowlist.json`. |
| `hosting/process.rs` | Supervisor, parada ordenada, registro entre procesos. |
| `hosting/world.rs` | Jugadores y copia del mundo. |
| `playit/` (`release.rs`, `agent.rs`, `link.rs`) | Descarga verificada del agente, vinculación, túneles. |

### Datos en disco

Siguen D5 (metadatos fuera de la carpeta del juego, copias aparte):

```
<datos>/hosting/<id>/server.json     metadatos, sin secretos
<datos>/hosting/<id>/server/         carpeta de trabajo: jar o bedrock_server, mundo, server.properties, logs/
<datos>/hosting/<id>/.run.json       pid del supervisor y del servidor, hora de arranque, ruta del socket
<datos>/backups/hosting-<id>/        copias del mundo
<datos>/playit/<versión>/playit[.exe]
<datos>/playit/agent.json            versión, «vinculado: sí/no», ids de túneles (nada secreto)
```

`server.json`: `id`, `name`, `instance_id`, `kind` (`vanilla`, `fabric`, `paper`, `bedrock`), `mc`, `loader_version`, `port`, `memory_mb`, `allowlist_only`, `publish`, `tunnel { id, address }`, `eula`, `created_at`. La dirección pública no es secreta y puede ir aquí.

### EULA

- `server.json.eula = { accepted_at, url, via: "ui" | "cli" }`. Solo se escribe cuando el usuario marca la casilla en la UI o escribe `yes` en una terminal interactiva (`shard host eula`).
- Se pide por servidor, igual que Mojang lo pide en cada `eula.txt`.
- Java: Shard escribe `eula=true` en `eula.txt` justo antes de arrancar y solo si existe ese registro. Nunca lo deja escrito de antemano.
- Bedrock: la descarga del zip no empieza sin el registro, porque en minecraft.net la casilla está antes del botón de descarga.
- Sin registro, `start` devuelve `consent_required` (código 7) con el mensaje «The user must accept the Minecraft EULA in Shard». El MCP no puede crear ese registro: la orden está excluida (ver «CLI y MCP»).

### Descargas verificadas

Todo pasa por `Http` (`core/src/net.rs`), con el User-Agent de siempre, `Shard/<versión> (fast, open-source Minecraft launcher)`, que no lleva datos personales, y respetando `--offline`.

| Qué | De dónde | Cómo se verifica |
|---|---|---|
| e4mc | Modrinth, proyecto `qANg5Jrr`, archivos en `cdn.modrinth.com` | sha512 de la API; lo hace ya `Content::install`. Para 26.x Modrinth devuelve la build `-modern` sola, porque es la única que declara esas versiones. |
| Fabric API (dependencia de e4mc) | Modrinth `P7dR8mSH` | igual; `install_content` instala las dependencias obligatorias. |
| server.jar Vanilla | `piston-meta.mojang.com` → JSON de la versión → `downloads.server` | sha1 y tamaño (`download_one`). |
| Fabric para servidor | Plan A: `meta.fabricmc.net/v2/versions/loader/{mc}/{loader}/server/json` [VERIFICAR que existe ese endpoint] y cada librería de `maven.fabricmc.net` con su `.sha1` (`maven_sha1`), como ya se hace con el cliente. Plan B: `fabric-installer` del maven con su `.sha256` y `server -mcversion X` [VERIFICAR flags]. | El `/server/jar` todo en uno no publica hash: no se usa. |
| Paper (PR 12) | Fill v3 `fill.papermc.io/v3/projects/paper/...`, solo builds `STABLE` | sha256 de la API (`download_sha256`). |
| Java del servidor | Adoptium, como el cliente (`ensure_java(major)`) | ya verificado. El major sale de `javaVersion.majorVersion` (Vanilla) o `java.version.minimum` (Paper). |
| BDS | enlace oficial (`serverBedrockWindows` o `serverBedrockLinux`) de la API que usa la página de minecraft.net; plan B, el usuario importa el zip que bajó él | No hay sha256 publicado. Se compara el `Content-MD5` de la respuesta, eso detecta corrupción, y se guarda el sha256 visto para avisar si el mismo nombre de archivo cambia de contenido. La autenticidad la da TLS con minecraft.net. |
| Agente de playit | `github.com/playit-cloud/playit-agent/releases`, versión fijada (hoy v2.1.1) | sha256 fijado en una tabla dentro de Shard por versión y plataforma, que además tiene que coincidir con el `digest` de la API de GitHub. En Windows, solo el `-signed.exe` y firma Authenticode válida [VERIFICAR el nombre del firmante]. En macOS, `playit-macos-universal.tar.gz` [VERIFICAR si viene notarizado]. Si algo no cuadra: `hash_mismatch` y no se ejecuta. |

Hosts que hay que añadir a `HOSTS_REDIRECCION`, con su test en `net/redirecciones.rs`, si alguna de estas descargas redirige: `papermc.io` (cubre `fill-data.papermc.io`) y `minecraft-services.net`. `mojang.com`, `minecraft.net`, `fabricmc.net`, `github.com` y `githubusercontent.com` ya están.

Paper pide en su documentación un User-Agent que identifique el programa con una URL de contacto. Solo para las peticiones a Fill se añade la URL pública del proyecto: es del producto, no del usuario, así que la regla de no mandar datos personales se cumple. [VERIFICAR cuál es la URL pública del repo; `Cargo.toml` no tiene `repository`.]

### Mods del servidor

«Igual que esta instancia» copia los jars de `game/mods` de la instancia (ya verificados al instalarlos) a `server/mods`, con estas reglas:

- Se abre cada jar y se lee `fabric.mod.json`. Si `environment` es `"client"`, no se copia. Si es `"server"`, `"*"` o no está, sí. Los jars anidados (`META-INF/jars`) no se miran.
- Segunda fuente: `server_side == "unsupported"` en Modrinth también lo excluye [VERIFICAR nombres de campo en la doc de Modrinth].
- e4mc nunca se copia: su autor lo desaconseja en servidores dedicados.
- Antes de cada «Prender» se compara la lista con la de la instancia. Si cambió, la tarjeta dice «La instancia tiene 2 mods nuevos» con «Actualizar mods del servidor» en el menú. El servidor no se cambia solo.
- Si un mod que va al servidor depende de uno que es solo de cliente, se avisa y no se arranca.

### Procesos

Hoy `stop_game` mata con `SIGKILL` al grupo y no hay cierre amable. Con un servidor eso puede romper el mundo, así que el servidor no reutiliza el registro de partidas (`games`). Tampoco cuenta para `check_instance_free`: si contara, el usuario no podría jugar mientras aloja.

- **Supervisor.** `shard __host-run <id>` es un modo oculto del mismo ejecutable, igual que el relé del log (`__mask-log`). Se lanza desacoplado con `detach()`. Abre el servidor con el stdin en tubería y lo mantiene abierto, copia la salida a `server/logs/` y, si el servidor se publica, arranca también el agente de playit.
- **Control.** El supervisor escucha en un socket local: Unix con permisos 0600 en `<datos>/hosting/.ctl/<hash>.sock` (carpeta 0700; la ruta de un socket no puede pasar de 104 bytes en macOS y la carpeta del servidor puede ser más larga), o tubería con nombre en Windows. La UI, la CLI y el MCP hablan con él con órdenes tipadas (`status`, `stop`, `list`, `allow-add`, `backup`, `subscribe`), nunca con texto libre para la consola. Crate candidata: `interprocess` [VERIFICAR licencia y soporte en Windows].
- **Parada ordenada.** Java recibe `stop`; Bedrock también recibe `stop`. Se espera hasta 60 s la salida del proceso y, si no sale, `kill_group`. Después se cierra el agente de playit cerrando su stdin.
- **Registro.** `.run.json` sigue el patrón de `.last_launch.json`. Para saber si el pid sigue siendo el servidor no vale buscar la carpeta en los argumentos, porque `java -jar server.jar` no la lleva. Se guarda la hora de arranque del proceso y el ejecutable, y se comparan con `sysinfo`.
- **Listo.** Java imprime `Done (…)! For help, type "help"` y Bedrock `Server started.` [VERIFICAR ambos textos con un servidor real].
- **Eventos nuevos** en `events.rs`: `ServerStarted`, `ServerReady`, `ServerLog`, `TunnelReady { address }`, `ServerExited`, `LanLink { instance_id, domain }`. Van etiquetados como los demás, así que la CLI `--json` y la UI los reciben igual.

### Leer el link de e4mc

- En vivo: el vigilante de `launch.rs` mira cada `GameLog`.
- Si el juego se abrió desacoplado (el MCP lo hace así): `lan_link` lee la cola del log con `read_log`.
- La línea sale del logger `e4mc`: `Domain assigned: <dominio>`. Se acepta si cumple todo esto:
  - No contiene `[CHAT]`, para que nadie la falsee escribiendo en el chat.
  - Lleva `e4mc` antes de `Domain assigned:`.
  - El dominio cumple `^[a-z0-9-]+-[a-z0-9-]+\.([a-z0-9-]+\.)*e4mc\.link$`.
- El texto del log es un dato. Nunca se interpreta como orden ni se abre como URL.
- El link se borra al ver `Local game no longer publicly hosted` o cuando el juego termina.
- [VERIFICAR el prefijo exacto de la línea y el dominio real con una sesión de verdad. El código del mod dice `LOGGER.info("Domain assigned: {}", domain)`; el formato que le pone el loader no se vio.]

### Jugadores y copia del mundo

- **Jugadores en Java:** Server List Ping a `127.0.0.1:<puerto>` con `ping_server_with` (ya existe y devuelve hasta 100 nombres de muestra). Para la lista completa se usa `list` por la consola [VERIFICAR el formato, cambia entre versiones].
- **Jugadores en Bedrock:** no hay ping RakNet en Shard. Se usa `list` por la consola [VERIFICAR que BDS lo acepta en stdin].
- **Copia en Java, prendido:** `save-off`, `save-all flush`, esperar la línea de guardado [VERIFICAR el texto, suele ser «Saved the game»], comprimir la carpeta del mundo y `save-on`. `save-on` va en un guardián que se ejecuta aunque la copia falle.
- **Copia en Bedrock, prendido:** `save hold`, repetir `save query` hasta que devuelva la lista de archivos con sus largos, copiar cada archivo truncado a ese largo y `save resume`. Así lo explica el how-to del zip.
- **Apagado:** se copia directamente.
- Se reutiliza el formato de `backup.rs` (zip e índice con `pinned` y retención) con otra ruta.

### Lo que se escribe en `server.properties`

- `online-mode=true`. No se puede cambiar desde Shard.
- `white-list=true` (Java) o `allow-list=true` (Bedrock) mientras «Solo entran los que invites» esté encendido.
- `server-ip=127.0.0.1` por defecto, porque el agente de playit se conecta por loopback; así el servidor no queda abierto a la red local. «Visible en mi red» lo cambia [VERIFICAR que BDS respeta `server-ip`].
- Puerto 25565 (Java) o 19132 (Bedrock); si está ocupado, el siguiente libre.
- Para Bedrock, `server-portv6` se deja como venga: el túnel solo usa IPv4.

### playit

**Vincular la cuenta.** Solo desde la UI o desde `shard playit link` en una terminal.

1. Shard arranca el agente sin clave.
2. El agente da la URL de vinculación (`https://playit.gg/claim/<código>` [VERIFICAR]) y Shard la abre en el navegador.
3. El usuario entra a playit y aprueba el equipo. Shard nunca ve ni el correo ni la contraseña.
4. Cuando el agente obtiene la clave, Shard la guarda en el keyring (`shard.playit`, usuario `agent`) y borra el archivo que haya dejado el agente.

[VERIFICAR cómo expone esto `playitd --ipc stdio`: el README documenta el modo, no los mensajes. Hay que probarlo con el binario real en una máquina aislada antes del PR 7.]

**Arrancar el agente con la clave.** El agente la lee de `--secret-path <archivo>`, de un argumento o, en Docker, de `SECRET_KEY`.

- Argumento: nunca, porque se ve en `ps`.
- Plan A: variable de entorno, si el binario nativo la acepta [VERIFICAR].
- Plan B: un archivo 0600 en una carpeta privada (`$XDG_RUNTIME_DIR` en Linux; en Windows y macOS, `<datos>/playit/run/` con permisos solo del usuario), que se escribe justo antes de arrancar y se borra al parar.

**Túnel.** Tipo `minecraft-java` (TCP) o `minecraft-bedrock` (UDP) hacia `127.0.0.1:<puerto>`. Quién lo crea es la decisión C de «Decisiones tomadas». La dirección pública se lee del agente o de `rundata` y se guarda en `server.json`.

**Enmascarado.** La salida del agente pasa por `mask` antes de llegar a `ServerLog` o a un archivo, como ya se hace con el token de sesión.

**Un agente a la vez.** v1 permite un solo servidor publicado al mismo tiempo. [VERIFICAR los límites del plan gratis: número de túneles, y si el UDP de Bedrock es gratis.]

### Secretos

- La clave de playit vive solo en el keyring. No va en `server.json`, `agent.json` ni `settings`, no sale en ninguna salida de la CLI ni del MCP y no queda en logs.
- Un test recorre `<datos>` y la salida `--json` buscando la clave de prueba.
- Shard no guarda nada de Xbox, Google ni del login de playit. Los Gamertags y nombres que se escriben para la lista blanca no son secretos.
- Límite que hay que decir claro: un agente con acceso a la shell, corriendo como el mismo usuario, puede leer el keyring igual que Shard. Shard reduce la exposición (sin archivos en reposo, sin salida, sin herramienta MCP), pero no puede impedir eso; es cosa del sistema operativo.

## CLI y MCP

Las órdenes y errores van en inglés, como pide la convención de textos para agentes (#447). Cada orden nueva necesita su fila en `catalog.rs` (todavía no está en `main`; viene en la rama `todoterreno/mcp-paridad`; ver PR 4).

### Órdenes

```
shard lan setup <instancia> [--switch-to-fabric] [--dry-run]
shard lan link <instancia> [--wait <segundos>]
shard lan off <instancia>

shard host create <instancia> [--kind same|vanilla|fabric|paper|bedrock] [--world new|<mundo>] [--name <nombre>] [--dry-run]
shard host list
shard host status <servidor>            estado, jugadores, dirección
shard host eula <servidor>              muestra el enlace y pide «yes»; sin terminal interactiva falla
shard host start <servidor> [--publish]
shard host stop <servidor>
shard host invite <servidor> [--player <nombre>]   añade a la lista blanca y devuelve la dirección
shard host uninvite <servidor> <nombre>
shard host backup <servidor>
shard host logs <servidor> [--tail <n>]
shard host console <servidor>           consola interactiva, solo para personas
shard host update-mods <servidor> [--dry-run]
shard host remove <servidor>            a la papelera

shard playit install [--dry-run]
shard playit link                       abre el navegador; solo con terminal interactiva
shard playit unlink
shard playit status                     instalado, versión, vinculado sí o no
```

`lan setup` sobre una instancia Vanilla falla con `invalid_input` salvo que lleve `--switch-to-fabric`. Hace copia antes, igual que el diálogo «Cambiar versión»; esa lógica pasa de `ui/src/change_version.rs` al núcleo.

### Errores nuevos

Cada uno con su fila en la tabla de `docs/cli-json.md` y su variante en `error.rs`:

| `error` | Código |
|---|---|
| `server_not_found` | 3 |
| `playit_not_linked` | 6 |
| `consent_required`, `server_running`, `server_not_running`, `unsupported_platform` | 7 |

### Herramientas del MCP

| Herramienta | Acceso | Confirmación |
|---|---|---|
| `lan_setup` | write, idempotente, `dry_run` | con `switch_to_fabric` pide `confirm` |
| `lan_link` | read | no |
| `list_hosted_servers`, `server_status` | read | no |
| `create_server` | write, `dry_run` | no; el servidor queda «falta aceptar el EULA» |
| `start_server` | write, open world | `confirm` siempre, porque con `publish` expone un puerto a internet |
| `stop_server` | write | `confirm` si hay jugadores dentro |
| `invite_to_server` | write | `confirm`, porque da acceso a una persona |
| `backup_server` | write | no |
| `install_playit` | write | `confirm`: baja y deja listo un ejecutable de terceros |
| `remove_server` | destructive | `confirm` |

Excluidas del MCP y de `run_command`, con su motivo en el catálogo:

- `host eula`: el usuario tiene que leer y aceptar él.
- `playit link` y `playit unlink`: cuenta y secreto.
- `host console`: comandos libres.
- `host logs` del agente de playit: puede traer la URL de vinculación.

Tampoco hay argumento para cambiar `online-mode` ni para pasar una ruta propia al agente de playit (por el mismo motivo por el que `java-path` está excluido).

**Ejemplo: «prende el servidor e invita a Juan».** El agente llama `list_hosted_servers`, luego `start_server { server, publish: true, confirm: true }` y luego `invite_to_server { server, player: "Juan", confirm: true }`, que devuelve la dirección. Si falta el EULA o la vinculación con playit, recibe `consent_required` o `playit_not_linked` con un mensaje que dice qué tiene que hacer la persona en Shard, y se lo transmite. `skills/shard/SKILL.md` lleva este flujo.

## Qué no se hace

- **Servidores en `online-mode=false`.** Dejarían entrar a quien no compró el juego.
- **Aceptar un EULA por el usuario**, escribir `eula=true` de antemano o dejar que un agente lo acepte. La regla es explícita.
- **Empaquetar, espejar o subir** `server.jar`, BDS, el agente de playit o e4mc. Cada usuario los baja de la fuente oficial a su máquina. El EULA de Minecraft prohíbe distribuir lo de Mojang, y los términos de playit (3.4) prohíben redistribuir su servicio «bundled».
- **Relay propio de Shard.** D3 dice que no hay servidor propio, y el relay de `docs/hosting.md` (H5) es otra etapa.
- **UPnP, abrir puertos en el router o tocar el firewall.** El objetivo es justamente no abrir puertos. En Windows tampoco se ejecuta `CheckNetIsolation LoopbackExempt` sin que el usuario lo pida.
- **Consola libre por el MCP.**
- **BDS en Mac, en emuladores o con LeviLamina u otros cargadores de plugins.** Lo mismo que `docs/bedrock.md` deja fuera para el cliente.
- **Servidores Forge, NeoForge y Quilt con mods** en v1. Hay instaladores oficiales, pero duplica el trabajo; queda para después.
- **«Los mismos mods» en Paper.** Paper carga plugins, no mods de Fabric.
- **e4mc en el servidor dedicado.** Su autor lo desaconseja.
- **Planes de pago de playit o crear cuentas por el usuario.** Si un túnel exige Premium, Shard lo dice y abre playit.gg.

## Riesgos

1. **Protocolo de playit sin documentar.** Los mensajes de `playitd --ipc stdio` y la API REST no tienen documentación oficial. Se aísla todo detrás de un trait `PlayitAgent` y se fija la versión del agente. Si playit cambia algo, solo se rompe la publicación; el servidor sigue funcionando en el equipo.
2. **Términos de playit.** El 3.1 prohíbe ir contra su documentación y el 3.4 prohíbe redistribuir el servicio «bundled». Shard no revende ni empaqueta: cada usuario usa su cuenta y el binario oficial. Igual conviene preguntarle a playit antes de publicar la función (decisión C de «Decisiones tomadas»).
3. **e4mc lo lleva una sola persona**, sin SLA ni política de privacidad (`/privacy` da 404). Se avisa y es opt-in por instancia. Si se cae, el plan B es el servidor propio.
4. **La API de descargas de BDS** es la de la página, no una documentada. Si cambia el formato, error claro y la opción de importar el zip.
5. **Mundos corruptos** por cierre brusco. Se mitiga con parada ordenada, plazo, copia antes de actualizar mods y guardián de `save-on`.
6. **Servidor expuesto.** Con lista blanca, `online-mode` y `server-ip=127.0.0.1` por defecto, lo que queda es un exploit del propio servidor o de un mod. Shard no lo arregla; sí puede mostrar la versión y avisar de las que Paper marca `UNSUPPORTED`.
7. **Bedrock en consolas.** Xbox, PlayStation y Switch no dejan agregar servidores por dirección sin trucos [VERIFICAR]. La tarjeta lo dice para no prometer de más.
8. **Bedrock en el mismo Windows.** El cliente Store quizá no pueda conectarse a un BDS en `127.0.0.1` sin la excepción de loopback [VERIFICAR con el cliente GDK actual].
9. **Memoria.** Juego y servidor en la misma máquina. Por defecto 2 GB para el servidor; avisar si el equipo tiene menos de 8 GB.
10. **e4mc publica al abrir a LAN.** Por eso el aviso antes de instalarlo.
11. **Orden de fusión.** La rama `todoterreno/mcp-paridad` cambia el contrato de `remove_content` y `restore_backup` y trae `catalog.rs`. Las partes de CLI y MCP de este plan van después de esa rama.

## Plan de PRs

Van en orden. Cada uno se puede fusionar solo y deja `main` funcionando. Ninguno necesita cuentas reales en CI: los servidores y el agente falsos usan el truco de `core/tests/lanzamiento_desacoplado.rs`, donde el binario de prueba con `harness = false` hace de juego según sus argumentos.

**1. Docs: jugar con amigos y D10**
- Alcance: este documento en `docs/jugar-con-amigos.md` y la decisión D10 en `docs/decisiones.md` (e4mc y playit de terceros, sin relay propio, EULA y secretos). También corrige la mención a Flutter de D1.
- Pruebas: ninguna.

**2. Núcleo: e4mc en un clic**
- Alcance: `lan.rs` con `lan_setup`, que usa `install_content` con el slug `e4mc` y, en Vanilla, primero copia y cambio a Fabric movido al núcleo. También `lan_link`, el evento `LanLink` y `lan_off`.
- Pruebas: Modrinth falso con e4mc, `-modern` y Fabric API; elige bien la build para 1.21.4 y 26.1; repetir no cambia nada; `--offline` falla con `offline`. Logs con la línea buena, con la misma línea en `[CHAT]`, con un dominio que no es de e4mc y con el cierre.
- Sin cuentas: todo.

**3. UI: pestaña Amigos con e4mc**
- Alcance: `InstanceTab.friends`, sus estados, el diálogo de privacidad, «Copiar invitación» con `clipboard::copy_text` y los textos en `app_es.arb` y `app_en.arb`.
- Pruebas: controlador con eventos falsos (`GameLog` con la línea de e4mc, `GameExited`) y captura de cada estado.
- Sin cuentas: todo.

**4. CLI y MCP: e4mc**
- Alcance: `shard lan …`, las herramientas `lan_setup` y `lan_link`, sus filas en el catálogo y la sección en `SKILL.md`.
- Pruebas: `cli_launch_json.rs` y `mcp.rs` con un log preparado.
- Depende de que `mcp-paridad` esté en `main`. Si no, solo las herramientas dedicadas y las filas quedan para después.

**5. Núcleo: base de servidores propios**
- Alcance: `hosting/` con `server.json`, rutas, consentimiento, errores nuevos y su tabla, supervisor `__host-run`, socket de control, parada ordenada con plazo y registro entre procesos.
- Pruebas: servidor falso que imprime `Done`, responde `list` y sale con `stop`; otro que ignora `stop` (plazo corto en el test, luego `kill_group`); arrancar sin consentimiento da `consent_required`; reiniciar el «launcher» y encontrar el servidor por `.run.json`; pid reciclado.
- Sin cuentas: todo.

**6. Núcleo: servidor Java Vanilla y Fabric**
- Alcance: descargas de la tabla de arriba, Java, mods espejo con el filtro de `environment`, `server.properties`, mundo nuevo o copiado, jugadores y copia del mundo.
- Pruebas:
  - manifiesto, JSON de versión y meta de Fabric falsos; sha1 malo da `hash_mismatch`;
  - jars falsos con `fabric.mod.json` `client`, `server`, `*` y sin campo;
  - servidor falso que responde Server List Ping (el servidor de prueba de `servers.rs`) e imprime la línea de guardado;
  - el guardián de `save-on` corre aunque falle la copia.
- Sin cuentas: todo. Antes de fusionar, una prueba a mano con un servidor real para confirmar los textos marcados [VERIFICAR].

**7. Núcleo: playit**
- Alcance: `playit/` con la descarga fijada y verificada, el trait `PlayitAgent`, la vinculación, la clave en el keyring, el agente bajo el supervisor, el túnel y la dirección, y el enmascarado.
- Pruebas:
  - binario playit falso que imprime una URL de vinculación, «entrega» una clave y anuncia una dirección;
  - `MemoryStore`; hash cambiado da `hash_mismatch` y no se ejecuta;
  - la clave de prueba no aparece en `<datos>`, en la salida `--json` ni en `ServerLog`;
  - `--offline`.
- Sin cuentas: todo lo automático. Antes de empezar, alguien con cuenta de playit prueba el agente real en una VM y apunta los mensajes IPC.

**8. UI: servidor propio de Java**
- Alcance: el bloque en «Amigos», el diálogo de crear con la casilla del EULA, la tarjeta y sus estados, «Invitar», el diálogo de playit, «Tuyo» en Servidores y el aviso al cerrar Shard.
- Pruebas: controlador con un núcleo falso; el botón «Crear» desactivado hasta marcar la casilla; capturas.
- Sin cuentas: todo.

**9. CLI y MCP: servidores y playit**
- Alcance: `shard host …` y `shard playit …`, las herramientas de la tabla y las filas del catálogo con su acceso, `confirm` o exclusión.
- Pruebas: el test del catálogo falla si falta una hoja; `start_server` sin `confirm` se rechaza; `host eula` sin terminal interactiva da `consent_required`; ninguna herramienta devuelve la clave.
- Sin cuentas: todo.

**10. Núcleo: Bedrock Dedicated Server**
- Alcance: enlace oficial después del consentimiento o importar el zip, extracción con `extract_zip_capped`, `server.properties`, `allowlist.json` por Gamertag, `list`, copia con `save hold/query/resume`, túnel UDP y `unsupported_platform` en Mac.
- Pruebas: API de enlaces falsa, también con un formato cambiado (error claro); zip falso con un `bedrock_server` falso que responde a `save query`; Content-MD5 malo; Mac da `unsupported_platform`.
- Sin cuentas: todo. Para confirmar los textos, una prueba a mano con el BDS real en Ubuntu.

**11. UI, CLI y MCP: Bedrock**
- Alcance: la pestaña «Amigos» en instancias Bedrock, con la nota de Xbox, Gamertag, dirección y puerto. `--kind bedrock` en la CLI y el MCP.
- Pruebas: como los PR 8 y 9.

**12. Paper (opcional)**
- Alcance: Fill v3 con builds `STABLE` y sha256, el User-Agent con la URL del proyecto, Java mínimo, sin mods y aviso si la versión es `UNSUPPORTED`.
- Pruebas: Fill falso con builds ALPHA y STABLE (gana el STABLE más alto); una versión sin STABLE no se ofrece.

## Fuentes

Todas consultadas el 2026-12-19.

**e4mc**
- Código, licencia MIT y formato del log y del dominio: https://github.com/vgskye/e4mc-minecraft-architectury (commit 1b58178), `QuiclimeSession.java`, `Config.java`, archivos de idioma.
- Proyecto, versiones, hashes y dependencias en Modrinth: https://api.modrinth.com/v2/project/e4mc y https://api.modrinth.com/v2/project/e4mc/version
- Formato del dominio: https://github.com/vgskye/e4mc-quiclime (`routing.rs`).
- Broker: https://broker.e4mc.link/getBestRelay
- Web y privacidad: https://e4mc.link y https://e4mc.link/privacy (404).

**playit**
- Agente, licencia BSD-2 y modo `playitd --ipc stdio`: https://github.com/playit-cloud/playit-agent y su README.
- Release v2.1.1 y sha256 de los binarios: https://api.github.com/repos/playit-cloud/playit-agent/releases/latest
- Vinculación y endpoints: https://docs.rs/playit-api-client/0.1.2/src/playit_api_client/api.rs.html y `lib.rs` del mismo paquete.
- Términos: https://playit.gg/terms
- Premium: https://playit.gg/premium
- Descargas: https://playit.gg/download

**Mojang y Microsoft**
- Manifiesto: https://piston-meta.mojang.com/mc/game/version_manifest_v2.json
- Enlaces de descarga: https://net-secondary.web.minecraft-services.net/api/v1.0/download/links
- Página de BDS: https://www.minecraft.net/en-us/download/server/bedrock
- EULA: https://www.minecraft.net/en-us/eula
- Privacidad: https://go.microsoft.com/fwlink/?LinkId=521839
- `bedrock_server_how_to.html` dentro del zip 1.26.71.1 de Linux.

**Wiki de Minecraft**
- https://minecraft.wiki/w/Tutorial:Setting_up_a_Java_Edition_server
- https://minecraft.wiki/w/Server.properties
- https://minecraft.wiki/w/Commands/save-all
- https://minecraft.wiki/w/Bedrock_Dedicated_Server

**Fabric y Paper**
- https://meta.fabricmc.net/
- https://maven.fabricmc.net/ (`.sha1` y `.sha256`)
- https://wiki.fabricmc.net/documentation:fabric_mod_json_spec
- https://fill.papermc.io/v3/projects/paper
- https://docs.papermc.io/misc/downloads-service/

**Repo de Shard** (`da7e2df`, solo lectura)
- `core/src/{servers,launch,sessions,java,net,download,backup,secrets,events,error}.rs`, `core/src/content/`
- `ui/slint/screens/{instance,servers}.slint`, `ui/src/change_version.rs`
- `docs/{decisiones,hosting,bedrock,cli-json}.md`
- `catalog.rs`, que aún no está en `main` (rama `todoterreno/mcp-paridad`).

## Verificado y supuesto

**Verificado** (en la fuente citada, el 2026-12-19):
- Licencias de e4mc y playit, versiones y hashes, endpoints de Mojang, Fabric, Paper y BDS.
- La casilla del EULA en la página de BDS.
- Los comandos `save hold/query/resume` y `save-off/save-all/save-on`.
- El código de Shard citado.

**Supuesto, marcado [VERIFICAR]:**
- El formato real de la línea de e4mc en el log y el dominio de una sesión viva.
- Los mensajes IPC de `playitd`, la URL de vinculación y si el binario nativo lee la clave de una variable de entorno.
- Los límites del plan gratis de playit y si el UDP es gratis.
- El endpoint `server/json` de Fabric.
- Los textos de `Done`, `Saved the game` y `Server started.`
- El formato de `list`.
- El comportamiento en consolas y el loopback de Windows.
- Si Xbox deja entrar a amigos en cada motor de Bedrock.

Lo de diseño que no viene de ninguna fuente también es suposición: el supervisor, `server-ip=127.0.0.1`, la lista blanca encendida y el plazo de 60 s.
