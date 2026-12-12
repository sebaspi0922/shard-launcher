**Beta.** Novedades: el visor 3D de skins se ve limpio, el Doctor habla tu idioma y casi toda la app se maneja con el teclado.

## Qué trae

- **Visor de skins.** La capa exterior (chaqueta, mangas y pantalón) ya no deja ver líneas de la capa interior por debajo.
- **Doctor en inglés.** Si eliges English en la interfaz, el informe, el plan de acciones, las propuestas de arreglo y sus resultados salen en inglés, también las versiones que pide cada mod.
- **Teclado.** Las flechas recorren el raíl, las pestañas y los filtros, e Inicio y Fin van a los extremos. Tab llega a cada tarjeta y fila, las flechas cambian de una a otra, e Intro abre la instancia, el proyecto, el mundo o el servidor.
- **Guía de uso.** Nueva guía en la documentación: instalar Shard, crear tu primera instancia, usar el Doctor y probar Horizon.

## Descargas

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.1.4-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`. Si ya tienes el AppImage de una versión anterior, Shard se actualiza solo desde el aviso.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app no tiene firma Developer ID ni notarización. Haz clic derecho en Shard y elige **Abrir**; si se bloquea, habilita solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y vuelve a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).
