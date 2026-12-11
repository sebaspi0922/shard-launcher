**Beta.** Novedades: la línea de comandos `shard` viene en todos los paquetes, Shard gasta mucha menos CPU, y se usa mejor con teclado y en Linux.

## Qué trae

- **`shard` incluido.** Cada paquete trae la herramienta de línea de comandos `shard`, de la misma versión que la app. En el AppImage se usa con `Shard-0.1.3-linux-x86_64.AppImage --cli <orden>` o con un enlace llamado `shard`. No se añade sola al PATH.
- **Menos CPU.** El fondo animado pasa de ~32 % a ~8 % de CPU en reposo y se detiene del todo si la ventana no tiene foco o está oculta. Shard abre un 11 % más rápido.
- **Teclado.** Tab recorre botones, casillas, interruptores y desplegables con un anillo de foco visible, Intro y Espacio los activan, y Esc cierra diálogos, paneles y menús.
- **Linux.** El texto ya no sale cortado al abrir con escala de UI (HiDPI), el lector de pantalla Orca lee los campos por su nombre, la ventana y el autoarranque llevan su icono, y el AppImage arranca en sistemas mínimos: si faltan bibliotecas gráficas te dice qué paquete instalar.
- **Errores claros.** Sin red, con certificados rotos, con el disco lleno o sin permisos, Shard dice qué pasó y qué hacer en lugar de un error genérico.
- **Seguridad y arreglos.** El Doctor ya no puede borrar archivos fuera de la instancia, un ZIP malicioso no puede escribir fuera de su carpeta en Windows, los datos de mundo dañados ya no rompen la lectura, las descargas interrumpidas no dejan archivos a medias, y reparar una instancia también rehace el loader y los assets.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.1.3-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`. Si ya tienes el AppImage de una versión anterior, Shard se actualiza solo desde el aviso.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app no tiene firma Developer ID ni notarización. Haz clic derecho en Shard y elige **Abrir**; si se bloquea, habilita solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y vuelve a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).
