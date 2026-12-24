# Botón «Copiar» en el aviso del .deb (PR #643)

**Commit final:** `3c98b5b56c38572797881ab5dba871db40bef182` en `package/deb`. El PR sigue en borrador y sin fusionar.

**Qué cambió.** El aviso de versión nueva del `.deb` tiene un botón «Copiar» / «Copy» que copia el comando `sudo apt install ./Shard-<versión>-linux-x86_64.deb`. El comando pasó a tener su propia línea, porque con el botón al lado quedaba cortado en la ventana más pequeña. Hay dos textos nuevos: el nombre del botón para lectores de pantalla y el mensaje de que no se pudo copiar.

## Qué se probó

| Prueba | Resultado |
|---|---|
| [Laboratorio](https://github.com/sebaspi0922/shard-launcher/actions/runs/51491903264) en Debian 12 y 13, Ubuntu 22.04, 24.04 y 26.04, sobre el commit final | Bien. En cada uno, un clic real en el botón dejó el comando exacto en el portapapeles (es y en), y ese texto actualizó el paquete con Shard abierto |
| Debian 11 | apt lo rechaza, como debe |
| CI del PR en el commit final | Todo en verde |
| Pruebas de UI, en local | 557 pasan, sin el contraste, que pasó en el CI |
| Pruebas del núcleo, en local | 1721 pasan y 2 fallan porque la máquina corre como root. Las dos pasan en el CI |
| rustfmt en los archivos cambiados y comprobaciones de textos | Bien |
| clippy | Nada en lo que cambia esta rama. Da 3 errores que ya están en `main`: 1 en `ui/tests/contraste/medidor.rs` y 2 en `core/tests/cli.rs` |

Las pruebas nuevas cubren el texto copiado, que los demás paquetes no lleven el botón, que un fallo del portapapeles no diga «Copiado», el teclado y que todo quepa a 1280 × 720 y 960 × 600 en los dos idiomas. Se rompió a propósito el código de cinco formas (texto copiado, mensaje de fallo, botón fuera de su sitio dos veces, comando cortado) y las pruebas fallaron en las cinco.

## Qué no se probó

- El botón en un escritorio Wayland. El laboratorio abre Shard en Wayland, pero el clic es en X11.
- Un lector de pantalla real: solo se comprobó el nombre, el tipo de control y la acción que ofrece.
- El flujo completo de paquetes (`release.yml`) no se repitió: su última prueba es anterior a este botón y a la última unión con `main`.
- `main` avanzó después con #624. Se une sin conflictos, pero el laboratorio no lo incluye.

## El punto más débil

En Linux el texto copiado vive mientras viva Shard. Si alguien copia, cierra Shard y luego pega, puede no quedar nada, según el escritorio. El aviso no lo dice. Actualizar con Shard abierto funciona.

## Qué queda para Sebas

- **Borrar a mano el pie de firma del PR.** La conexión con GitHub lo vuelve a poner al final de la descripción cada vez que se edita. Los commits no llevan firmas.
- La imagen de antes y después está en esta rama. Si se borra la rama, conviene adjuntarla antes al PR.
- Fusionar después de publicar la 0.2.0.

DEB-COPIAR-LISTO
