**Beta.** Shard todavía está en pruebas: puede tener fallos y cambiar entre versiones.

Novedad: Shard avisa cuando sale una versión nueva. En Linux, el AppImage se actualiza solo desde el aviso (descarga, comprueba la firma y se reinicia). En Windows, macOS y con el `.tar.gz`, el aviso enlaza la descarga.

- **Linux x86_64**. Descarga el AppImage y dale permiso de ejecución con `chmod +x Shard-0.1.1-linux-x86_64.AppImage`. También puedes descomprimir el `.tar.gz` y ejecutar `shard-ui`.
- **Windows x86_64**. Descarga el instalador o extrae el ZIP y ejecuta `shard-ui.exe`. Si SmartScreen muestra un aviso, selecciona **Más información → Ejecutar de todas formas**.
- **macOS Intel y Apple Silicon**. Abre el DMG y arrastra Shard a Aplicaciones. La app carece de firma Developer ID y de notarización. Si Gatekeeper permite la opción, haz clic derecho en Shard y elige **Abrir**. Si se bloquea, puedes habilitar solo esta copia con `xattr -dr com.apple.quarantine /Applications/Shard.app` y volver a abrirla.

Los paquetes se compilan en GitHub Actions. Puedes comprobar su integridad con `SHA256SUMS.txt`, y cada paquete trae su firma minisign (`.minisig`, clave en `tools/release/minisign.pub`).
