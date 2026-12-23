# Resumen de la nube: deuda técnica (#435)

Revisé todas las casillas abiertas de #435 contra `main` y busqué errores parecidos en `core/`. Los que hacían perder datos o dejaban el juego roto, y se podían arreglar sin cambiar la app, están arreglados. Quedan pendientes otros menores y varias decisiones tuyas. No fusioné nada ni toqué issues, `main` ni el Doctor.

## Lo primero: una rama sin subir

`fix/restore-keeps-worlds` está terminada y probada, pero el permiso automático de la sesión rechazó subirla y no lo intenté por otro camino. **Solo existe en la máquina de la nube**, así que se pierde si la máquina desaparece. Arregla lo más grave que encontré:

- Restaurar «solo mundos» borraba los mundos que la copia no guarda (por ejemplo, una carpeta acabada en `.tmp`).
- Si abrías el juego mientras se restauraba, Shard le cambiaba la carpeta por debajo.
- Cerrar Shard a mitad dejaba el mundo viejo con la versión nueva.
- Un deshacer cortado dejaba la instancia sin mods.

Si das permiso, la subo y abro su PR, que sería el octavo.

## Qué quedó: 7 PR en borrador

Son independientes: cada uno entra solo en `main`.

| PR | Qué arregla |
|---|---|
| #627 | Con el disco lleno, Shard decía «guardado» y dejaba los ajustes o la instancia cortados |
| #628 | Con dos Shard abiertos, el último en guardar borraba lo del otro (ajustes, instancias, cuentas, servidores, contenido) |
| #629 | Copias de seguridad que se perdían o dejaban de estar fijadas |
| #630 | Dos juegos abiertos a la vez en la misma instancia; borrar una instancia mientras se prepara |
| #631 | Instalaciones cortadas o hechas dos veces a la vez, que dejaban el juego roto |
| #632 | La app borraba tus fotos de fondo o perdía ajustes al cerrar |
| #633 | Solo pruebas, herramientas y documentos |

Sin PR, por el máximo de 8: `fix/server-stop-saves` (subida). Un servidor propio que se quedó sin vigilante se cerraba sin guardar el mundo. Solo cambia Linux y macOS.

Al juntar todo, dos ramas chocan con #628 en `core/src/instance.rs`:

- #630: solo chocan pruebas; se quedan las dos.
- `fix/restore-keeps-worlds`: una línea; se queda el bloque de #628 con `if check_game && instance.game != saved.game {`.

## Qué probé

- **Cada arreglo** tiene una prueba que falla sin él y pasa con él. Una segunda revisión quitó los arreglos y lo volvió a comprobar.
- **Todas las ramas juntas** sobre el `main` de hoy: pasan todas las pruebas del núcleo menos dos. Esas dos (`borrar_con_papelera_inaccesible…` e `id_libre_con_instancias_inaccesibles…`) también fallan en `main` aquí, porque la máquina corre como root.
- **Interfaz con todo junto**: pasan las 337 pruebas internas y los 13 grupos que elegí de las partes tocadas. Los demás los corre la CI.
- **CI de los PR**: los siete en verde, en Linux y Windows, y sin conflictos con `main`. La CI de macOS se salta en los PR.

**No probé:** macOS (nada), Windows más allá de la CI, la app real en una pantalla, Forge o Java descargados de verdad (la red de aquí no deja), ni un corte de luz real.

## Casillas de #435

- **Ya arregladas en `main`, se pueden marcar:** #249, #325, #396 y la de `props_tareas`.
- **Se pueden marcar al fusionar los PR:** #207 (#630), #250 (#633), #256 (#628 y #632), #265 (#628 y #630), #278 (#633), #333 (#630 y #633).
- **Arregladas solo en parte:** #251, #260, #268, #269, #290, #296, #304, #314, #358, #373, #379, #387, #407, #415; y #381 y #412 con la rama sin subir.
- **Del Doctor, no las toqué:** #153, #154, #291, #294, #315 y un punto de #301.
- **Solo limpieza, sin daño para el usuario:** #261, #284, #292, #293, #301, #303, #339, #352, #357, #360, #363, #389, #395, #408, #409, #411, #416.
- **Esperan decisión:** #306, #319, #378, #410.
- **Errores reales que siguen:** #348 y #382 (abajo).

## Qué falta

Reproducidos, sin arreglar. Sus pruebas están en `nube/repro/` de esta rama:

- Actualizador (#382): dos Shard que actualizan a la vez comparten el archivo temporal y puede ganar la versión más vieja.
- Tareas canceladas que se quedan como «en curso» (#348).
- Una web de error guardada como lista de versiones de Forge.
- Dos instalaciones de Horizon a la vez, o el mismo modpack dos veces.
- Importar de Prism o ATLauncher se salta instancias sin decirlo.
- Menores: `servers.json` pierde campos que no conoce, `server.properties` en Latin-1, un jar con nombre raro, un datapack enlazado, la renovación de la cuenta Shard y borrar con la papelera en otro disco.
- Sin confirmar: la sesión de Microsoft quizá no cabe en el llavero de Windows. Hace falta un Windows real.

## Qué debes decidir

1. **¿Subo `fix/restore-keeps-worlds`?** Recomiendo que sí.
2. **Firmas de los commits.** Unos 40 commits subidos llevan, además de OpenBot, dos líneas de Claude, una con el nombre del modelo. No es lo que pediste. Quitarlas exige reescribir ramas ya subidas y no lo hice. Al fusionar con «squash» puedes borrarlas.
3. **Jugar durante una copia (#373).** Hoy se puede abrir el juego mientras se hace una copia. ¿Se impide, se espera o se avisa?
4. **Copia de un Shard más nuevo (#412).** Si no se entiende su versión, hoy restaura los mods y deja la versión actual sin decirlo. ¿Se rechaza o se avisa?
5. **Copias de antes de instalar (#415).** Nunca se borran solas y ocupan disco. ¿Se podan? ¿Y deben retrasar la copia programada?
6. **Restos de restauraciones cortadas (#381).** Las carpetas `game.old-…` se quedan para siempre, porque pueden tener el único mundo bueno. ¿Se borran algún día?
7. **Avisos en la CLI y el MCP.** ¿Dicen que el juego se cerró por un fallo (#407) o que una descarga no se pudo comprobar (#410)? Cambia su salida.
8. **Límites que elegí yo.** Al cerrar, la app espera hasta 2 segundos a que se guarde. Una partida calculada solo por fechas no suma si pasa de 30 días.
9. **Menores:** instancias viejas llamadas `con` o `aux` (#306), caracteres raros en `--json` (#319), nombres `.disabled` raros (#378), idioma de los nombres de las copias, memoria de iconos (#261), avisar cuando una copia deja fuera un mundo, e importar de `.minecraft` el perfil «última versión».

No leí el repo `sebas-cerebro`: esta sesión solo tiene acceso a `shard-launcher`.

NUBE_FIN
