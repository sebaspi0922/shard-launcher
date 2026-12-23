# Resumen: el Doctor en Forge anterior a 1.13

## Qué quedó

- PR en borrador #608, rama `doctor/old-forge-manifest`: https://github.com/sebaspi0922/shard-launcher/pull/608
- Forge empezó a leer `mods.toml` en 1.13 (visto en su código). Antes de esa versión el Doctor ya no lo usa para juzgar versión, cargador ni dependencias.
- El `mcversion` de `mcmod.info` no se usa: es texto libre.
- Un mod que es solo de Forge moderno sigue avisando en 1.12.2. La señal está en su clase `@Mod`: hasta 1.12 lleva `modid` y desde 1.13 no.
- En 1.13 o más nada cambia.
- El arreglo A (`packs/size-is-a-hint`) no lo hice, porque lo lleva otra sesión. No creé ni subí nada de él.

## Qué probé

- `zume-1.2.2.jar` real: antes daba un crítico falso en 1.7.10 y 1.12.2; ahora nada. En 1.13.2 y 1.20.6 sigue avisando, como debe.
- Pruebas de `lcore`: pasan 48 de los 49 grupos, con el banco del Doctor. En el otro pasan 1290 y fallan 2, que quitan permisos a una carpeta y aquí todo corre como root. Como usuario normal esas 2 pasan, y también fallan como root sin mi cambio.
- Junto con #601, #602, #603 y #604: sin conflictos, 1309 pasan y fallan las mismas 2. Esos cuatro ya están en `main` y #608 sigue sin conflictos.
- Clippy sin avisos.

## Qué falta

- No pude bajar los jar reales de `entityculling` ni `SpartanShields`: esta máquina no llega a Modrinth. Los rehíce en las pruebas con los datos de tu encargo.
- No arranqué el juego.
- Un mod moderno sin clase `@Mod`, o con restos de un coremod, no avisa en Forge viejo: no hay señal fiable.
- Aparte: las pruebas de `ui/` no compilan todas con Rust 1.97 por `ui/tests/contraste/medidor.rs:448`. Ya pasa en `main` y no lo toqué.

## Qué debes decidir

- Si revisas y fusionas #608.
- Si te vale que ese último tipo de mod se quede sin aviso.

NUBE_FIN
