# Resumen: avisos falsos del Doctor en Better MC

## Qué quedó

PR en borrador #609, rama `doctor/nested-and-lenient-metadata`: https://github.com/sebaspi0922/shard-launcher/pull/609

1. **`betterend`:** ya se lee un `fabric.mod.json` con saltos de línea crudos dentro de un texto.
2. **`kotlinforforge`:** un jar de biblioteca cuenta ahora como un mod con su nombre de módulo, igual que en Forge, y "trae" los mods que lleva dentro.
   - Dos copias siguen saliendo como duplicadas.
   - Activar y desactivar actúa sobre el jar de afuera.
   - Los topes de lectura son los mismos.
3. **`aether`:** el aviso era falso. Fallaban solo `[1.20.1,]` y `[1.20.1-,)`, porque Shard tomaba `1.20.1-1.5.2-neoforge` como anterior a `1.20.1`. El Maven de Forge acepta todos los rangos de tu lista. Shard compara ahora esos rangos como Maven.

De paso, si hay dos copias de un mod en Forge o NeoForge, cuenta la más nueva según Maven, como en el juego.

## Qué probé

- Las pruebas con jar inventados de los tres casos fallan en `main` y pasan aquí.
- Jar real `kotlinforforge-4.12.0-all.jar`: en `main` da el crítico falso y ahora nada. En 1.21.1 avisa de que es para otro Minecraft.
- El orden de versiones coincide con el Maven real en 393 219 comparaciones al azar.
- Pruebas de `lcore`: 1336 pasan y fallan 2 porque aquí todo corre como root. El banco del Doctor pasa sin empeorar.
- Junto con #608 sobre `main`: sin conflictos, 1356 pasan y fallan las mismas 2.
- Clippy sin avisos.

## Qué falta

- No pude bajar los jar reales de Better End ni de Aether, ni los dos packs: esta máquina no llega a Modrinth. Conviene pasar otra vez BMC2 v40 y BMC4 v59. Ahí deben seguir saliendo flib, twilightforest, ftbquests, connectormod, temporalapi, terrablender y balm-fabric.
- No sé qué mod de BMC4 pide `aether` con uno de esos dos rangos.
- No arranqué el juego.
- Al actualizar un jar de biblioteca, Shard no cambia a la vez los mods que piden el viejo. Dice que ninguna versión encaja y no toca nada.

## Qué debes decidir

- Si revisas y fusionas #608 y #609. El orden da igual.
- Comparar como Maven también puede dar un crítico nuevo cuando Forge de verdad rechaza la versión. Por ejemplo, `[1.0,1.20.1]` con `1.20.1-1.5.2`. Creo que es lo correcto; dime si prefieres que ahí calle.

INCLUIDOS_FIN
