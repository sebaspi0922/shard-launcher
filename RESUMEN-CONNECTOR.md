# Resumen: Connector y CustomSkinLoader en el Doctor

## Qué quedó

PR en borrador #612, rama `doctor/connector-service-jar`: https://github.com/sebaspi0922/shard-launcher/pull/612

Sale de #609, que aún no está en `main`, y lleva `main` fusionada porque el segundo arreglo toca código de #608. Hasta que entre #609, en el PR se ven también sus commits.

1. **Sinytra Connector:** Shard ya lo reconoce en 1.x (`connectormod`) y en 2.x (`connector`), y sus mods de Fabric dejan de salir como «de otro loader».
2. **CustomSkinLoader en Forge 1.12.2:** basta con que el MANIFEST nombre su coremod. Ya no sale el aviso.

**La regla de los jar de servicio:** Forge y NeoForge arrancan antes un jar con ciertos servicios, pero no leen los mods que lleva dentro. Esos mods solo cargan si el propio jar los entrega con un servicio que busca mods. Por eso no seguí la regla entera: Shard mira dentro de un jar sin mods solo si tiene uno de esos servicios. Los demás siguen ignorados.

**Dependencias de los mods de Fabric con Connector:**

- `fabricloader` lo da Connector y `fabric-api` lo da Forgified Fabric API.
- `some-lib` y `some_lib` cuentan como el mismo mod.
- Si falta algo de verdad, sale como crítico, porque Connector para el juego. Pasa también si el pack trae la Fabric API original en vez de la de Forge.

## Qué probé

- Las pruebas con jar inventados fallan antes y pasan después. Con solo ConnectorExtras, o con Connector desactivado, siguen saliendo «missing connectormod» y los «wrong_loader_mod».
- **Jar reales:** 13 versiones de Connector (7 de 1.x y 6 de 2.x) con Forgified Fabric API y un mod de Fabric inventado: ningún aviso. CustomSkinLoader 15.0.1 en 1.12.2: ninguno.
- Pruebas de `lcore`: 1362 pasan y fallan las 2 de siempre, porque aquí todo corre como root. El banco del Doctor no empeora y Clippy no da avisos.
- Una prueba del importador de Roxy (`una_que_falla_no_deja_fuera_a_las_demas`) falló una vez y luego pasó siempre. No tiene que ver con este cambio.

## Qué falta

- No probé los packs enteros (esta máquina no llega a Modrinth) ni arranqué el juego. Conviene pasar otra vez BMC5, Fresh & Smooth, Zombie Storm 100 Days, ahznb-modpack y BMC4.
- Si un pack cambia `config/connector.json` o `config/fabric_loader_dependencies.json`, Shard no lo lee y podría dar un crítico falso en un mod de Fabric.
- CustomSkinLoader sigue dando el aviso falso en Forge 1.13 o posterior. No lo toqué para no agrandar el arreglo.
- Si falta `fabric-api` en Forge, el botón de instalar busca ese nombre y no Forgified Fabric API.

## Qué debes decidir

- Si fusionas #609 y después #612.
- Si quieres para después de la 0.2 los tres últimos puntos de «Qué falta».

CONNECTOR_FIN
