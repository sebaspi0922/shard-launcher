# Resumen: README de marca

PR en borrador: [#616](https://github.com/sebaspi0922/shard-launcher/pull/616), rama `docs/readme-marca`. Reemplaza al #600, que sigue abierto. No toqué código de producto.

## Qué quedó

- **README en inglés y español**, con el mismo contenido y tu orden: Java y Bedrock, Doctor, mods, importar, rápido y ligero, estilos, copias y amigos, Horizon, línea de comandos.
- **El Doctor con un caso real**: el mod Bosses of Mass Destruction en la 1.16.5, reportado en GitHub. Se ve el aviso, lo que dice Shard y el botón **Aplicar**.
- **Capturas nuevas** en los dos idiomas, del `main` del 23 de diciembre (`f618c7c`), con datos inventados.
- **docs/guide.md** al día: frase nueva, elegir la tarjeta Java, Horizon, capturas en inglés. `docs/guia.md` solo dice «Moved», así que no la toqué.
- **docs/doctor-bench.md** con los resultados de hoy (tenía los viejos) y **docs/performance.md**, nuevo, con la medición de velocidad.

## No lo fusiones antes de que la 0.2.0 sea la última estable

Con la 0.1.5 estas frases serían falsas:

- Todo lo de Bedrock y la lista con las dos ediciones.
- La pestaña Amigos con e4mc.
- Las copias automáticas y la copia antes de actualizar mods.
- «Deshacer no toca los mundos» (la 0.1.5 restauraba todo).
- La sección de Horizon en Explorar, y el nombre «Explorar» (antes, Contenido).
- Importar desde TLauncher y SKlauncher por su nombre, y desde PolyMC y ATLauncher.
- Los cinco estilos, las cifras del Doctor y de velocidad, el tamaño de las descargas y todas las capturas.
- El enlace de descarga: hoy lleva a la 0.1.5.

## Las tres versiones del arranque

Las leyeron agentes de IA que no conocían el encargo, unos como jugador nuevo y otros como usuario de Prism. Notas de claridad sobre 10:

| Versión | Jugador nuevo | Usuario de Prism | Orden del jugador nuevo | Orden del de Prism |
|---|---:|---:|---:|---:|
| **A. Todo tu Minecraft (elegida)** | 7 | 8 | 2.º | 1.º |
| B. El doctor de mods | 7 | 8 | 3.º | 3.º |
| C. Tres casos | 8 | 8 | 1.º | 2.º |

A y C quedaron casi empatadas. Elegí la A porque lleva tu frase y la palabra «launcher», que a los dos les aclaró qué es. La B quedó última: parece una herramienta para reparar mods.

**B** (imagen: la ventana del Doctor)

> **Shard** · **El launcher de Minecraft con un doctor para tus mods.**
> Pones un mod, le das a Jugar y el juego se cierra. Shard lee el registro, te dice qué falló y te ofrece el arreglo en un botón. También es donde tienes tus juegos de Java y de Bedrock, con mods, modpacks y shaders. Gratis y de código abierto, para Windows, Linux y macOS.

> **Shard** · **The Minecraft launcher with a doctor for your mods.**
> You add a mod, press Play and the game closes. Shard reads the log, tells you what went wrong and offers the fix as a button. It is also where you keep your Java and Bedrock games, with mods, modpacks and shaders. Free and open source, for Windows, Linux and macOS.

**C** (imagen: Inicio)

> **Shard: Minecraft Java y Bedrock** · **Un solo sitio para jugar, poner mods y arreglarlos cuando fallan.**
> - **Solo quieres jugar:** abre Java o Bedrock desde la misma lista.
> - **Juegas con mods:** busca e instala mods, modpacks y shaders sin salir de Shard.
> - **Se te cerró el juego:** el Doctor lee el registro, te dice qué pasó y propone un arreglo.
>
> Gratis y de código abierto. Funciona en Windows, Linux y macOS.

> **Shard: Minecraft Java and Bedrock** · **One place to play, add mods and fix them when they break.**
> - **You just want to play:** open Java or Bedrock from the same list.
> - **You play with mods:** search and install mods, modpacks and shaders without leaving Shard.
> - **The game closed on you:** the Doctor reads the log, tells you what happened and suggests a fix.
>
> Free and open source. It runs on Windows, Linux and macOS.

## Qué probé

| Prueba | Resultado |
|---|---|
| Medición del Doctor (`doctor_bench`), también con el `main` nuevo (`4b2b387`) | 4 pruebas pasan. Causa: 51 de 62. Arreglo correcto: 34 de esos 51. En la mitad reservada, causa: 25 de 31 |
| Pantallas (`paridad`) | Pasa |
| Velocidad, con el paquete publicado 0.2.0-beta.3, 5 veces | Ventana en 84 ms y 53,9 MiB de memoria |
| `shard import prism` con una carpeta inventada | Copió la instancia y dejó igual el original |
| Enlaces internos y anclas | Los 43 existen |
| Dos rondas de revisión contra el código y con lectores nuevos | Corregí lo falso; la última corrección no pasó por otra ronda |

**No probé:** aplicar un arreglo con descarga real, abrir el juego, Bedrock en Windows y macOS, Horizon, ni los enlaces a otras webs (la red de esta máquina los bloquea).

## Qué debe decidir Sebas

1. **«Los demás launchers casi no se ocupan de esto» no es cierto, y no lo puse.** HMCL, PCL, XMCL y Modrinth App también analizan cierres. XMCL y el launcher oficial también tienen Java y Bedrock. Conviene no decirlo en videos.
2. **Prism, PolyMC, MultiMC y ATLauncher solo se importan desde la terminal.** El README lo dice. Es lo que más frenó al lector de Prism: un botón en la app ayudaría mucho.
3. **Mac con Apple Silicon:** según el código, las versiones 1.18.2 y anteriores pueden no abrir, porque Shard solo busca Java para ARM. El README lo avisa. Hay que probarlo en un Mac.
4. **Bedrock en Windows:** `docs/bedrock.md` dice que varias partes no se han comprobado en un Windows real. Pruébalo antes de publicar.
5. **Logo:** el README usa el morado y la app sale en ámbar. A los lectores les extrañó.

## Fallos de la app que encontré (no los toqué)

- El Doctor deja texto en inglés dentro del español: «Se necesita la versión any 0.8.x version».
- Tras un cierre, **Reintentar** es el botón grande y **Diagnosticar** es texto pequeño. Los lectores habrían pulsado Reintentar.
- **Aplicar** hace una copia, pero no ofrece **Deshacer**. Solo lo ofrece **Revisar arreglos**.
- La bienvenida promete de más: que el Doctor lo arregla, «cualquier versión», y que puedes importar más tarde, pero no hay pantalla para eso.
- `docs/horizon.md` y `llms.txt` hablan de la 26.3, y Horizon ya va por otra. `server.json` y el Dockerfile siguen en la 0.1.4.

## Decisiones mías

- Este resumen va en su propia rama, como pide la entrega, y no en la de trabajo.
- No puse «experimental» en ninguna función. La beta se dice una vez, en la descarga.
- No pude leer tu repo `sebas-cerebro`: esta sesión solo tiene acceso a `shard-launcher`. Tampoco escribí nada ahí.

## Para rehacer las capturas

La prueba está en esta rama, en `ui/tests/readme.rs`. Pide un jar que solo lleve este `fabric.mod.json`:

```sh
echo '{"schemaVersion": 1, "id": "bosses_of_mass_destruction", "version": "1.2.3-1.16.5", "name": "Bosses of Mass Destruction (Beta)", "environment": "*", "depends": {"fabric-language-kotlin": "*"}}' > fabric.mod.json
zip bosses_of_mass_destruction-1.2.3-1.16.5.jar fabric.mod.json
README_JAR=$PWD/bosses_of_mass_destruction-1.2.3-1.16.5.jar README_OUT=$PWD/capturas cargo test --locked -p shard-ui --test readme
```

NUBE_FIN
