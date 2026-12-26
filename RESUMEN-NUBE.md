# 300 modpacks: resumen

25 y 26 de diciembre de 2026. 300 modpacks populares de Modrinth, sin tocar, instalados y abiertos en GitHub Actions: los 300 en Linux y 30 de ellos también en Windows. Esta vez no se paró en el menú: se entró a un mundo y se aguantó un minuto.

**En corto:** en los 100 packs guardados para el final, Shard con mis arreglos instala los 100 y entra al mundo en 92. Con `main` son 99 y 91. **La mejora grande está en el Doctor:** los packs sanos con un mod acusado bajan de 25 a 16, y en 14 de esos 16 la acusación es cierta. Hay 6 PR en borrador para revisar.

## Resultados

La lista, con versión y hash, se escribió en el repo antes de abrir nada y no cambió. Ninguno estuvo en los 60 de la otra vez. 200 fueron de **trabajo** (se miran y se corrige) y 100 de **medición final** (se juegan una vez y después no se corrige nada).

**Linux**

| | Trabajo, `main` | Trabajo, con arreglos | Final, `main` | **Final, con arreglos** |
|---|---|---|---|---|
| Packs | 200 | 200 | 100 | **100** |
| Se instalan | 189 | 194 | 99 | **100** |
| Llegan al menú | 168 | 172 | 92 | **93** |
| Entran al mundo, un minuto | 164 | 168 | 91 | **92** |
| Sanos con un mod acusado | 34 | 17 | 25 | **16** |
| De esos, con alguna acusación falsa | sin contar | 2, corregidas después | 12 | **2** |

**Windows** (muy pocos para dar un porcentaje)

| | Trabajo, `main` | Trabajo, con arreglos | Final, `main` | **Final, con arreglos** |
|---|---|---|---|---|
| Packs | 20 | 20 | 10 | **10** |
| Se instalan | 20 | 20 | 9 | **9** |
| Llegan al menú | 19 | 19 | 8 | **8** |
| Entran al mundo, un minuto | 18 | 18 | 8 | **8** |
| Sanos con un mod acusado | 7 | 1, cierta | 6 | **4, ciertas** |

- Ningún pack que funcionaba dejó de funcionar, y ninguno sano recibió una acusación nueva.
- En la mitad de trabajo, la primera pasada dio 160 menús y 147 mundos. La diferencia hasta 168 y 164 eran fallos del laboratorio, no de Shard.
- Tiempos medianos de la medición final con los arreglos: instalar 8 s (sin contar que Java ya estaba en la máquina), menú 27 s, mundo 49 s. Memoria máxima 3,5 GB.
- **Cuando un pack de trabajo no abre**, el arreglo del Doctor lo consigue en 12 de 24; antes en 7 de 24. En la medición final, en 3 de los 4 que traen mods incompatibles, igual que con `main`.

**Medición final por cargador instalado** (Linux, con arreglos): Fabric 47 de 51, Forge 29 de 32, NeoForge 13 de 14, Quilt 3 de 3. Hay menos Quilt y NeoForge de lo planeado, porque 13 packs que Modrinth anuncia para ellos instalan Fabric.

## La cifra

Frase exacta, solo cuando los 6 PR estén en una versión publicada:

> Probamos 100 modpacks populares de Modrinth que no habíamos usado para corregir Shard. Se instalaron los 100, y en 92 entramos a un mundo y aguantamos un minuto.

Límites:

- El mundo es nuevo, salvo en los packs que traen el suyo y no dejan crear otro.
- Es Linux, con pantalla virtual y sin tarjeta gráfica, el 25 de diciembre de 2026. El margen del 92 % va, más o menos, de 85 % a 96 %.
- Es una muestra por descargas (de 9.000 a 1,2 millones), no todo Modrinth. No incluye CurseForge.
- «Un minuto» es entrar y quedarse quieto. No se probó jugar de verdad, ni servidores, ni macOS.
- Dos de los 92 (`onepie` y `peojecteavaritiacreate`) se cerraron dos veces y entraron a la tercera. Con `main` entraron a la primera, con los mismos archivos: es azar del pack.
- La medición final usó `main` en d15f5b85 (la primera pasada de trabajo, 7cbb9e49). No incluye #734 (de dónde se baja Java) ni #735.
- **No se puede decir** «el Doctor nunca acusa en falso»: quedan 2 casos en 92.

**Los 8 que no entraron:** 4 son culpa del pack, 1 de una biblioteca que Shard descarga de Mojang y en 3 el laboratorio no supo seguir (dos packs hacen una pregunta en una ventana y uno cambia el botón de crear mundo). Una persona probablemente entraría en esos 3, pero los cuento como fallo.

## Fallos por causa

| De quién | Causa | Packs |
|---|---|---|
| **Shard, corregido** | El índice repite un archivo o usa barras de Windows (#717) | 5 de trabajo y `conquest-reforged-modpack` |
| **Shard, sin corregir** | En Linux, la biblioteca de ventanas GLFW 3.3.1 que Mojang da para Minecraft 1.19.2 y 1.20.1 se cierra con packs muy grandes | `versatile`, `bcg`; en parte `rl-craft` y `elysium-days` |
| **Shard o el pack, sin corregir** | En Windows, un archivo con `:` en el nombre impide instalar todo el pack | `pvp-client` |
| **El pack, al instalar** | Archivo que no coincide con su hash, archivo dañado o cargador que no existe | 6 de trabajo |
| **El pack, al abrir** | Mods que faltan, chocan o piden otra versión | 22 de trabajo y 4 de la final |
| **Laboratorio** | Pantalla virtual, cursores, botones cambiados por mods | Corregidos en trabajo, menos `osmp`; 3 en la final |

De esos 22 packs de trabajo, 4 solo fallan en Linux. La explicación de cada uno está en `tools/modpacks-300/CAUSES.md`, en la rama `lab/modpacks-300`, y el resultado de cada pack en `RESULTS.md`, en la misma carpeta.

## Los PR, en orden de fusión

Los 6 están en borrador, con el CI en verde y una prueba que falla antes y pasa después. Son independientes; el orden es por cuántos packs arreglan.

| PR | Qué corrige |
|---|---|
| #717 | Packs que no se instalaban por un archivo repetido o por barras de Windows |
| #719 | El Doctor leía mal lo que pide cada mod: acusaba a mods que el cargador había aceptado |
| #720 | El Doctor acusaba a mods de una partida que ya había entrado a un mundo |
| #721 | El Doctor culpaba por avisos sin importancia, en vez de por el error que cerró el juego |
| #723 | Con Forge antiguo, no decía qué dos archivos son el mismo mod |
| #724 | Desactivaba mods sanos cuando lo viejo era Forge 1.19.4 |

**Ojo con #732**, de otra sesión: choca en dos sitios pequeños.

- `core/src/content/modpack.rs`: quédate con `let mut planned: Vec<(String, MrFile)>` y con `for mut f in index_files(index.files)?`.
- `core/src/doctor/metadata.rs`: quédate con el bucle de #719 (`off_platform` y `never_loads`) y con la función `is_off_platform` de #732.

Con el `main` de hoy y los demás PR del Doctor y de los packs se juntan sin conflictos.

## Qué probé

- Cada PR: sus pruebas, las del Doctor, su banco con las mismas tablas que `main`, textos en inglés y clippy, todo en verde.
- Los 6 juntos sobre el `main` de hoy: 1720 pruebas pasan y 3 fallan aquí. Esas 3 son de permisos, que el usuario root se salta; ya fallaban sin mis cambios.
- Los 6 juntos en partidas reales: las tablas de arriba.
- Otro contexto intentó desmentir cada causa antes de corregir. Varias cambiaron y alguna se descartó.
- Hallazgos de seguridad: 0.

## Qué falta

Errores del Doctor que vi y no corregí. Los dos primeros salieron en la medición final, cuando ya no se podía tocar nada:

- Dice que `CustomWindowTitle` es de otro cargador, y dentro trae su versión de NeoForge (`xplus-periotable-modpack-neoforge`).
- Mira una versión vieja de Cloth Config que va dentro de otro mod, y no la que se carga (`cabricality`). Sale como crítico.
- Da por dañada una configuración sana si el nombre del mod aparece en cualquier parte del registro (`ctb`, `rl-craft`, `elysium-days`).
- Ofrece borrar `options.txt` y `servers.dat` cuando el mod Default Options solo los nombra (`castcrafter-ca13-mische`).
- Si Forge da varios sospechosos, solo lee el primero (`osmp`).
- Al actualizar el cargador salta a la versión más nueva, y a veces ofrece una que no existe.

No probé macOS, servidores ni la interfaz. Tampoco encontré la causa completa de `elysium-days`.

## Qué debe decidir Sebas

1. **¿Fusionar los 6 PR antes de la 0.2.1?** Lo aconsejo, en el orden de la tabla.
2. **¿Cambiar la biblioteca GLFW en Linux por la 3.3.2?** Cambia lo que Shard descarga, por eso no lo hice. Con ella, `versatile` y `bcg` pasan de cerrarse siempre a entrar al mundo. No salva a `rl-craft` ni a `elysium-days`.
3. **¿Qué hacer con un nombre de archivo imposible en Windows?** Se puede cambiar el nombre, saltar ese archivo con un aviso o seguir rechazando el pack.
4. **¿Seguir rechazando el pack entero si un archivo no coincide con su hash?** Pasa en 4 packs. Es lo seguro, y yo lo dejaría así con un mensaje más claro.
5. **¿Otra ronda para las acusaciones que quedan?** Los dos primeros errores de «Qué falta» quitarían las 2 falsas de la medición final, pero esos 100 packs ya no servirían para medir.

A mano:

- Los 6 PR llevan al pie «Generated by Claude Code». Lo pone la plataforma, y lo volvió a poner cuando lo quité. Hay que borrarlo desde la web. Los commits no llevan firmas.
- Las ramas `lab/modpacks-300` y `lab/modpacks-300-fixes` (los 6 juntos) no se fusionan.

## Cómo repetirlo

En `lab/modpacks-300`, cambia `tools/modpacks-300/lab.json` (qué versión de Shard y qué packs) y haz push. La medición final tardó unas 5 horas, porque cede las máquinas al CI. Reglas y criterios: el `README.md` de esa carpeta. Corridas de la final: 51835103100, 51852560717 y 51866203829.

## Anotado por honradez

- No abrí ningún resultado de la medición final hasta tener los cuatro grupos completos. Después no corregí nada.
- GitHub perdió dos máquinas con el mismo grupo de packs, una en cada lado. Los últimos 4 los pedí de uno en uno, sin cambiar el laboratorio.
- En la mitad de trabajo no repetí los 200 dos veces. La columna «con arreglos» junta la primera pasada con la repetición de los packs que fallaron o tenían acusaciones. La columna «`main`» descuenta solo los 5 packs que se instalan gracias a #717.
- 40 de los 300 ya estaban en una lista anterior del repo (`modpack-lab`), pero nunca se habían abierto.
- No leí ni escribí en `sebas-cerebro`: esta sesión solo tiene acceso a este repo.

NUBE_FIN
