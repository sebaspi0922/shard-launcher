# Instancias Bedrock

Shard abre Minecraft Bedrock con un **motor** externo: el juego de la Microsoft
Store en Windows, [BedrockOnLinux](https://github.com/Wyze3306/BedrockOnLinux)
en Linux, [Blockintosh](https://blockintosh.multision.dev) en macOS y, con la
licencia de Android, [mcpelauncher](https://mcpelauncher.readthedocs.io) en Linux
y macOS. Es el mismo modelo de «puente» que [Horizon](horizon.md): Shard no
incluye ni redistribuye nada.

## Lo que Shard nunca hace

- No guarda cuentas de Xbox ni de Google: cada motor hace su propio login.
- No descarga el juego ni lo modifica. No activa la inyección de DLL, LeviLamina
  ni BetterRTX de los motores, y en Windows no hace sideload ni toca el exe.
- En la vía Android no baja la APK ni aplica módulos de compatibilidad: solo abre
  la app que el usuario ya instaló.

## La instancia

Es un `LoaderKind` más (`loader: "bedrock"`):

| Campo | Valor |
| --- | --- |
| `game.loader_version` | el motor: `windows_store`, `bedrock_on_linux`, `blockintosh` o `mcpelauncher` |
| `game.mc` | `latest` (la que tenga el motor), `preview` o una build si el motor deja elegir |

No tiene Java, `game/` ni mods: los mundos viven donde los guarda el motor. En la
UI no salen Mundos, Capturas, Copias ni Doctor, ni la memoria, la JVM o la ventana
en Ajustes; hay una línea con la carpeta de los mundos y un botón para abrirla. La
pestaña Contenido es la de Bedrock (ver [Contenido](#contenido)).

## Dos formas de abrir

- **Proceso propio** (BedrockOnLinux): Shard ve el PID, el log y el código de
  salida, y cuenta el tiempo de juego, como con Java.
- **Entrega** (Store, Blockintosh, mcpelauncher): Shard abre el juego y deja de
  seguirlo. Para la UI y la CLI es una partida que empieza y termina enseguida
  (código 0, 0 s); se anota `last_played`, no el tiempo de juego.

## Motores

| | Windows Store | BedrockOnLinux | Blockintosh | mcpelauncher |
| --- | --- | --- | --- | --- |
| Sistema | Windows | Linux | macOS | Linux, macOS |
| Elegir versión | No | Sí | En su app | En su app |
| Cuenta | La de Windows o Xbox | Su login Microsoft | Su login Microsoft | Su login de Google Play |
| Probado con | — | 3.0.2 | 0.7.1 | 1.8.8 |

Si la versión detectada de un motor es de otra serie mayor que la probada, Shard
avisa (`version_warning`) y deja intentar igual.

## Windows: Microsoft Store

- **Detectar**: una sola llamada a PowerShell, `Get-AppxPackage -Name
  Microsoft.MinecraftUWP,Microsoft.MinecraftWindowsBeta`, que da el nombre, la versión
  y la `InstallLocation` de cada paquete. Minecraft y Preview son dos paquetes y dos
  fichas de la Store, y una instancia usa el suyo: `preview` abre Preview y las demás,
  Minecraft. Si falta su canal, abrir falla con `invalid_input` y la ficha de ese canal:

  | Canal | Paquete | Ficha |
  |---|---|---|
  | Minecraft | `Microsoft.MinecraftUWP` | `ms-windows-store://pdp/?productid=9NBLGGH2JHXJ` |
  | Preview | `Microsoft.MinecraftWindowsBeta` | `ms-windows-store://pdp/?productid=9P5X4QVLC2XR` |

  Un paquete registrado con `InstallLocation` vacía o que no existe (instalación
  rota, o en una unidad quitada) cuenta como no instalado: `engines status` avisa
  que hay que reinstalarlo desde la Store (campo `version_warning`).
- **Dónde vive el juego**: en `C:\XboxGames\<juego>\Content` (la carpeta se puede
  mover a otra unidad), no en `WindowsApps`. El exe va cifrado: Shard no lo toca.
- **Versión**: la del paquete, tal cual la da Windows, sin interpretarla (el formato
  del GDK no está verificado). En `detected`, `version` es la de Minecraft y
  `preview_version` (solo si Preview está instalado) la de Preview; si solo está
  Preview, `version` es `null`.
- **Abrir** (entrega): `ShellExecuteW("minecraft:")` (`minecraft-preview:` en una
  instancia `preview`). Si Windows no lo acepta, prueba
  `shell:AppsFolder\Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game`.
- **Mundos**: `%APPDATA%\Minecraft Bedrock` (Preview: `Minecraft Bedrock Preview`),
  con una carpeta por cuenta en `Users\`.
- **Versión**: la de la Store. Elegir otra pide sideload y modo desarrollador: no se hace.
- **Sin verificar en un Windows real** (falta probarlo): el AppId `Game`, que
  `minecraft-preview:` abra Preview (con los dos instalados la asociación del
  protocolo puede ser ambigua), el formato de `Version`, que `InstallLocation` salga
  vacía en una instalación rota y los dos ids de producto de la Store.

## Linux: BedrockOnLinux

Probado con la 3.0.2 (`--version`, `versions`, `doctor` en una máquina real, sin
iniciar sesión ni abrir el juego).

- **Detectar**, por orden: `bedrock-on-linux` en el `PATH`, el Flatpak
  `io.github.wyze3306.BedrockOnLinux` (`flatpak info`) y el AppImage que instala
  Shard en `bedrock/engines/bol/BedrockOnLinux.AppImage`. La versión sale de
  `--version` (`BedrockOnLinux 3.0.2`).
- **Instalar** (`shard bedrock install bedrock_on_linux` o «Instalar»): baja el
  AppImage de la última release estable de GitHub y lo comprueba contra
  `BedrockOnLinux-<v>-SHA256SUMS`. Ese archivo no va firmado: la confianza es la de
  HTTPS de GitHub, como la primera descarga de cualquiera. Después el AppImage se
  actualiza solo.
- **Versiones**: `versions --beta`, solo las ediciones `release` y `preview`. No
  tiene salida JSON: se lee el texto (cabecera `Nombre  (--mc <id>)` y una build por
  línea, con `installed` si ya está).
- **Lanzar** (proceso propio): `bedrock-on-linux play`, con stdout y stderr al log
  de Shard. Con `preview` o una build, antes `setup --mc <release|preview>
  [--version <build>]`, que la deja elegida (puede bajarla: pide la cuenta enlazada
  en BoL). En un Flatpak, `flatpak run io.github.wyze3306.BedrockOnLinux …`.
- **Perfil**: el Default de BoL, con su cuenta y sus mundos. Un perfil por
  instancia (`--profile`) pide crearlo e iniciar sesión otra vez: queda para después.
- **Mundos**: `<datos>/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock`
  (`~/.local/share/bedrock-on-linux`, o `~/.var/app/<id>/data/bedrock-on-linux` en Flatpak).
- **Nunca** llama a `inject`, `betterrtx` ni a LeviLamina.
- Si Shard corre como Flatpak no ve el BoL del sistema (haría falta `flatpak-spawn --host`).

## macOS: Blockintosh

- **Detectar**: `Blockintosh.app` en `/Applications` o `~/Applications`, o por su
  bundle id `dev.bedrockonmacos.launcher` con `mdfind`. La versión es
  `CFBundleShortVersionString` del `Info.plist` (con `plutil`).
- **Instalar** (`shard bedrock install blockintosh` o «Instalar»): lee el feed de
  Sparkle (`updates/appcast.xml`; `appcast-intel.xml` en Intel), baja el zip de la
  versión más nueva y comprueba su firma Ed25519 (`sparkle:edSignature`) con la clave
  de `sparkle-public-key.txt`, que va dentro de Shard. La firma es del archivo
  entero, así que el zip (~900 MB) se tiene en memoria mientras se comprueba. Después
  lo abre con `ditto` en `/Applications` (o `~/Applications`) y Sparkle lo actualiza.
- **Lanzar** (entrega): `open -b dev.bedrockonmacos.launcher`. Blockintosh elige la
  versión y la cuenta; no tiene CLI ni URL scheme, y su `launcher_service.py` es
  interno, así que no se usa.
- **Mundos y contenido**: los guarda Blockintosh por perfil; Shard no sabe dónde.

## Android: mcpelauncher (Linux) y mcpelauncher-swift (macOS)

Solo se detecta y se abre lo que el usuario ya instaló. Shard no baja la APK, no
aplica los módulos de compatibilidad de mcpelauncher, no toca la protección PairIP
y no llama a `mcpelauncher-client` directo. Siempre muestra el aviso de que va
atrasado respecto al juego (Realms y servidores nuevos pueden no entrar).

- **Detectar en Linux**: el Flatpak `io.mrarm.mcpelauncher` (con su versión, por
  `flatpak info`), `mcpelauncher-ui-qt` en el `PATH` o un AppImage con
  «mcpelauncher» en el nombre en `~/Applications` o `~/.local/bin`. La UI no tiene
  `--version`, así que fuera del Flatpak se ve sin versión.
- **Detectar en macOS**: `Minecraft Bedrock Launcher.app` (mcpelauncher-swift) en
  `/Applications` o `~/Applications`. Numera aparte (0.x), así que no se compara
  con la 1.8.8 de Linux.
- **Lanzar** (entrega): `flatpak run io.mrarm.mcpelauncher`, el programa o el
  AppImage sin esperar a que cierre; en macOS, `open -a`.
- **Mundos** (Linux): `~/.local/share/mcpelauncher/games/com.mojang/minecraftWorlds`
  (Flatpak: `~/.var/app/io.mrarm.mcpelauncher/data/mcpelauncher/games/com.mojang/…`).
  No verificado con el juego instalado.
- **Instalar**: «Cómo instalar» abre la guía de mcpelauncher (en macOS, la de
  mcpelauncher-swift).

## Contenido

Shard instala en la instancia lo que ya está en disco (`.mcpack`, `.mcaddon`,
`.mcworld`, `.mctemplate`, o un `.zip` que traiga eso dentro) o lo que baja de
CurseForge (ver abajo), con la misma instalación. Con el juego abierto falla: Shard lo
sabe en BedrockOnLinux (proceso propio); con los motores de entrega no puede saberlo, así
que **cierra el juego antes**.

### Desde CurseForge

- CurseForge necesita **tu clave** de la API (`shard settings set-curseforge-key`, la misma que
  para Java). Sin ella, buscar e instalar dan `curseforge_key_missing`.
- Bedrock es otro juego en la API (`gameId` 78022; Java es 432). Shard ofrece tres clases:
  add-ons (4984), texturas (6929) y mapas o mundos (6913). Los scripts y las skins no, por
  ahora. La búsqueda no filtra por versión ni por loader.
- Las versiones de un proyecto son sus archivos disponibles (`isAvailable`) con extensión
  `.mcpack`, `.mcaddon`, `.mcworld`, `.mctemplate` o `.zip`, el más nuevo primero. Un
  proyecto que no es de Bedrock da `invalid_input`.
- Instalar baja el archivo a una carpeta temporal en `<datos>/cache/` (comprobando el
  SHA-1 que da la API), lo instala como un archivo local y borra la carpeta, también si
  algo falla. Antes de bajar nada comprueba todos los proyectos pedidos.
- Si la API no da `downloadUrl`, el autor no deja bajarlo desde otras apps: Shard no arma la
  URL del CDN a mano (como hace en Java). Da `invalid_input` con la página del proyecto:
  bájalo ahí e impórtalo con `shard content import`.
- Nada de la API se guarda en disco (condiciones de uso de CurseForge, 3.1(e)).
- MCPEDL no tiene API: baja el archivo de su web e impórtalo con `shard content import`.

### En la UI

- Explorar busca en la edición de la instancia de destino; sin destino, unos chips (Java,
  Bedrock, Horizon) eligen la edición y Shard recuerda la última (`content_edition` en
  `ui.json`). En Bedrock: CurseForge, add-ons, texturas y mundos, sin filtro de versión ni
  de loader. Sin clave, un estado vacío dice dónde ponerla. La ficha deja activar el pack
  en un mundo (opcional) y, si el autor no deja bajar un archivo, lo dice con un botón a
  su página.
- La pestaña Contenido de la instancia lista packs, mundos y plantillas
  (`bedrock_list_content`), con su tipo y los mundos donde está activo cada pack. Un menú
  por fila activa o desactiva el pack en cada mundo; «Quitar» pide confirmación y avisa de
  que no queda copia (los mundos se borran desde el juego, y lo de Marketplace no se toca);
  «Importar archivo» instala un archivo local y «Añadir» abre Explorar en Bedrock.
- Con Blockintosh, y con mcpelauncher en macOS (`EngineId::installs_content`), la pestaña
  explica que el contenido se importa desde la app del motor.
- Si el motor aún no tiene carpeta de datos (una instancia que nunca se abrió;
  `Core::bedrock_data_folder_missing`), la pestaña pide abrir el juego una vez, y
  importar o instalar lo dicen en su aviso en vez del error genérico.

Cada motor guarda el contenido en dos carpetas `com.mojang`:

| Motor | Packs (`behavior_packs/`, `resource_packs/`, `skin_packs/`) | Mundos y plantillas (`minecraftWorlds/`, `world_templates/`) |
| --- | --- | --- |
| Microsoft Store | `%APPDATA%\Minecraft Bedrock\Users\Shared\games\com.mojang` | `…\Users\<id>\games\com.mojang` |
| BedrockOnLinux | lo mismo, dentro del prefijo de Wine (ver arriba) | lo mismo |
| mcpelauncher (Linux) | `<datos>/mcpelauncher/games/com.mojang` | la misma |
| Blockintosh, mcpelauncher en macOS | no soportado | no soportado |

- `<id>` es la cuenta cuyo `minecraftpe/options.txt` se tocó más recientemente. Si
  no hay ninguna, o no existe la carpeta de datos del motor, Shard pide abrir el
  juego una vez e iniciar sesión.
- Blockintosh guarda el contenido por perfil, cada uno con su prefijo de Wine, y Shard
  no sabe cuál usa la instancia (`scripts/launcher_profiles.py` de
  `multision/BedrockOnMacOS`). En macOS tampoco se escribe en mcpelauncher. En los dos casos
  la orden da `invalid_input` y dice que se importe desde la app del motor.
- Un archivo con `level.dat` y `db/` (en la raíz o dentro de una sola carpeta) es un
  mundo, y una plantilla si es `.mctemplate` o su manifiesto es `world_template`. Si
  no, cada `manifest.json` es un pack: `resources` va a `resource_packs`;
  `data`, `script` y `client_data` a `behavior_packs`; `skin_pack` a `skin_packs`. Un
  `.mcaddon` puede traer `.mcpack` dentro (hasta dos niveles).
- Un pack se instala en `<nombre>_<8 primeros del uuid>`. Si ya hay uno con el mismo
  uuid, una versión mayor lo reemplaza y la misma o menor no toca nada («ya
  instalado»). Un mundo recibe un id nuevo de 12 caracteres.
- El zip se extrae a una carpeta temporal junto al destino y se renombra al final.
  Se rechazan las rutas con `..`, los enlaces simbólicos y los archivos de más de
  50 000 entradas o 4 GiB descomprimidos (contando los anidados).
- Los packs de Marketplace (con un `contents.json` cifrado, o sin manifiesto legible) no
  se instalan ni se borran: se listan como `marketplace`. Un `contents.json` en JSON
  normal, como el de los packs de Mojang, no cuenta. Una plantilla sin `manifest.json`
  se rechaza.
- Al reemplazar un pack por una versión mayor, los mundos donde ya estaba activo pasan a
  la versión nueva.
- `--world <mundo>` (carpeta o nombre exacto de `levelname.txt`) deja los packs
  activos en ese mundo, con sus dependencias instaladas: añade o actualiza su
  entrada en `world_behavior_packs.json` o `world_resource_packs.json` y conserva las
  demás. Si ese archivo existe y no es una lista, da error y no lo toca.
  Shard no toca los experimentos de `level.dat`: si el pack pide uno, se activa desde el
  juego.
- Quitar borra el pack (o la plantilla) y su entrada en los mundos. Los mundos no se
  borran desde Shard: el juego ya tiene su botón.

## CLI y MCP

```
shard bedrock engines [--json]
shard bedrock versions <motor> [--json]
shard bedrock install <motor> [--json]
shard engines status --edition bedrock [--json]
shard engines install <motor> [--json]
shard instance create <nombre> --edition bedrock [--engine <motor>] [--build <build>]
shard instance list --edition bedrock
shard launch <instancia>
shard launch --edition bedrock
shard content search <texto> --edition bedrock [--type addon|texture|world] [--sort …] [--limit N] [--offset N]
shard content versions <proyecto> --edition bedrock
shard content install <instancia> <proyecto>… [--version <fileId>] [--world <mundo>] [--dry-run]
shard content import <instancia> <archivo> [--world <mundo>]
shard content list <instancia>
shard content enable|disable <instancia> <id> --world <mundo>
shard content remove <instancia> <id>
```

Sin `--engine` se usa el motor del sistema (`bedrock::default_engine`): Windows,
Microsoft Store; Linux, BedrockOnLinux; macOS, Blockintosh. La vía Android
(mcpelauncher) hay que pedirla. `--bedrock <motor>` sigue valiendo como alias de
`--edition bedrock --engine <motor>`. `launch --edition bedrock` abre la instancia
Bedrock jugada más recientemente.

`engines status` e `install` dan lo mismo que `bedrock engines|install`, con los
motores de Horizon en la misma lista. El MCP tiene `engines_status` (con `engine`, las versiones
que deja elegir ese motor), `install_engine`, `create_instance`
(`edition: "bedrock"`, `engine`, `build`; `bedrock` sigue valiendo),
`list_instances` con `edition` y `launch_instance`. Para el contenido, `instance_details` (su
`content`), `import_content`, `remove_content` (con `confirm: true`) y `set_content_enabled`
(con `world`) sirven también en Java y Horizon. Lo demás de la CLI de Bedrock (`bedrock
versions`, `content list`…) va por `find_command` y `run_command`.
`content search` y `versions` con `--instance` de una instancia Bedrock usan Bedrock sin
`--edition`; `content install` con una instancia Bedrock usa CurseForge. En el MCP,
`search_content` acepta `edition` (con una `instance` Bedrock la deduce) e
`install_content` con una instancia Bedrock instala de CurseForge (con `world`).
Contrato JSON en [cli-json.md](cli-json.md#bedrock).

## Capturas

`cargo test -p shard-ui --test bedrock` deja en `target/bedrock-capturas/` el
diálogo «Nueva instancia → Bedrock» con cada estado del selector de motor y el
detalle de una instancia.
