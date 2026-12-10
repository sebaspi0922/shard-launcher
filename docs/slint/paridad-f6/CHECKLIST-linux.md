# Fase 6 en Linux: checklist de lo que el arnés no ve

Probado el 10-dic-2026 en el servidor Bash (Debian 13, sin GPU ni sesión gráfica), con el binario release
(`cargo build --release -p shard-ui`, renderer software, el de por defecto) y los datos de ejemplo
(`shard-ui --seed`). Cada prueba corre en un compositor propio y headless, con su `XDG_RUNTIME_DIR`, bus de sesión y
bus de accesibilidad: no toca ninguna sesión gráfica.

| Entorno | Para qué |
|---|---|
| sway 1.10 headless (wlroots, pixman), escala 1 / 1,25 / 1,5 / 2 | Wayland: bordes, mover, HiDPI, AT-SPI, teclado |
| Xwayland dentro de ese sway, `WAYLAND_DISPLAY` vacío | X11 (winit x11) con gestor de ventanas |
| Weston 14 headless (escritorio con maximizar) | maximizar |

Entrada: un puntero virtual (`zwlr_virtual_pointer_v1`, `tools/f6-linux/vpointer.py`) da eventos reales de
`wl_pointer`; teclado con `wtype` (Wayland) y `xdotool` (X11); controles por AT-SPI como haría Orca. Guiones en
`tools/f6-linux/` (ver «Repetirlo» al final).

## Resumen

| Punto | Resultado |
|---|---|
| Redimensionar sin marco por los 8 bordes (Wayland y X11, 1 / 1,25 / 1,5 / 2) | ok |
| Mover arrastrando la barra de título (Wayland y X11) | ok |
| Maximizar (Weston) | ok |
| HiDPI 1 / 1,25 / 1,5 / 2: texto nítido y nada cortado | **arreglado** en [#74](https://github.com/sebaspi0922/shard-launcher/pull/74) |
| Tamaño impuesto por el compositor cruzando 1280 × 800 | **arreglado** en #74 |
| Accesibilidad: nombres y roles en el árbol AT-SPI | **arreglado** en [#75](https://github.com/sebaspi0922/shard-launcher/pull/75) |
| Nombre de la ventana para el escritorio (app_id / WM_CLASS) | **arreglado** en [#76](https://github.com/sebaspi0922/shard-launcher/pull/76) |
| Texto con acentos, teclas muertas y Compose (Wayland y X11) | ok |
| IME (ibus, fcitx5) | pendiente: no hay IME instalable sin sudo |
| Autoarranque: `.desktop` en `~/.config/autostart` | ok; `XDG_CONFIG_HOME`, `Icon=` y salto final **arreglados** |
| Orca con voz, niri, GNOME/KDE reales | pendiente: Sebas (abajo) |

## 1. Redimensionar la ventana sin marco

**Cómo.** `probe_resize.sh`: por cada borde y esquina, abre Shard, pone el puntero 1-3 px dentro del borde, pulsa,
arrastra 150 × 100 px en 5 pasos y suelta; compara el rectángulo de la ventana en sway antes y después. Igual en X11
(`probe_resize.sh NOMBRE x11`).

**Resultado: ok.** Los 8 bordes cambian el tamaño en la dirección correcta en Wayland a 1, 1,25, 1,5 y 2, y en X11
a 1. Ejemplo a 1,5: `se 1120x640 → 1270x740`, `nw 200,150 1120x640 → 50,50 1270x740`, `w → 50,150 1240x640`. Achicar
también va (`se −120,−30 → 1024x616`). El cursor cambia a la flecha de redimensionar en la esquina
([captura](redimensionar-esquina.png)).

`probe_move.sh`: arrastrar la barra de título mueve la ventana (Wayland y X11: `400,220 → 480,260`). El doble clic
no maximiza en sway porque sway no tiene maximizar; en Weston, «Maximizar» (pulsado por AT-SPI) llena la pantalla
debajo del panel y el botón pasa a «Restaurar» ([captura](weston-maximizar.png)).

Xvfb sin gestor de ventanas no sirve para esto: mover y redimensionar los pide la app al gestor
(`_NET_WM_MOVERESIZE`), y sin gestor nadie los hace. Por eso X11 se probó con Xwayland dentro de sway.

## 2. HiDPI 1 / 1,25 / 1,5 / 2

**Cómo.** sway headless con `output … scale` 1 (1920×1080), 1,25 y 1,5 (2560×1440) y 2 (3840×2160); captura con grim
de la ventana recién abierta; después, tamaños impuestos por el compositor (`swaymsg resize set`, como un gestor en
mosaico) y arrastre de la esquina cruzando 1280 × 800 (donde cambia la escala de UI de #24/#71).

**Antes: fallaba.** Con el renderer software, parte del texto se pintaba a otra escala que su caja: más grande y
cortado por abajo (`¿A qué jugamos hoy?`, `jugar`, `amigos`, `¿` sin la parte de arriba), o más chico (iconos del
raíl, `SESIÓN`). Pasaba al abrir con la ventana por debajo de 1280 × 800 (escala de UI < 1; la pantalla de Sebas
es de 1280 × 720, así que siempre) y al abrir a 125, 150 y 200 %. Con un tamaño impuesto de 1300×800 → 1200×760
faltaban Maximizar y Cerrar. El arnés de paridad no lo ve porque fija la escala antes del primer layout; con
femtovg no pasaba.

![antes, 150 %](hidpi-150-antes.png)

**Causa.** La escala de UI se aplica con `ScaleFactorChanged`; si cambia mientras la ventana se arma, Slint 1.19
deja entradas de su caché de texto conformadas a la escala vieja (abierto upstream: slint-ui/slint#15411 y #15414).

**Arreglo (#74).** Tras cada cambio de escala, otro de ida y vuelta (`× 1,001` y vuelta) en el siguiente giro del
bucle y otra vez a los 150 ms. Se puede quitar cuando Slint lo arregle.

**Después: ok.** Texto a su tamaño y nítido a las cuatro escalas, nada cortado; barra de título completa en los
tres tamaños impuestos y en el arrastre en los dos sentidos.

![después, 150 %](hidpi-150-despues.png)

![1 / 1,25 / 1,5 / 2](hidpi-1-125-150-2.png)

![barra de título con tamaño impuesto: 1000×620, 1300×800→1000×620, 1300×800→1200×760, arrastre](barra-titulo-tamano-impuesto.png)

## 3. Accesibilidad (árbol AT-SPI)

**Cómo.** `probe_atspi.sh` pone `org.a11y.Status.IsEnabled = true` (lo que hace Orca al arrancar), abre Shard y lee
el árbol con pyatspi. `atspi_tabs.py` activa cada pestaña del raíl con su acción por defecto (como Orca) y cuenta
los controles visibles, los que no tienen nombre y los nodos cuyo nombre es un glifo. Resultado en
[atspi-pestanas.json](atspi-pestanas.json).

**Antes.** Botones con rol y nombre: bien. Pero cada icono salía como nodo `unknown` con el glifo de nombre (29
solo en Inicio, `\ue037`, `\ue5cd`…; Orca los leería como caracteres sueltos), y el buscador de Instancias y
Contenido era un `entry` sin nombre.

**Arreglo (#75).** `Icon` lleva el `Text` dentro con `accessible-role: none` (como `Txt`); `TextField` toma la pista
como nombre.

**Después: ok.**

| Pestaña | controles | sin nombre | glifos |
|---|---|---|---|
| Inicio | 28 | 0 | 0 |
| Instancias | 30 | 0 | 0 |
| Contenido | 43 | 1 | 0 |
| Servidores | 19 | 0 | 0 |
| Skins | 16 | 0 | 0 |
| Ajustes | 29 | 0 | 0 |

Roles: `page tab` (raíl y subpestañas), `button` (Jugar, Cambiar instancia, Minimizar/Maximizar/Cerrar, Añadir
cuenta…), `toggle button` (interruptores y segmentados de Ajustes), `combo box`, `entry`, `list item` (instancias,
mods). Queda sin nombre el desplegable de orden de Contenido (no tiene prefijo); Orca lee su valor
(«Relevancia»).

Notas para mejorar más adelante: los tres «Jugar» de Recientes se llaman igual (el contexto lo da la fila, que es
`list item` con el nombre de la instancia).

## 4. Texto: acentos, teclas muertas y Compose

**Cómo.** Foco en el buscador de Instancias por AT-SPI; teclado virtual con `wtype` (Wayland) y `xdotool` (X11); se
lee lo escrito por AT-SPI (`atspi_entry.py read`). Las teclas muertas y Compose las resuelve winit con xkbcommon y la
tabla Compose del sistema.

**Resultado: ok.**

| Entrada | Wayland | X11 |
|---|---|---|
| `íñá` directo | `íñá` | `íñá` |
| `dead_acute` + `e` | `é` | `é` |
| `Multi_key` `n` `~` | `ñ` | `ñ` |
| `dead_diaeresis` + `u` | `ü` | no probado |

![Wayland](ime-wayland.png) ![X11](ime-x11.png)

Las mayúsculas con tilde (`Ñ`, `Ú`) salieron en minúscula, pero es cosa de las herramientas: `wtype` y `xdotool`
suben su propio mapa de teclado con una sola letra por tecla y XKB pone la minúscula sin Mayúsculas. `ÑANDÚ`
escrito directo con wtype sí entró bien. Comprobarlo con el teclado de Sebas.

**IME (ibus, fcitx5): pendiente.** No hay paquete instalable sin sudo y la prueba necesita el método de entrada
corriendo (`text-input-v3` en Wayland, XIM en X11).

Visto de paso, ya arreglado: cuando el texto no cabía en el buscador, el campo no se desplazaba hasta el cursor y
el final de lo escrito quedaba tapado (ver la captura de Wayland). Ahora `TextField` y `LabeledField` se desplazan
como el `LineEdit` de Slint.

## 5. Autoarranque

**Cómo.** Con `HOME` en una carpeta de prueba, se activa «Abrir al iniciar sesión» en Ajustes (por AT-SPI), se lee el
archivo, se reabre Shard para ver que el interruptor lo refleja y se desactiva.

**Resultado: ok.** Crea `~/.config/autostart/Shard.desktop` (el de la prueba original, antes del arreglo de abajo):

```ini
[Desktop Entry]
Type=Application
Version=1.0
Name=Shard
Comment=Shard startup script
Exec=/…/target/release/shard-ui --background
StartupNotify=false
Terminal=false
```

Al reabrir, el interruptor sale activado; al desactivarlo, el archivo se borra. En el AppImage, `Exec` lleva
`$APPIMAGE` (la ruta estable, no el montaje) y entre comillas si tiene espacios. `--background` solo oculta la
ventana si hay bandeja (`StatusNotifierWatcher`); sin bandeja abre normal. ([captura](autoarranque-ajustes.png))

Detalles menores, **arreglados**: el crate `auto-launch` escribía en `~/.config/autostart` aunque hubiera
`XDG_CONFIG_HOME`, y el `.desktop` no llevaba `Icon=` ni salto de línea final. Ahora Linux no usa el crate (queda
para Windows y macOS): `ui/src/autostart_linux.rs` escribe en `$XDG_CONFIG_HOME/autostart` si es absoluto y no
vacío, o en `~/.config/autostart`; en Flatpak usa `$HOST_XDG_CONFIG_HOME` (nunca el `XDG_CONFIG_HOME` del sandbox).
El `.desktop` lleva `Icon=dev.shard.Shard` y salto final, el `Exec` va escapado según la spec Desktop Entry
(pasa `desktop-file-validate`) y la escritura es atómica. Migración: el `~/.config/autostart/Shard.desktop` de
versiones anteriores cuenta como activado y se borra al activar o desactivar, solo si lo escribió Shard.

## 6. Nombre de la ventana para el escritorio

Visto en las pruebas: sin `app_id` en Wayland y con clase `shard-ui` en X11, el escritorio no une la ventana con
`dev.shard.Shard.desktop` (icono genérico en la barra y en Alt+Tab). **Arreglado en #76**: `app_id` y `WM_CLASS`
`dev.shard.Shard` (medido con `swaymsg -t get_tree`, también con femtovg).

## Lo que necesita a Sebas

En su PC (niri, 1280 × 720, monitor MSI), con el AppImage que incluya #74-#76:

1. Abrir Shard: el texto del Inicio no sale cortado (sobre todo `¿A qué jugamos hoy?` y las `g`/`j`).
2. Redimensionar por un borde y una esquina; achicar y agrandar cruzando el tamaño de la pantalla.
3. Escribir `canción`, `Ñandú` y `pingüino` en el buscador con su teclado (mayúsculas con tilde incluidas).
4. Activar «Abrir al iniciar sesión», cerrar sesión y volver: Shard arranca en la bandeja de Noctalia.
5. Que la barra de Noctalia muestre el icono de Shard para su ventana.
6. Orca (`orca`, con voz): pasar con Tab por el Inicio y por Ajustes; que lea «Jugar, botón», «Abrir al iniciar
   sesión, interruptor» y no lea caracteres raros.
7. Si usa ibus o fcitx5, escribir con él en un campo.

## Windows y macOS: qué probar a mano

No se puede desde Linux. Por plataforma:

- **Ventana sin marco:** redimensionar por los 8 bordes, mover por la barra, doble clic para maximizar; en Windows,
  Aero Snap (Win+flechas y arrastrar al borde de la pantalla) y que la ventana maximizada no tape la barra de tareas;
  en macOS, que no salgan los semáforos del sistema encima de los botones propios y que el doble clic respete la
  preferencia del sistema.
- **HiDPI:** Windows a 125, 150 y 175 % y pasar la ventana entre dos monitores con escalas distintas (aquí es donde
  winit manda `ScaleFactorChanged`: comprobar que el texto no queda de otro tamaño, #74); macOS Retina y un monitor
  externo a 1×.
- **Bandeja:** icono en la bandeja de Windows (Shell_NotifyIcon) y en la barra de menús de macOS (NSStatusItem);
  «Segundo plano» al cerrar, volver desde el icono, «Jugar …» y «Salir» del menú.
- **Autoarranque:** Windows, entrada en `HKCU\…\Run` con la ruta entre comillas si tiene espacios; macOS, LaunchAgent
  en `~/Library/LaunchAgents`; en los dos, que arranque oculto con `--background`.
- **Accesibilidad:** Narrador (Windows) y VoiceOver (macOS): mismos recorridos que con Orca.
- **Texto:** Windows con teclado español (tildes con tecla muerta) e IME de Microsoft (japonés); macOS con
  Opción+e, e y la paleta de acentos al mantener una tecla.
- **Empaquetado:** instalador o zip de Windows (icono del exe, SmartScreen), `.app`/`.dmg` de macOS (icono,
  Gatekeeper sin firma), y que la actualización integrada funcione en los dos.

## Repetirlo

```sh
tools/f6-linux/preparar.sh                       # una vez: sway, grim, wtype, pyatspi… sin sudo, en ~/f6-tools
cargo build --release -p shard-ui
tools/f6-linux/run.sh s15 start 1.5 2560x1440    # sway headless a 150 %
tools/f6-linux/probe_resize.sh s15               # 8 bordes (añade x11 para X11)
tools/f6-linux/probe_move.sh s15
tools/f6-linux/probe_configure.sh s15 /tmp/t.png "1300x800 1000x620"
tools/f6-linux/probe_cross.sh s15 /tmp/c.png
tools/f6-linux/probe_atspi.sh s15 /tmp/arbol.json
tools/f6-linux/run.sh s15 in "python3 $PWD/tools/f6-linux/atspi_tabs.py /tmp/pestanas.json"
tools/f6-linux/run.sh s15 shot /tmp/captura.png
tools/f6-linux/weston_max.sh /tmp/weston
tools/f6-linux/run.sh s15 stop
```
