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
UI no salen Contenido, Mundos, Capturas, Copias ni Doctor, ni la memoria, la JVM
o la ventana en Ajustes; hay una línea con la carpeta de los mundos y un botón
para abrirla.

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

- **Detectar**: `Get-AppxPackage -Name Microsoft.MinecraftUWP` (Preview:
  `Microsoft.MinecraftWindowsBeta`) con PowerShell, que da también la versión del
  paquete. Sin el paquete, el selector ofrece «Instalar», que abre la ficha de la
  Store (`ms-windows-store://pdp/?productid=9NBLGGH2JHXJ`).
- **Abrir** (entrega): `ShellExecuteW("minecraft:")` (`minecraft-preview:` en una
  instancia `preview`). Si Windows no lo acepta, prueba
  `shell:AppsFolder\Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game`.
- **Mundos**: `%APPDATA%\Minecraft Bedrock` (Preview: `Minecraft Bedrock Preview`),
  con una carpeta por cuenta en `Users\`.
- **Versión**: la de la Store. Elegir otra pide sideload y modo desarrollador: no se hace.
- **Sin verificar en un Windows real** (falta probarlo): el AppId `Game`, que
  `minecraft-preview:` abra Preview y el id de producto de la Store.

## CLI y MCP

```
shard bedrock engines [--json]
shard bedrock versions <motor> [--json]
shard instance create <nombre> --bedrock <motor> [--build <build>]
shard launch <instancia>
```

El MCP tiene `bedrock_engines` (con `engine`, las versiones) y `create_instance`
acepta `bedrock` y `build`. Contrato JSON en [cli-json.md](cli-json.md#bedrock).

## Capturas

`cargo test -p shard-ui --test bedrock` deja en `target/bedrock-capturas/` el
diálogo «Nueva instancia → Bedrock» con cada estado del selector de motor y el
detalle de una instancia.
