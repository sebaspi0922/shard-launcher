# Renderer de Slint: software, femtovg o Skia (paso 1b, 2026-12-04)

**Decisión: se queda el renderer por software por defecto.** En la GPU real (RTX 4070 a 144 Hz) los tres
renderers hacen scroll sin perder frames, y software pinta la página nueva igual o antes que Skia y unas
6 veces antes que femtovg, con un tercio de la RAM. `SLINT_BACKEND` sigue forzando cualquiera
(`winit-femtovg`, `winit-skia`, `winit-software`); el build de release no incluye Skia.

## Cómo se midió

Herramientas en `tools/medir-renderers/`: `preparar.sh` compila una copia instrumentada (tiempo de cada
render, cambio de ruta y un driver de entrada con eventos de Slint), `medir.sh` corre la secuencia y
`resumen.py` saca p50/p95. La secuencia es la misma en las dos máquinas: ir a Instancias (17 instancias), 6
pasos de rueda hacia abajo y 10 hacia arriba de calentamiento, 4 × (12 abajo + 12 arriba) a 50 ms por paso
y 12 × (Inicio → Instancias) con 250 ms entre clics. 4 corridas por renderer y tamaño, con el orden rotado.

| | Bash (2026-12-02) | PC de Sebas (2026-12-04) |
|---|---|---|
| GPU | ninguna: OpenGL por CPU (llvmpipe) | RTX 4070, driver NVIDIA 620.85 |
| Compositor | Xvnc, X11, 59,81 Hz | Weston 15 headless con GL en la GPU, 144 Hz, Wayland nativo |
| Ventana | 1120×640, escala 1 | típica 1680×960 y maximizada 1920×1080 físicos (`SLINT_SCALE_FACTOR=1.5`, como su pantalla) |
| Entrada | xdotool | eventos de Slint (`bench_driver.rs`), mismos pasos y pausas |

En el PC se usó un Weston headless propio porque la sesión de Sebas no estaba abierta (pantalla de login).
Usa la misma GPU y la misma ruta de EGL/Wayland que una sesión real, pero no presenta en el monitor: el ritmo
de 144 Hz lo marca el temporizador de Weston (cliente EGL de prueba: 144,4 fps). Con GL, `draw` incluye la
espera del swap (sale fijo en ~5,0 ms), así que para el scroll la cifra que vale es el intervalo entre frames.

## Criterio (fijado antes de medir en el PC)

- Un renderer cumple 144 Hz en un tamaño si en el scroll `draw` p95 ≤ 6,9 ms e intervalo p95 ≤ 10,4 ms
  (1,5 periodos: en el p95 no se pierde ningún frame).
- Entre los que cumplen en los dos tamaños gana el de menor p50 de «clic → fin del primer render de la
  página nueva». Si la diferencia con software es < 1 ms, gana software (no depende de OpenGL).
- Skia solo podría ser el predeterminado si mejora a femtovg en ≥ 20 %, porque agrega una dependencia nativa
  grande al build.
- Si ninguno cumple, gana el de menor intervalo p95 maximizada.

## Resultados (p50 / p95 en ms; todas las corridas juntas)

| Máquina, ventana | Renderer | Scroll: render | Scroll: entre frames | Página: primer render | Página: clic → fin del render | RAM máx. |
|---|---|---|---|---|---|---|
| Bash, 1120×640 | software | 4,84 / 7,39 | 16,42 / 19,18 | 3,91 / 8,66 | 13,76 / 18,37 | — |
| Bash, 1120×640 | femtovg (llvmpipe) | 9,69 / 11,90 | 16,17 / 18,58 | 32,69 / 40,73 | 38,51 / 47,20 | — |
| PC, típica | software | 4,11 / 4,34 | 6,95 / 7,20 | 6,20 / 6,63 | **7,73** / 9,03 | 93 MB |
| PC, típica | femtovg | 5,01 / 5,03 | 6,94 / 6,96 | 42,60 / 51,05 | 44,40 / 52,86 | 299 MB |
| PC, típica | Skia (OpenGL) | 5,01 / 5,03 | 6,94 / 6,96 | 7,33 / 9,55 | 8,53 / 10,88 | 268 MB |
| PC, maximizada | software | 5,29 / 5,62 | 6,95 / 7,24 | 7,83 / 8,48 | **8,58** / 10,05 | 94 MB |
| PC, maximizada | femtovg | 5,01 / 5,03 | 6,94 / 6,96 | 53,56 / 59,27 | 55,26 / 60,90 | 297 MB |
| PC, maximizada | Skia (OpenGL) | 5,01 / 5,02 | 6,94 / 6,96 | 7,75 / 10,19 | 9,26 / 11,80 | 260 MB |

Los dos tamaños juntos, «clic → fin del render» p50: software 8,26, Skia 8,71, femtovg 50,51.
RAM máx. = VmHWM del proceso al terminar (mediana de 4).

## Lectura

- Scroll: los tres cumplen en los dos tamaños (intervalo p95 ≤ 7,24 ms, presupuesto 6,94 ms).
- Cambio de página: femtovg tarda 44–55 ms (≈ 6–8 frames perdidos a 144 Hz cada vez). Es lo que más se nota
  como tirón; ya pasaba en Bash (39 ms) y no mejora con la GPU real, así que no es costo de dibujo. No se
  perfiló; la hipótesis es la subida de texturas (imágenes y glifos) de la página nueva.
- Software y Skia empatan (diferencia 0,45 ms < 1 ms), y Skia triplica la RAM y agrega una dependencia
  nativa al build. Gana software.
- Con GL, al salir en Wayland, femtovg y Skia dan SIGSEGV en el hilo del portapapeles de smithay
  (`wl_display_read_events` después de cerrar la conexión). No afecta a la medición; queda anotado.

Si alguien fuerza `SLINT_BACKEND=winit-femtovg` para que la UI vaya más fluida, el efecto es el contrario
al cambiar de página.
