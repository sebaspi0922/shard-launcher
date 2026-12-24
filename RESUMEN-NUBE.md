# Maratón de modpacks: resumen

24 de diciembre de 2026. 60 modpacks de los más descargados de Modrinth, instalados y abiertos de verdad en GitHub Actions: los 60 en Linux y 12 de ellos también en Windows. En total, 180 daños planeados.

**En corto:** Shard instala 59 de 60 packs. El Doctor suele conseguir que el juego vuelva a abrir, pero todavía toca mods que no tienen la culpa. Aconsejo no publicar la cifra hasta bajar eso.

## Resultados

La muestra se escribió antes de abrir nada y se partió en dos. La mitad de **ajuste** sirvió para corregir el Doctor. La mitad **final** solo para medir: es la honesta.

**Packs sin tocar, en Linux (Shard con los arreglos)**

| | |
|---|---|
| Se instalan | 59 de 60 |
| Llegan al menú tal como vienen | 53 de 60 |
| Tiempo hasta el menú (mediana) | 26 s |
| Memoria máxima (mediana) | 2,8 GB |

**El Doctor, en Linux**

| | Final, antes | **Final, ahora** | Ajuste, antes | Ajuste, ahora |
|---|---|---|---|---|
| Daños que impedían abrir el juego | 65 | **69** | 60 | 66 |
| Causa correcta | 63 % | **68 %** (47) | 58 % | 83 % |
| Mod correcto | 60 % | **75 %** (38 de 51) | 70 % | 96 % |
| Ofrece un arreglo | 97 % | **100 %** | 87 % | 97 % |
| El juego abre después | 72 % | **84 %** (58) | 67 % | 85 % (56) |
| La primera respuesta acusa a un inocente | 20 % | **19 %** (13) | 22 % | 5 % |
| Alguna respuesta acusa o toca a un inocente | 55 % | **57 %** (39) | 43 % | 17 % |
| Packs sanos con un mod acusado | 13 de 26 | **10 de 26** | 8 de 26 | 1 de 27 |

«Antes» es Shard con el PR #620 y los suyos, sin estos arreglos. Entre las dos medidas también corregí fallos del laboratorio, por eso ahora hay más casos. Con los mismos 63 casos de la mitad final, «abre después» pasa de 46 a 52.

**En la mitad final el Doctor abre más juegos, pero no acusa ni toca menos mods inocentes.** La gran mejora en la mitad de ajuste no se repite con packs nuevos.

**La mitad final por tipo de daño**

| Daño | Causa correcta | Abre después |
|---|---|---|
| Java equivocado | 9 de 11 | 11 de 11 |
| Jar dañado | 3 de 9 | 9 de 9 |
| Dependencia quitada | 7 de 9 | 8 de 9 |
| Mod de otro loader | 7 de 8 | 7 de 8 |
| Versión equivocada | 4 de 8 | 7 de 8 |
| Poca memoria | 5 de 7 | 6 de 7 |
| Dos mods incompatibles | 7 de 8 | 5 de 8 |
| Configuración cortada | 5 de 9 | 5 de 9 |

**Windows** (un daño por pack, muy pocos para dar un porcentaje): se instalan 12 de 12 y abren 10. De 9 daños que impedían abrir, el juego volvió a abrir en 7.

## La cifra

Frase exacta, solo cuando los PR de abajo estén en una versión publicada:

> Dañamos a propósito 27 de los modpacks más descargados de Modrinth. De los 69 casos en que el juego dejó de abrir, en 58 (84 %) volvió al menú con el arreglo del Doctor. En más de la mitad de los 69, el arreglo también cambió o desactivó algún mod que no tenía la culpa.

**No quites la última parte.** En 37 de los 69 casos cambió o desactivó un mod inocente. El juego abrió sin tocar a ninguno en 29 de 69 (42 %). No cuento como inocentes a los mods que dependen del dañado.

Límites:

- Son daños hechos por nosotros, no fallos de jugadores.
- «Abre» es llegar al menú. No se entró en ningún mundo.
- Abrir no es quedar como antes: en más o menos la mitad de los 58, el pack acabó con menos mods activos.
- Es Linux con pantalla virtual. El margen del 84 % va, más o menos, de 73 % a 94 %.
- Es Shard con los 13 PR juntos, todavía sin fusionar. El último commit de #661, que solo afecta a Forge antiguo, se midió solo en esos 7 packs.
- No se puede decir «sin acusaciones falsas» ni «encuentra siempre la causa».

Casos aparte: de los 180 daños, 135 impidieron abrir el juego, 30 no lo impidieron (con hasta tres intentos) y 15 no se pudieron hacer, porque 5 packs no llegan a abrir:

- `fps`: un archivo de Modrinth no coincide con el hash que declara el pack. Shard hace bien en rechazarlo.
- `better-mc-fabric-bmc2` y `better-mc-forge-bmc4`: piden descargar mods a mano.
- `immersed-with-shaders` y `spunky-pvp-plus`: no funcionan con la pantalla virtual del laboratorio.

Otros dos no abren tal como vienen, pero sí después del Doctor: `the-pixelmon-modpack` y `zombie-invade-100-days`.

## Errores hallados y sus PR

Los 13 están en borrador, cada uno con una prueba que falla antes y pasa después.

| PR | Qué corrige en el Doctor |
|---|---|
| #659 | Tomaba por fallo unas líneas que Forge antiguo escribe siempre |
| #661 | No leía qué mod falta en Forge antiguo, y decía que lo instalado no cargaba |
| #662 | Culpaba al mod equivocado en los fallos de Mixin |
| #663 | Usaba el informe de cierre de la partida anterior |
| #664 | Con Connector, acusaba a mods de Fabric que NeoForge se salta |
| #665 | Culpaba a un mod cuando Java era demasiado nuevo para el juego |
| #666 | No reponía bien una biblioteca dañada |
| #667 | No entendía «cualquier versión de Java anterior a la 16» |
| #668 | Comparaba mal las versiones que acaban en guion |
| #669 | No tenía en cuenta las dependencias que el pack cambia en Fabric |
| #670 | Culpaba a Java por una parte opcional de un mod |
| #671 | Pedía mods que ya venían dentro de otro |
| #672 | Daba por perdidos paquetes de recursos que traen los mods |

En la instalación de packs no hallé ningún error de Shard.

## Qué probé

- En cada rama: pruebas del Doctor, su banco, textos en inglés y clippy de la biblioteca y los programas, todo en verde. Con `--all-targets`, como pide CONTRIBUTING, clippy se para en dos avisos de `core/tests/cli.rs` que ya están en `main`. CI: los 13 PR en verde en Linux y Windows. La parte de macOS se la salta en estos PR.
- Con las 13 juntas: 1487 pruebas pasan y 2 fallan aquí. Esas 2 dependen de permisos que el usuario root se salta; como usuario normal pasan.
- Miré las capturas de los packs sin tocar y las de después del arreglo. Una de la mitad de ajuste contaba como abierta y no lo era; ya está descontada, antes y ahora.
- Una revisión aparte recalculó todos los números. Halló un fallo en mi medidor que escondía 3 casos con inocentes tocados; ya está corregido.

## Qué falta

- **Lo primero: los mods sanos acusados.** En 10 de los 26 packs sanos de la mitad final el Doctor avisa sobre algún mod y propone un arreglo. En los daños de esos 10 packs están 28 de los 39 casos con un inocente acusado o tocado. No sé la causa: no he mirado esos casos para no estropear la medida.
- Sodium + VulkanMod y Embeddium + Rubidium: desactiva mods uno tras otro sin llegar al culpable.
- `optimized-fps`: instala la dependencia que falta, pero en una versión que pide otro mod más nuevo.
- Configuraciones cortadas cuyo registro no nombra el archivo.
- No probé macOS, entrar en un mundo ni servidores.

## Qué debe decidir Sebas

1. **¿Revisar y fusionar los 13 PR?** Se juntan sin conflictos entre ellos (rama `lab/marathon-fixes`).
2. **¿Otra ronda antes de publicar la cifra?** Lo aconsejo. Se abre la mitad final para corregir las acusaciones falsas y se mide con los otros 40 packs que ya están fijados en `tools/modpack-lab`.
3. **¿Fusionar el laboratorio en `main`** o dejarlo en su rama?

A mano:

- Los 13 PR llevan al pie «Generated by Claude Code». La herramienta de GitHub de la nube lo pone sola y lo volvió a poner cuando lo quité. Hay que borrarlo desde la web.
- `lab/modpack-marathon` tiene 3 commits con autor «Claude»: dos vienen del PR #620 y uno es una fusión mía del principio. Los demás van a nombre de sebaspi. No los reescribí para no forzar la rama.
- Se puede borrar la rama `fix/doctor-damaged-jar-name`: su arreglo está rehecho en #666 y no tuve permiso para hacerlo.

## Cómo repetirlo

En la rama `lab/modpack-marathon`, cambia `tools/modpack-marathon/lab.json` (qué versión de Shard y qué packs) y haz push. Son de 2 a 3 horas con 6 máquinas. Después:

```sh
python3 tools/modpack-marathon/results.py fetch <número de la corrida> salida
python3 tools/modpack-marathon/summary.py salida/<etiqueta>-linux --half final
```

- Muestra: `tools/modpack-marathon/plan.json`. Reglas y criterios: el `README.md` de esa carpeta.
- Corridas: 51495292886 (antes), 51521884893 (con los arreglos) y 51538775576. La última repite los 7 packs de Forge antiguo con un arreglo más, y para ellos sustituye a la segunda.
- Registros de cada caso, sin nombres ni rutas personales: `marathon-logs/`, en esta rama. Los de la mitad final van aparte.

## Anotado por honradez

- Vi algunos datos de la mitad final antes de tiempo: diagnósticos de 7 packs, el registro de uno de ellos y los de los dos packs que no van con la pantalla virtual. Una revisión automática abrió los de otros dos. Ninguna regla salió de ahí, y descarté una sugerencia que venía de uno de ellos.
- No leí ni escribí en `sebas-cerebro`: esta sesión solo tiene acceso a este repo.

NUBE_FIN
