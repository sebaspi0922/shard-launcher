# Errores de la app, el comando `shard`, el MCP y los textos, antes de la 0.2.1

**PROVISIONAL.** La sesión sigue: van siete rondas de búsqueda; está en marcha la octava, con la revisión final de los seis PR completos.

## Qué quedó hasta ahora

Seis PR en borrador contra `main`, uno por tema. Nada está fusionado.

| PR | Qué arregla |
|---|---|
| [#725](https://github.com/sebaspi0922/shard-launcher/pull/725) | Fallos y guardados que no se decían |
| [#726](https://github.com/sebaspi0922/shard-launcher/pull/726) | La app muestra el estado de verdad |
| [#727](https://github.com/sebaspi0922/shard-launcher/pull/727) | Ventana, bandeja, registros y ajustes |
| [#728](https://github.com/sebaspi0922/shard-launcher/pull/728) | Explorar y contenido de las instancias |
| [#729](https://github.com/sebaspi0922/shard-launcher/pull/729) | Diálogos, menús, teclado y lector de pantalla |
| [#730](https://github.com/sebaspi0922/shard-launcher/pull/730) | El comando `shard` y el MCP |

La tabla de errores de cada uno está en su PR.

## Números hasta ahora

- Errores comprobados con una prueba que falla, por ronda: 110, 45, 25, 12, 14, 7 y 12. En las cuatro últimas, solo uno impedía jugar y ninguno perdía datos.
- Seguridad: 1, sin publicar.

## Lo que ya se sabe para fusionar

- Entre ellos hay choques, casi todos en pruebas añadidas en el mismo sitio: se quedan las dos partes.
- En `ui/src/controller.rs` (#726 y #727) los dos avisan de un juego que no abre: queda el aviso de #726, y se conserva la línea de #727 que trae la ventana al frente.
- La rama `fix/cli-and-mcp-say-what-happens` es una versión vieja de la de #730: no se fusiona.
