**Beta.** Novedades: el Doctor arregla problemas en un clic, llegan las instancias Horizon y la interfaz se adapta a cualquier pantalla.

## Qué trae

- **Doctor en un clic.** El botón **Identificar y arreglar** revisa tus mods, resource packs y shaders: los reconoce, avisa de versiones incompatibles y dependencias que faltan, lee el informe de crash para señalar el mod culpable y, si hace falta, prueba a desactivar mods por mitades hasta dar con el que rompe el juego. Antes de cambiar nada hace una copia de seguridad, y puedes deshacerlo.
- **Instancias Horizon.** Crea una instancia Horizon desde Shard, que descarga y mantiene al día su versión, y gestiona sus resource packs y shaders desde la misma ventana.
- **Interfaz adaptable.** Shard se ve bien desde una laptop de 1366×768 hasta monitores 4K y ultrawide, con escala de 100 a 200 %: la barra lateral se pliega y las cuadrículas cambian de columnas.
- **Para asistentes de IA.** La herramienta de línea de comandos `shard` incluye `shard mcp` y una skill (`shard skill install`) para que un asistente pueda ver por qué crashea una instancia o actualizarla con copia de seguridad. Por ahora la línea de comandos se compila desde el código fuente; no viene en estos paquetes.
- **Arreglos.** Restaurar una copia de seguridad recupera también los ajustes de Java, una comprobación interrumpida del Doctor ya no deja mods desactivados, menos avisos falsos del Doctor, la instalación de modpacks por enlace descarga una sola vez, y el aviso de versión nueva en Windows y macOS abre el paquete correcto.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.1.2-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`. Si ya tienes el AppImage de la 0.1.1, Shard se actualiza solo desde el aviso.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app no tiene firma Developer ID ni notarización. Haz clic derecho en Shard y elige **Abrir**; si se bloquea, habilita solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y vuelve a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).
