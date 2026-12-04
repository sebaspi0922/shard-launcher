# Banco de pruebas del doctor

Mide qué tan bien acierta el doctor (`core/src/doctor/`) sobre crashes reales. Sirve para juzgar con números las fases 2 a 4 (prevención antes de lanzar, bisección y botón «Identificar y arreglar»).

```sh
cargo test -p lcore --test doctor_bench -- --nocapture   # tabla en la terminal
# informe completo: target/tmp/doctor-bench/informe.md e informe.json
DOCTOR_BENCH_ACTUALIZAR=1 cargo test -p lcore --test doctor_bench   # nueva línea base
```

La CI (`.github/workflows/doctor-bench.yml`, Linux, Windows y macOS) falla si la causa, el culpable o el arreglo bajan respecto a `core/tests/doctor_corpus/linea-base.json`, en el total o en los reservados, o si suben los falsos positivos. Otro test revisa que el corpus no tenga rutas de usuario, UUID, tokens, correos ni IP.

## Corpus

`core/tests/doctor_corpus/<caso>/` tiene `latest.log`, `crash-report.txt` o `hs_err.log`, además de `instancia.json` (MC, loader, memoria, argumentos JVM y mods con archivo e id) y `esperado.json` (causa, culpable, arreglo y origen).

| Fuente | Fabric | Quilt | Forge | NeoForge | Total |
|---|---:|---:|---:|---:|---:|
| Generados con Shard (`gen-*`) | 25 | 4 | 8 | 9 | 46 |
| Issues de GitHub (`gh-*`) | 5 | 3 | 10 | 6 | 24 |
| Sintéticos | – | – | – | – | 0 |

Por versión hay 31 casos de 1.20.x, 29 de 1.21.x y 10 de 26.x. Siete casos son controles sanos (`kind: "sano"`): el juego arranca, así que el doctor acierta si no avisa de nada grave.

- **Generados.** `tools/doctor-corpus/generar.py` arma instancias rotas con el CLI (`--data-dir` aparte y cuenta offline), las lanza en Xvfb y guarda los logs pasados por `anonimizar.py`. Cada caso está descrito en `tools/doctor-corpus/casos.json`, y su `esperado.json` sale de cómo se armó el caso, no de lo que diga el doctor. Varios casos no hicieron lo que se buscaba y se reetiquetaron mirando el log del loader:
  - Fabric, Quilt y NeoForge cargan la versión más nueva de un mod duplicado y Minecraft ignora un `options.txt` con basura: esos casos quedaron como controles sanos.
  - `-Xmx256M` choca con el `-Xms512M` de Shard y la JVM no arranca.
  - JEI reciente pide `mezz_config`.
- **GitHub.** Son issues cerrados donde el mantenedor confirmó la causa. La URL y la confirmación están en `esperado.json` (`url`, `nota`).
- **Reservados.** `tools/doctor-corpus/reservar.py` aparta 14 casos de 70 (20 %) ordenando por el hash del nombre. Esos casos no se miraron al ajustar reglas.

## Métricas

Las métricas se calculan sobre el primer diagnóstico que no sea `info`:

- **Causa (top-1):** su `kind` es el esperado o uno de `tambien`.
- **Culpable:** apunta al mod esperado, por id o por archivo. Solo cuenta en los casos que tienen un culpable.
- **Arreglo:** el `FixAction` es del tipo esperado. Solo cuenta en los casos que tienen un arreglo.
- **Falsos positivos:** el diagnóstico es equivocado y tiene confianza ≥ 70.
- **Desconocido:** sale `unknown_crash` o no sale nada en un caso que no es sano.

## Resultados

| Conjunto | Casos | Causa | Culpable | Arreglo | Falsos positivos | Desconocido |
|---|---:|---:|---:|---:|---:|---:|
| **Línea base** (doctor original) | | | | | | |
| Todos | 70 | 55,7 % | 27,9 % | 16,7 % | 4,3 % | 25,7 % |
| Ajuste | 56 | 60,7 % | 25,7 % | 13,0 % | 3,6 % | 23,2 % |
| Reservados | 14 | 35,7 % | 37,5 % | 28,6 % | 7,1 % | 35,7 % |
| **Con los arreglos baratos** | | | | | | |
| Todos | 70 | 78,6 % | 58,1 % | 43,3 % | 1,4 % | 15,7 % |
| Ajuste | 56 | 83,9 % | 60,0 % | 43,5 % | 0,0 % | 12,5 % |
| Reservados | 14 | 57,1 % | 50,0 % | 42,9 % | 7,1 % | 28,6 % |
| **5b-2: metadatos y versión correcta de Modrinth** | | | | | | |
| Todos | 70 | 78,6 % | 58,1 % | 63,3 % | 1,4 % | 15,7 % |
| Ajuste | 56 | 83,9 % | 60,0 % | 67,4 % | 0,0 % | 12,5 % |
| Reservados | 14 | 57,1 % | 50,0 % | 50,0 % | 7,1 % | 28,6 % |
| **5b-3: reglas con evidencia y dueño de la clase** | | | | | | |
| Todos | 70 | 81,4 % | 62,8 % | 66,7 % | 1,4 % | 10,0 % |
| Ajuste | 56 | 85,7 % | 62,9 % | 69,6 % | 0,0 % | 7,1 % |
| Reservados | 14 | 64,3 % | 62,5 % | 57,1 % | 7,1 % | 21,4 % |

Por fuente, después de los arreglos: los casos generados aciertan la causa un 93,5 % y los de GitHub un 50,0 %. Los casos de GitHub son más difíciles: packs de cientos de mods, crashes dentro del código de un mod y drivers.

### Qué se arregló (commit «arreglos baratos de reglas»)

Son reglas que ya existían y fallaban con mensajes reales de los loaders actuales. No se añadió ninguna regla nueva sacada del corpus:

- En Fabric, `requires … of 'OpenJDK…' (java)` se leía como una dependencia de mod y ahora da Java incompatible con `InstallJava`.
- Cuando un mod pide otra versión de `minecraft` o del loader, el culpable pasa a ser ese mod (antes salía «minecraft») y se propone desactivarlo. Las demás dependencias que le falten a ese mod ya no tapan la causa.
- En Forge 1.20.x se lee el formato `Failure message: Mod X requires Y … / Currently, Y is …`. Antes solo daba «Forge rechazó algunos mods».
- En Fabric se leen las líneas `breaks` (`is incompatible with … yet a conflicting version is present`), que es el caso real de Sodium 0.9.4-beta.2 con Iris 1.11.7 en 26.3, y el mensaje nuevo `Incompatible mods found!`.
- En Quilt se lee `Duplicate mandatory mod ids [x]`.
- En la JVM, un `-Xmx` menor que el `-Xms` del launcher ahora propone quitar ese `-Xmx`. Si la JVM no reconoce una opción que el usuario no puso (`-p`, `UseBASE64Intrinsics`), la causa es una Java antigua (Java 8 con Forge 1.20 o con Fabric 0.20) y no los argumentos.
- Los jars que el loader salta por ser de otro loader («Skipping jar… is a Fabric mod», «Found N non-fabric mods») se avisan aunque no haya crash, porque el juego arranca sin ese mod.
- El mensaje `OpenGL is not supported` de 26.x y los marcos `net.optifine.` en la traza.

## Backlog: fallos que quedan

Las cifras son casos. «(R)» marca los reservados.

### Falta el arreglo (para la fase 4)

El doctor acierta la causa, pero no hay un `FixAction` que la resuelva.

- **`install_dependency` (10).** Falta Fabric API, Sodium, QSL, Balm o mezz_config. Es el hueco más grande: el doctor ya sabe qué mod falta, pero no puede instalarlo. Afecta a `gen-*-falta-*`, `gen-*-iris-sin-sodium` y `gen-{forge,neoforge}-*-memoria-256`.
- **`update_mod` (3).** Un mod en una versión que no encaja con otro: `iris-con-sodium-viejo`, `sodium-iris-caso-real` (R) y `gh-neoforge-26.3-sodium-desfasado-mixin` (R).
- **`update_driver` (2).** El driver de la GPU u OpenGL: `gh-fabric-26.3-opengl-no-disponible-iris` y `gh-neoforge-1.21.1-intel-xe-driver-voidscape`.

### Culpable equivocado (8)

- **Jar cortado en Forge y NeoForge (2):** `gen-forge-1.20.1-jar-cortado` y `gen-neoforge-1.21.1-jar-cortado`. El log no dice qué jar es (`zip END header not found`). Hace falta abrir cada jar o comparar su hash, que es trabajo de la fase 2.
- **Mixin con Sinytra Connector o varios mods (2):** `gh-neoforge-1.21.1-sodium-leaf-culling-connector` y `gh-quilt-1.20.6-sodium-vulkanmod-mixin`. El doctor señala el mod cuyo mixin falla, pero el culpable es el que lo choca. Hace falta leer el `mixin target` o la bisección de la fase 3.
- **Mod compilado para otra Java (1):** `gh-fabric-1.21.1-mod-compilado-java25`. El error es de Java, pero el arreglo es actualizar ese mod; el doctor no saca el mod de la traza.
- **Varios (3):**
  - `gh-fabric-26.1.2-dependencia-fabric-erronea`: el culpable es el mod que declara mal la dependencia.
  - `gh-neoforge-1.21.1-alltheleaks-verifyerror-jei`: el `VerifyError` señala la clase y no el mod que la modifica.
  - `gh-neoforge-1.21.1-sable-ticking-entity`: el id de la entidad no coincide con el archivo del mod.

### Falla la regla (9)

La regla existe, pero no reconoce este caso.

- **`wrong_loader_mod` (2):** `gen-forge-1.20.1-mod-de-fabric` y `gh-forge-…-inventorymanagement-connector`. Forge 1.20.1 salta el jar de Fabric sin decir nada, y con Connector el mod sí carga. La fase 2 debería leer los metadatos (`fabric.mod.json` o `mods.toml`) antes de lanzar.
- **`java_version_mismatch` (2):**
  - `gh-fabric-1.21.10-immediatelyfast-java25`: el crash con Java 25 no deja huella clara en el log.
  - `gh-forge-1.20.1-java8-con-embeddium` (R).
- **`mixin_crash_known` (1, R):** `gen-fabric-1.20.1-mixin-sodium-forzado`.
- **`dependency_version_mismatch` (1):** `gh-fabric-1.20.1-create-sodium-0.5.8-desfasado`. Un `ClassNotFoundException` de la API de Sodium: Create pide una Sodium más nueva, pero no lo declara.
- **`loader_install_broken` (1):** `gh-forge-1.20.1-forge-processor-hash-mismatch`, fallo del instalador de Forge (hash de un procesador).
- **Confunde `duplicate_mods` con `missing_dependency` (1, R):** `gen-forge-1.20.1-jei-duplicado`. Forge informa primero de que falta `mezz_config` y no llega a decir que hay dos JEI. La fase 2 lo vería antes de lanzar.
- **Confunde `forge_dependency_version_mismatch` con `missing_dependency` (1, R):** `gh-forge-1.20.1-nvidium-requiere-sodium-0.5.8`.

### Falta la regla (6)

Son causas que hoy no tienen ningún `kind`.

- **`incompatible_mods` (2):** dos mods que chocan sin un error de mixin claro. `gh-forge-1.20.1-starlight-create` y `gh-neoforge-1.21.1-sodium-beta-iceberg`. Es material para la bisección de la fase 3 y para los `breaks` de Modrinth de la fase 2.
- **`mod_code_crash` (1, R):** una excepción dentro del código de un mod concreto (`gh-forge-1.20.1-carbonconfig-jei-noclassdef`). Se podría sacar el paquete del mod del primer marco de la traza que no sea del juego.
- **`client_mod_on_server` (1):** `gh-forge-1.20.1-servidor-con-mods-de-cliente`.
- **`loader_outdated` (1, R)** y **`loader_unsupported_mc_version` (1):** Quilt Loader viejo o sin soporte para 26.1.

## Notas

- En la línea base, Fabric acertaba la causa en los casos de «mod para otra versión», pero señalaba como culpable a `minecraft` en lugar del mod. Corregir eso es lo que más subió el acierto del culpable, de 27,9 % a 58,1 %.
- Los reservados van por debajo del ajuste (57 % contra 84 %). La muestra es chica (14 casos) y la mitad son de GitHub. Esa diferencia es la que hay que vigilar en las fases siguientes.
- Para añadir casos, edita `casos.json` o crea una carpeta `gh-*`, y después corre `reservar.py` y `DOCTOR_BENCH_ACTUALIZAR=1` si los números cambian a propósito.
