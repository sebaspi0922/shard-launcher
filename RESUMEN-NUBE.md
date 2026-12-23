RED BLOQUEADA EN ESTA MÁQUINA (el cambio de red no llegó a guardarse; comprobado dos veces el 2026-12-23): api.modrinth.com, cdn.modrinth.com, piston-meta.mojang.com, libraries.minecraft.net, meta.fabricmc.net, maven.neoforged.net y maven.minecraftforge.net responden 403 del proxy

# Laboratorio de modpacks

**No se ha instalado ningún modpack real.** El laboratorio está hecho y probado con 32 paquetes
inventados. Leyendo el código de Shard y el de los instaladores salieron varias causas generales
de fallo. Cuatro ya tienen arreglo.

## Qué quedó: 5 PR en borrador, sin fusionar

| PR | Rama | Qué hace |
|---|---|---|
| #594 | `packs/old-forge-installers` | **El más importante.** Los instaladores de Forge hechos entre octubre de 2018 y enero de 2024 no aceptan la orden que usa Shard. Un pack con Forge 1.20.1-47.2.0 o 1.16.5-36.2.39 se importaba y nunca podía abrirse. |
| #593 | `packs/forge-version-names` | Packs de Forge 1.7.10 y 1.8.9, y algunos de NeoForge 1.20.1, que escriben la versión de otra forma. |
| #595 | `packs/exact-java-for-mods` | Con mods se usa la Java exacta que pide el juego, no una más nueva que ya esté en el PC. |
| #596 | `packs/interrupted-loader-install` | Una instalación de Forge o NeoForge cortada a medias se daba por buena para siempre. Ahora se repite. |
| #597 | `packs/modpack-lab` | El laboratorio: `tools/modpack-lab` y `core/examples/pack_probe.rs`. |

Se fusionan sin conflictos en el orden de los comandos de abajo.

## Resultados (paquetes inventados)

| Resultado | Shard de `main` | Con los 4 arreglos |
|---|---:|---:|
| Bien | 17 | 23 |
| Culpa de Shard | 7 | 1 |
| Culpa del pack (a propósito) | 6 | 6 |
| Culpa de internet (a propósito) | 1 | 1 |
| Para revisar (a propósito) | 1 | 1 |

| Paquete que fallaba por Shard | `main` | Con arreglos | PR |
|---|---|---|---|
| Forge 1.12.2-14.23.5.2860 | falla | bien | #594 |
| Forge 1.16.5-36.2.39 | falla | bien | #594 |
| Forge 1.20.1-47.2.0 | falla | bien | #594 |
| Forge 1.7.10 con la versión corta | falla | bien | #593 |
| Forge 1.8.9 con la versión corta | falla | bien | #593 |
| NeoForge 1.20.1 con la versión larga | falla | bien | #593 |
| Archivo con dos enlaces y el primero caído | falla | falla | pendiente |

## Qué probé

- Cada arreglo tiene una prueba que falla antes y pasa después.
- Todas las pruebas internas del core con los arreglos juntos: 1288 pasan y 2 fallan aquí porque la
  máquina corre como root. Con un usuario normal esas 2 pasan.
- `clippy` limpio, y 13 pruebas del laboratorio pasan.
- #594 también con el instalador 2.1 de Forge compilado desde su código y Java de verdad: rechaza la
  orden y Shard termina la instalación. El perfil y los pasos eran inventados.

**Sin probar:** modpacks reales, un Forge real completo, arrancar el juego, Windows y macOS (salvo lo
que diga el CI de los PR).

## Comandos para Atlas (máquina con red)

Hace falta Rust, Python 3.9 o más nuevo y unos 30 GB libres. No pide cuenta ni abre el juego.

```sh
# 1. Shard de main, con el laboratorio
git fetch origin
git switch --detach origin/packs/modpack-lab
cargo build -p lcore --example pack_probe --locked
cp target/debug/examples/pack_probe target/pack_probe-main

# 2. El mismo, con los 4 arreglos (mezcla local, no se empuja)
for b in forge-version-names old-forge-installers exact-java-for-mods interrupted-loader-install; do
  git merge --no-edit origin/packs/$b
done
cargo build -p lcore --example pack_probe --locked
cp target/debug/examples/pack_probe target/pack_probe-fixes

# 3. Elegir los 100 packs (una vez). Escribe tools/modpack-lab/packs.json
python3 tools/modpack-lab/lab.py select

# 4. Prueba corta con 3 packs de la lista antes de lanzar los 100
python3 tools/modpack-lab/lab.py run --probe target/pack_probe-fixes --out target/modpack-lab/corta \
  --only $(python3 -c "import json; print(*[p['slug'] for p in json.load(open('tools/modpack-lab/packs.json'))['packs'][:3]])")

# 5. Los 100, con arreglos y sin ellos. Si se corta, el mismo comando sigue donde iba
python3 tools/modpack-lab/lab.py run --probe target/pack_probe-fixes --out target/modpack-lab/fixes \
  --jobs 2 --connections 12 --max-disk-gb 24
python3 tools/modpack-lab/lab.py run --probe target/pack_probe-main --out target/modpack-lab/main \
  --jobs 2 --connections 12 --max-disk-gb 24

# 6. Los 15 que más conviene arrancar a mano
python3 tools/modpack-lab/lab.py shortlist --out target/modpack-lab/fixes

# Repetir solo uno, en otra carpeta para no pisar el informe
python3 tools/modpack-lab/lab.py run --probe target/pack_probe-fixes --out target/modpack-lab/uno --only SLUG
```

Los informes quedan en `target/modpack-lab/<carpeta>/report.md` y `report.json`. Con `--max-download-gb 50`
se pone un tope a lo descargado. Después hay que añadir `packs.json` a la rama del laboratorio.

Servidores que usa: api.modrinth.com, cdn.modrinth.com, piston-meta.mojang.com,
piston-data.mojang.com, libraries.minecraft.net, resources.download.minecraft.net,
meta.fabricmc.net, maven.fabricmc.net, meta.quiltmc.org, maven.quiltmc.org,
maven.minecraftforge.net, files.minecraftforge.net, maven.neoforged.net, api.adoptium.net,
github.com y release-assets.githubusercontent.com.

## Qué falta

- La lista de 100 packs y la de los 15 para arrancar: salen de los pasos 3 y 6, con red.
- Causas encontradas y sin arreglar, para no pasar de 5 PR. Salvo la primera, están leídas en el
  código, no vistas en un pack instalado aquí:
  1. Si el primer enlace de un archivo falla, Shard no prueba el segundo.
  2. Mac con chip Apple: no hay Java 8 ni 16 para ese chip y Shard no baja la de Intel. Los packs de
     1.17.1 o anteriores se quedan sin Java.
  3. CurseForge: los mods que el autor dejó apagados se instalan encendidos y sin aviso.
  4. Forge 1.16.5 anterior a 36.2.26 no abre con la Java 8 actual.
  5. Mac: a Minecraft 1.12.2 y anteriores se les pasa una opción de arranque que no les va.
  6. Un pack con el loader escrito `neo-forge` queda como Minecraft normal, sin avisar.
  7. Un pack con rutas de Windows (`mods\a.jar`) en su índice se rechaza entero.
- Las instalaciones de Forge que ya se cortaron antes de #596 siguen mal hasta borrar su carpeta en
  `versions/`.

## Qué debe decidir Sebas

1. Si se fusiona #594 después de instalar un Forge 1.20.1-47.2.0 real. Yo esperaría a esa prueba.
2. Si vale el coste de #595: quien juegue con mods y una Java más nueva descargará la exacta una vez.
3. Qué causas pendientes van primero. Yo empezaría por la 1 y la 2.
4. Con los mods apagados de CurseForge: instalarlos apagados (como Prism) o preguntar.

No leí ni escribí en `sebas-cerebro`: esta sesión solo tiene acceso a `shard-launcher`.

NUBE_FIN
