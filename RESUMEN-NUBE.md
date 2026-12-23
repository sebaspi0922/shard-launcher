# Resumen: que el Doctor ayude cuando el juego se cierra

23 de diciembre de 2026.

## Qué quedó

Seis PR contra `main`, independientes entre sí. Yo no fusioné ninguno. #622 y #626 ya se fusionaron desde la cuenta de Sebas el mismo día; los otros cuatro siguen en borrador, y a #624 y #625 les incorporé el `main` nuevo para quitar los choques.

| PR | Qué hace |
|---|---|
| #620 `doctor2/e2e-bench` | Banco nuevo: rompe un juego real, aplica el arreglo y mira si abre. Solo agrega herramientas y documentación |
| #624 `doctor2/fixes-that-work` | Que el arreglo funcione: usa el Java que instala, no repite lo ya arreglado, busca otra salida si la primera no se puede, nombra el archivo dañado |
| #625 `doctor2/exit-code` | Cierres sin informe: dice cómo se cerró el juego y no culpa a nadie |
| #626 `doctor2/fabric-languages` | Entiende a Fabric en los siete idiomas que trae, no solo en inglés |
| #621 `doctor2/next-step` | Textos nuevos en español e inglés. Cuando no sabe la causa, dice qué probar |
| #622 `doctor2/version-text` | «0.8.x» en vez de «any 0.8.x version» en español |

## Cifras

Banco nuevo: 83 casos (77 fallos y 6 instalaciones sanas). Casi todos rompen un juego real con mods reales de Modrinth, aplican el arreglo del Doctor y vuelven a abrir el juego. «Antes» es `main` sin mis cambios; «después», las cinco ramas de código juntas. Se midieron el mismo día y en el mismo tipo de máquina. Después de medir solo cambié un texto de versiones, una línea sin efecto y pruebas.

| | Ajuste, antes | Ajuste, después | Final, antes | Final, después |
|---|---:|---:|---:|---:|
| Causa correcta | 25/36 (69 %) | 35/36 (97 %) | 19/31 (61 %) | 24/31 (77 %) |
| El juego abre tras el arreglo | 14/34 (41 %) | 29/34 (85 %) | 10/28 (36 %) | 20/28 (71 %) |
| Se quedó callado | 3/36 (8 %) | 0/36 (0 %) | 3/31 (10 %) | 1/31 (3 %) |
| Culpó a un mod inocente | 2/38 (5 %) | 0/38 (0 %) | 0/34 (0 %) | 0/34 (0 %) |

La mitad final se separó antes de cambiar nada y se midió una sola vez, al terminar. Es la cifra honesta: la de ajuste sale mejor porque la usé para encontrar los fallos.

Cuentan 72 de los 83 casos: en 10 el juego abrió pese al daño y un control de Quilt no abrió (ver la decisión 2). Los mismos 11 quedan fuera antes y después. Ningún caso que antes abría dejó de abrir. Son pocos casos: uno solo mueve unos tres puntos.

## Qué se puede decir en la web sin mentir

> En nuestras pruebas con juegos reales rotos a propósito, el Doctor de Shard logró que el juego volviera a abrir en 7 de cada 10 casos que un launcher puede reparar.

La cifra es 20 de 28 (71 %), de la mitad final, y **solo vale cuando estén fusionados los cinco PR de código**: faltan #621, #624 y #625. Antes de estos cambios era 10 de 28 (36 %). También se puede decir: «y no culpó a ningún mod inocente en esas pruebas» (0 de 34).

No se puede decir «arregla cualquier cierre» ni comparar con otros launchers: a los otros los leí, no los medí.

## Qué probé

- **Juego real:** los 83 casos, antes y después, en GitHub Actions (rama `lab/doctor-e2e`).
- **Núcleo, con las cinco ramas de código juntas:** 1663 pruebas pasan y 2 fallan. Esas 2 son de carpetas sin permiso y fallan solo porque mi máquina corre como administrador; en `main` pasa igual. Clippy del núcleo, limpio.
- **Cada rama por separado:** sus pruebas del núcleo y las cuatro de textos del Doctor en la interfaz, en verde.
- **Los dos bancos viejos** no empeoran.
- **Prueba inestable que ya estaba en `main`:** `una_importacion_a_la_vez` fallaba a veces con la máquina cargada, y mis pruebas nuevas lo empeoraban. La arreglé en `fixes-that-work`: 16 de 16. Otras tres pruebas de `main` también tropiezan de vez en cuando si la máquina va sobrecargada; sin esa carga pasan. Si el CI falla por una de ellas, vuelve a lanzarlo.
- **CI de GitHub:** los seis PR pasaron en verde, en Linux y en Windows. #624 y #625 vuelven a correr porque les incorporé `main`. En macOS no corrió: hace falta ponerles la etiqueta `ci:macos`.

## Qué falta

- Si solo hay un mod y no reconoce la causa, el Doctor todavía no dice qué probar.
- En la mitad final queda un fallo sin respuesta y dos con la causa equivocada (sin culpar a un inocente).
- No abrí el juego en Windows ni en macOS: el banco corre en Linux. Los tres casos de controladores de Windows usan informes públicos: miden la causa, no el arreglo.
- En mi máquina no corrí todas las pruebas de la interfaz, ni su clippy; eso lo hace el CI. `foco_y_objetivos` no compila con el Rust de mi máquina por un archivo que ya estaba en `main`.
- Deshacer no devuelve la versión anterior del loader cuando el Doctor lo actualiza.

## Qué debes decidir tú

1. **Avisar aunque el juego salga «bien».** Forge y NeoForge muestran su pantalla de error y luego salen con código 0, así que Shard no avisa y el jugador no llega al Doctor. Es el hueco más grande que queda. No lo cambié porque es flujo.
2. **Quilt no arranca recién instalado con su librería.** Shard toma la primera versión estable de una lista que llega desordenada: instala la 0.24.0 y existe la 0.26.4. El arreglo es corto (`latest_stable` en `core/src/loader/fabric.rs`: elegir la mayor), pero no es del Doctor y ya tenía los seis PR. El Doctor ahora lo repara después del cierre.
3. **El aviso de cierre podría decir la causa** en vez de solo un código. Es cambio de pantalla.
4. **Buscar el mod culpable por mitades** solo existe en la línea de comandos. ¿Le pones un botón?

## Notas

- Sin capturas: solo cambian textos en el lugar donde el Doctor ya escribía. El PR aparte de pantallas no se hizo; el sexto cupo lo usó el arreglo de los textos de versiones que se pidió después.
- `lab/doctor-new` tiene las ramas ya juntas y los choques resueltos (son líneas vecinas). Sirve de guía al fusionar.
- Sobra la rama `doctor2/java-fix`: su cambio está en `doctor2/fixes-that-work`. No me dejó borrarla.
- No pude escribir en `sebas-cerebro`: esta sesión no tiene permiso para subir ahí.

NUBE_FIN
