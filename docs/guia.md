# Primeros pasos con Shard

## Instalar

Descarga el paquete de tu sistema en [Releases](https://github.com/sebaspi0922/shard-launcher/releases). En los nombres, `<v>` indica la versión.

| Sistema | Qué hacer |
| --- | --- |
| Linux x86_64 | Dale permiso de ejecución a `Shard-<v>-linux-x86_64.AppImage` y ábrelo. También puedes extraer `Shard-<v>-linux-x86_64.tar.gz` y ejecutar `shard-ui`. |
| Windows x86_64 | Abre `Shard-<v>-windows-x86_64-setup.exe`. El instalador funciona sin permisos de administrador. Para usar la versión portátil, extrae `Shard-<v>-windows-x86_64.zip` y abre `shard-ui.exe`. Si aparece [SmartScreen](releases.md#windows-smartscreen), comprueba el origen del archivo antes de elegir **Más información → Ejecutar de todas formas**. |
| macOS Intel o Apple Silicon | Abre `Shard-<v>-macos-universal.dmg` y arrastra Shard a Aplicaciones. Si [Gatekeeper](releases.md#macos-gatekeeper) bloquea el primer arranque, en macOS 15 o posterior busca **Abrir igualmente** en **Ajustes del Sistema → Privacidad y seguridad**. Hasta macOS 14, haz clic derecho en Shard y elige **Abrir** dos veces. |

## Crear tu primera instancia

1. En el asistente, elige el idioma y pulsa **Empezar**. Si encuentra otro launcher y prefieres empezar de cero, pulsa **Ahora no**.
2. Añade una cuenta. Para jugar en solitario puedes usar una cuenta offline. Para servidores que verifican la cuenta, usa Microsoft. Pulsa **Siguiente** y luego **Ir a Shard**.
3. Abre **Instancias → Nueva instancia**. Escribe un nombre, por ejemplo `Bosque`, y elige la versión de Minecraft.
4. Para empezar sin mods, elige **Vanilla** en **Loader** y pulsa **Crear**. En la tarjeta de la instancia, pulsa **Jugar**.

Si quieres usar **Fabric**, selecciónalo en **Loader** como en este ejemplo.

![Nueva instancia con Minecraft 1.21.5 y Fabric](capturas/guia/crear.webp)

## Navegar con el teclado

- **Tab** lleva a la opción activa del raíl o de las pestañas. **↑** y **↓** cambian de sección en el raíl. **←** y **→** cambian de pestaña. **Inicio** y **Fin** van a los extremos.
- En las listas, pulsa **Tab** para entrar y usa las flechas para recorrer las tarjetas o filas. **Intro** abre la selección. En **Instancias**, pulsa **Tab** desde la tarjeta para llegar a **Jugar**.

## Usar el Doctor si el juego se cierra

Abre la instancia y elige **Más opciones (…) → Diagnosticar**. El Doctor analiza los registros, los mods y los ajustes. Lee la propuesta antes de pulsar **Aplicar arreglo**. En la captura, por ejemplo, desactivaría `sodium-extra`.

**Identificar y arreglar** prepara un plan. Revisa las acciones. Si decides aplicarlas, Shard guarda primero una copia de la instancia. **Deshacer** devuelve de esa copia los mods y los ajustes. Los mundos no se tocan.

![Informe del Doctor con diagnósticos y propuestas de arreglo](capturas/guia/doctor.webp)

## Probar Horizon

Horizon es un cliente de Minecraft escrito en Rust. Trae su propia versión del juego. Para jugar necesitas una cuenta de Microsoft con Minecraft: Java Edition.

En **Nueva instancia**, elige **Horizon** como loader. En **Build**, elige una compilación instalada o **La más reciente**. Admite paquetes de recursos y shaders `.hshader`. Los mods de Java son incompatibles.

## Usar la terminal y MCP

Los cinco paquetes incluyen `shard`. Ninguno lo añade al PATH. Consulta [dónde está el ejecutable](releases.md#el-cli). Si ya lo tienes en el PATH, prueba estos comandos con una instancia llamada `Bosque`.

```sh
shard --help
shard instance list
shard doctor Bosque
shard --json instance list
```

El comando `shard doctor` acepta el nombre o el identificador de la instancia. Para procesar los resultados desde un programa, usa [`--json`](cli-json.md).

En tu cliente MCP configura `shard` como comando y `mcp` como único argumento. Si el cliente no encuentra el ejecutable, indica la ruta completa. El servidor MCP se comunica por la entrada y la salida estándar (stdio). Pide al cliente que liste tus instancias con `list_instances`. Después puede pasar uno de los identificadores a `diagnose` en el campo `instance`.
