# Shard → Slint: plan de migración de la UI

Fecha: 2026-11-25 · Estado: fases 0, 1, 2 y 5 entregadas (3 y 4 en curso en
paralelo).

Decisión ya tomada por Sebas: toda la UI pasa de Flutter (`app/`) a Slint
(`ui/`), con UX prácticamente idéntica. Flutter sigue intacto en `app/` hasta
el corte (fase 7). Mediciones que la justificaron (PC de Sebas, niri): Slint
30 MB PSS frente a 188 MB de Flutter, arranque 131 ms frente a 387 ms,
bandeja OK en Noctalia. Plataformas: Linux (Wayland y X11), Windows y macOS.

Contenido:

1. [Inventario de la app Flutter y su equivalente en Slint](#1-inventario)
2. [Arquitectura](#2-arquitectura)
3. [Arnés de paridad](#3-arnés-de-paridad)
4. [Fases](#4-fases)
5. [Licencia de Slint](#5-licencia-de-slint)
6. [Riesgos y mitigación](#6-riesgos-y-mitigación)
7. [Resultados de la fase 0](#7-resultados-de-la-fase-0)
8. [Resultados de la fase 1](#8-resultados-de-la-fase-1)
9. [Resultados de la fase 2](#9-resultados-de-la-fase-2)
10. [Resultados de la fase 5](#10-resultados-de-la-fase-5)

---

## 1. Inventario

Tamaño de la app: 124 archivos `.dart`, ~20,5 K líneas escritas a mano en
`lib/ui` + `lib/core`. Bridge: 16 módulos en `app/rust/src/api`, ~105
funciones y un stream de eventos. 46 goldens de 1280 × 800 en
`app/test/goldens`. Leyenda: ✅ hecho en F0 · ➖ equivalente directo en Slint
· ⚠️ hueco (hay que construirlo) · 🔴 riesgo.

### 1.1 Rutas y pantallas (go_router, `app/lib/app.dart`)

| Ruta Flutter | Archivos | Slint | Goldens (escenas de paridad) | Fase |
|---|---|---|---|---|
| marco (`ShellRoute`) | `shell/app_shell.dart`, `title_bar.dart`, `backdrop.dart`, `update_banner.dart`, `ui_scale.dart` | ✅ `MainWindow` + `NavRail` + `TitleBar` + `Atmosphere`; enum `Route` en vez de URL; ✅ (F1) fondo por estilo o imagen + desenfoque + atenuado (`Backdrop`), avisos, escala de UI, fundido entre rutas, tooltips | todas | 0 / 1 |
| `/instances` | `instances/instances_page.dart` | ✅ `screens/instances.slint` (rejilla, lista, búsqueda, carga, error, vacío, sin resultados) | `instances_grid_es`, `instances_list_en` + 3 escenas nuevas | 0 |
| `/` Inicio | `home/home_page.dart` (684) | ✅ `screens/home.slint` + `HomeState`; 4 estilos (Grafito, Aurora, Paisaje, SebasPi con esfera ASCII) | `home_es`, `home_empty_en`, `home_error_es`, `home_downloading_es`, `home_style_*` ×4, `web_home_graphite_es` | 1 |
| `/instances/:id?tab=` | `instance_detail_page.dart` + 6 pestañas (contenido, mundos, capturas, backups, ajustes, registros) | ⚠️ `InstanceView { id, tab }` | `instance_*` ×7 | 3 |
| `/content` | `content/content_page.dart`, `project_sheet.dart`, `install.dart`, `modpack_dialog.dart` | ⚠️ buscador + ficha lateral | `content_search_es`, `content_curseforge_en`, `content_target_es`, `project_sheet_es`, `modpack_installing_es` | 4 |
| `/servers` | `servers/*` | ⚠️ lista con ping, reordenar | `servers_es`, `server_dialog_en` | 4 |
| `/skins` | `skins/skins_page.dart`, `skin_viewer.dart`, `skin_mesh.dart` | ✅ `screens/skins.slint` + visor en Rust (`skin_mesh.rs`) | `skins_es`, `skins_offline_en` | 2 |
| `/settings` | `settings/settings_page.dart`, `appearance_group.dart`, `java_group.dart`, `curseforge_key_dialog.dart` | ✅ `screens/settings.slint` + `settings.rs` (todos los grupos, Java, autoarranque, fondo propio, `AboutSlint`) | `settings_*` ×5 | 5 |
| `/welcome` | `first_run/first_run_page.dart` (1154) | ✅ `screens/first_run.slint` + `first_run.rs` (4 pasos, importar de Roxy y `.minecraft`; cuentas solo Microsoft y offline) | `first_run_*` ×4 | 5 |

Transiciones: `_fade` entre rutas (260 ms) → `opacity` animada en el
contenedor de la ruta. `Hero` (3 usos) → fundido + escala coordinados; se
acepta que la transición no sea idéntica (no hay golden de transiciones).

### 1.2 Diálogos y menús (19 `showDialog`/menús en 17 archivos)

| Diálogo | Origen | Fase |
|---|---|---|
| ¿Cerrar Shard? (preguntar / segundo plano / recordar) | `shell/app_shell.dart` | ✅ 0 |
| Panel de cuentas, login Microsoft (código de dispositivo), cuenta offline | `accounts/*` | ✅ 2 |
| Crear instancia, cambiar versión, papelera, menú de la instancia | `instances/*` | 3 |
| Restaurar backup, borrar backup, captura a pantalla completa (flechas ←/→) | `instances/backups_tab.dart`, `screenshots_tab.dart` | 3 |
| Modpack, ficha de proyecto (sheet) | `content/*` | 4 |
| Servidor (añadir/editar), confirmar borrado | `servers/*` | 4 |
| Doctor, clave de CurseForge, confirmar, texto | `doctor/*`, `settings/*`, `widgets/common.dart` | ✅ 5 (Doctor y confirmar; la clave de CurseForge la comparte Contenido, F4) |
| Selector desplegable (`select_button.dart`) | `widgets/` | 3 |

Base: ✅ `AppDialog` (velo, panel con borde fuerte y sombra, `@children`).

### 1.3 Componentes (`ui/widgets`, `ui/theme`)

| Flutter | Slint | Estado |
|---|---|---|
| `tokens.dart`, `app_theme.dart`, `styles.dart` | `theme.slint`: `Palette` (AppColors), `Theme` (espacio, radios, movimiento, sombras, `blend`), `Type` (TextTheme) | ✅ Grafito; ⚠️ los otros 3 estilos y acentos (F1) |
| Texto (`TextTheme` con `height`) | `Txt`: mismo alto que el párrafo de Flutter y reparto proporcional del interlineado (métricas de Inter) | ✅ |
| `FilledButton`, `OutlinedButton`, `TextButton`, `IconButton.outlined`, `SegmentedButton` | `buttons.slint` (área de toque de 48 como Material) | ✅ |
| `PlayButton` (6 fases) | `PlayButton` (+ `large`) + `Fmt.launch-label` | ✅ con progreso real (`launch.rs`) |
| `TextField` (relleno, prefijo, borrar) | `inputs.slint` `TextField` | ✅ |
| `Checkbox`, `Switch`, `Slider` (`memory_slider`), `Tooltip`/`SideTooltip`, `Tag`, `Panel`, `SettingRow` | ✅ `Checkbox`; ✅ (F1, `components/common.slint`) `Panel`, `Tag`, `Overline`, `TonalIconButton`, tooltips (`TipArea` + `TipLayer`); ⚠️ el resto | 1–5 |
| `EmptyState`, `ErrorNote` (con «Detalles»), `SnackBar` (`showToast`) | `feedback.slint` | ✅ |
| `CircularProgressIndicator` | `Spinner` (arco con `Path`) | ✅ |
| `art.dart`: paisaje de bloques, icono de instancia, marca | ✅ paisaje en Rust (`art.rs`, mismo hash y `Random` que Dart, probado), icono y marca en Slint | ✅ |
| `atmosphere.dart` (fondo Grafito animado) | `Atmosphere` | ✅ |
| `avatar.dart` (cara generada / cara de la skin) | `PlayerAvatar` + `face.rs` | ✅ generada; ⚠️ skin descargada (F2) |
| `ascii_sphere.dart`, `backdrop.dart` (imagen + blur + atenuado) | ✅ `backdrop.rs`: esfera pintada en CPU a 15 fps con atlas y muestreo bilineal como `drawAtlas`; blur de tres cajas (como Skia) al cambiar tamaño o ajuste | 1 |
| `smooth_scroll.dart` (rueda suave) | `Flickable` nativo; ⚠️ comparar sensación a mano | 1 |
| `skin_mesh.dart`, `skin_viewer.dart` | 🔴 ver riesgos | 2 |
| `launch_feedback.dart`, `crash_banner.dart`, `update_banner.dart` | ✅ `LaunchFailureNote` (feedback.slint), `components/banners.slint` + `notices.rs` | 1 |
| `media.dart` (iconos de mods por URL, caché) | ⚠️ descarga en tokio + `Image::from_rgba8` | 3 |
| `material_symbols_icons` | ✅ subset de Material Symbols Rounded con los mismos ejes que Flutter (`tools/slint/subset_icons.py`, lee `icons.slint`) | ✅ |

### 1.4 Animaciones

| Flutter (usos) | Slint |
|---|---|
| `AnimatedContainer` (12), `AnimatedOpacity` (6), `AnimatedPositioned` (1) | `animate <prop> { duration; easing }` (✅ en hover, raíl, Jugar, aviso) |
| `AnimatedSlide` (2), `AnimatedSwitcher` (2) | `animate x/y` + `opacity`; switcher = dos hijos con opacidad cruzada |
| `AnimationController` (2), `Ticker` (9), `CustomPaint` (16) | `animation-tick()` (fondo ✅), `Timer` de Rust para lo que no deba ir a 60 fps |
| `Hero` (3) | ⚠️ fundido + escala (diferencia aceptada) |
| `Motion.emphasized` `Cubic(0.16, 1, 0.3, 1)`, `easeOutCubic` | `cubic-bezier(...)` |
| Modo rendimiento / reducir movimiento | ✅ `Theme.motion = false` y fondo quieto (`ui.json` `performance`) |

### 1.5 Estados de carga, error y vacío

Cada pantalla con datos tiene los cuatro estados de Riverpod `AsyncValue`:
carga (`Spinner`), error (`ErrorNote` con texto del tipo de error y detalle),
vacío (`EmptyState`) y datos. En Slint: `enum LoadState { loading, ready,
failed }` por pantalla en su global y Rust decide cuál. Textos de error: ✅
`errors.rs` usa la misma tabla `kind → clave del ARB` que `errors.dart`.

### 1.6 Atajos de teclado

Pocos: flechas ←/→ en el visor de capturas, Esc para cerrar diálogos,
Intro para aceptar en campos, rueda con modificadores para desplazamiento
horizontal (`smooth_scroll.dart`). Slint: `FocusScope`/`key-pressed` en el
componente; `TextInput.accepted`. Fases 3 y 5.

### 1.7 i18n

`ui/i18n/app_{es,en}.arb` (antes `app/lib/l10n`): 633 claves, 27 plurales (con `=0` en
algunos), 108 con argumentos, ningún `select`. ✅ `build.rs` convierte los ARB
a catálogos gettext y Slint los empaqueta (`@tr("clave")`, sin contexto).
Los ARB siguen siendo la única fuente de textos. Convenciones en
`ui/src/arb.rs`: argumentos `{0}`, `{1}`… en el orden de la plantilla
(`app_es.arb`), variable del plural `{n}`, `=0` como clave `<clave>.zero`.
Idioma: ajuste del núcleo → idioma del sistema → español (igual que
`app.dart`). Para lo poco que se formatea en Rust hay `i18n::text`. Fechas
relativas y tiempo jugado: ✅ `fmt.slint` (mismas reglas que `format.dart`).
✅ Un test falla si un `@tr` usa una clave que no existe en los dos ARB.

### 1.8 Ajustes y preferencias

- Núcleo (`settings.json`, vía `lcore`): idioma, cliente de Azure,
  `close_behavior` (✅ usado), varias partidas, memoria y JVM por defecto,
  Java por versión, descargas simultáneas, Discord RPC, buscar
  actualizaciones.
- UI (`<datos>/ui.json`, el mismo archivo que lee Flutter): `style`,
  `accent`, `background`, `image`, `blur`, `dim`, `performance` (✅ leído),
  `first_run_done`.

### 1.9 Ventana, bandeja y sistema

| Flutter | Slint | Estado |
|---|---|---|
| `window_manager`: sin marco, 1280 × 800, mínimo 960 × 600, arrastre, doble clic maximiza, min/max/cerrar | `no-frame`, `WindowMoveArea` + `double-clicked`, `set_minimized`/`set_maximized` | ✅ ⚠️ redimensionar desde el borde (riesgos) |
| `close_behavior` (preguntar / bandeja / salir), Alt+F4 | `Shell` + `on_close_requested` | ✅ |
| `tray_manager`: abrir, jugar la última, salir; clic abre | `SystemTrayIcon` (SNI/ksni en Linux) | ✅ |
| `--background` (arranque oculto) | `shard-ui --background` | ✅ |
| `launch_at_startup` | ⚠️ crate `auto-launch` (registro, LaunchAgent, `.desktop`) | 6 |
| `file_selector` (modpack, fondo, skin) | ⚠️ `rfd` (portal XDG en Linux) | 1–4 |
| `url_launcher` (15) | ⚠️ `open` crate / `webbrowser` | 2–5 |
| `ui_scale.dart` | ✅ factor de escala de la ventana = sistema × UI (`appearance.rs`), mínimo 960 × 600 a escala del sistema | 1 |

### 1.10 Eventos del núcleo

`lcore::events::Event`: `Progress`, `TaskFinished`, `AccountsChanged`,
`GameStarted`, `GameLog`, `GameCrashed`, `GameExited`. ✅ F0 escucha
`GameStarted`/`GameExited`/`GameCrashed`/`AccountsChanged` (estado de
partida en tarjetas y en la barra de título, recarga). ⚠️ `Progress` y
`TaskFinished` (descargas, lanzamiento con progreso) en F1; `GameLog` con el
mismo agrupado de 50 ms / 200 líneas que el bridge, en F3 (consola).

---

## 2. Arquitectura

```
shard-launcher/
  core/          lcore (sin cambios)
  app/           Flutter, intacto hasta el corte
  ui/            crate shard-ui (binario shard-ui)
    build.rs     ARB → .po y compilación de la UI
    slint/       theme, icons, fmt, components/*, screens/*, app.slint
    src/
      main.rs        capa fina: argumentos, tokio, núcleo, ventana, bandeja
      controller.rs  estado de Rust → globals/modelos de Slint; callbacks
      backend.rs     tareas contra lcore en tokio y eventos del núcleo
      window.rs      cierre, bandeja, segundo plano
      instances.rs   lógica pura de la pantalla (orden, búsqueda, fases)
      art.rs face.rs arte procedural (mismo resultado que Dart)
      arb.rs i18n.rs errors.rs prefs.rs fixtures.rs
    tests/       paridad.rs, interaccion.rs
  tools/         paridad.sh, paridad/, medir.sh, slint/
```

**`ui` usa `lcore` directo.** Nada de serialización ni tipos espejo: un
`Backend { core: lcore::Core, rt: tokio::Handle }` llama al núcleo.

**Estado: Rust es la fuente de verdad.** Cada pantalla tiene:
- un modelo Rust puro y probado (`instances::Model`: lista, búsqueda, vista,
  fases de lanzamiento);
- un `export global <Pantalla>State` en Slint con propiedades `in` y
  callbacks;
- `Controller::refresh` copia el modelo a la UI (`VecModel` actualizado fila
  a fila: sin recrear elementos, sin perder el hover).
Slint solo guarda estado de vista (hover, foco, texto que se escribe). Lo
que deba persistir o afectar a otras pantallas vuelve a Rust por callback.

**Hilos.** La UI corre en el hilo principal (bucle de eventos de Slint). El
núcleo, en un runtime tokio de 2 hilos. Cada acción es
`rt.spawn(async { … core … ; post(move |ctl| ctl.…) })`; `post` usa
`slint::invoke_from_event_loop`. La UI nunca espera al núcleo, salvo al
arrancar (`Core::open` y ajustes: leer unos JSON locales, para pintar el
primer fotograma ya con idioma y ajustes; medido: 70 ms hasta el primer
fotograma desde `main`).

**Las ~105 funciones del bridge.** Desaparecen como capa: cada una era
`on_rt(core.xxx())` + conversión a tipos planos. En Slint pasan a métodos de
`Backend` (o del controlador de su pantalla) que llaman a `lcore` y
entregan el resultado con `post`:

| Módulo del bridge | Funciones | Dónde va | Fase |
|---|---|---|---|
| `app` (start, eventos, logs) | 6 | `main.rs` + `backend::pump_events` ✅ | 0 / 3 |
| `instances` | 12 | `backend` + `instances.rs` (listar ✅, lanzar ✅) | 0 / 3 |
| `accounts`, `skins` | 7 + 6 | `accounts` | 2 |
| `worlds`, `backups`, `import` | 9 + 8 + 5 | `instance_detail` | 3 / 5 |
| `content` | 16 | `content` | 4 |
| `servers` | 7 | `servers` | 4 |
| `settings`, `java`, `ui_prefs`, `update`, `doctor` | 3 + 2 + 3 + 3 + 2 | `settings` (`prefs.rs` ✅ lectura) | 1 / 5 |

**Stream de eventos.** `core.subscribe()` (broadcast de tokio) → una tarea
reparte a los controladores con `post`. Los registros del juego se agrupan
(50 ms o 200 líneas) antes de cruzar al hilo de la UI, como hoy.

**Datos falsos.** `fixtures.rs` = `fake_bridge.dart` (mismos ids, nombres,
fechas relativas). Lo usan el arnés de paridad y los tests de interacción, y
`shard-ui --seed DIR` lo escribe con `lcore` para `tools/medir.sh`. En cada
fase se porta la parte de `fake_bridge.dart` que necesite.

**Renderer.** Software por defecto (es el que dio 30 MB); `SLINT_BACKEND`
permite FemtoVG/OpenGL. El mismo renderer por software pinta las escenas de
paridad, así lo que se compara es lo que ve el usuario.

---

## 3. Arnés de paridad

Se usa en todas las fases. Un comando:

```sh
tools/paridad.sh <escena|all> [--refs] [--out DIR] [--no-fail]
```

1. **Referencias de Flutter** (`tools/paridad/ref/<escena>.{png,json}`, en el
   repo). Las genera `tools/paridad/flutter/parity_ref_test.dart` con
   `flutter test` (`--refs`): mismo `pumpApp`, `FakeBridge`, fuentes y
   1280 × 800 que los goldens; las escenas que repiten un golden dan el mismo
   PNG byte a byte (`instances_grid_es` = golden). El JSON trae las cajas de
   los elementos clave y el instante del fondo animado. El test vive fuera de
   `app/` y solo se copia para correrlo. CI no necesita Flutter.
2. **Captura Slint** (`ui/tests/paridad.rs`): backend de pruebas de Slint
   con el renderer por software real, sin ventana ni GPU, tiempo simulado,
   escala 1, fondo quieto en el mismo instante que la referencia, mismos
   datos (`fixtures`). Exporta PNG y cajas por `accessible-id`. Las
   interacciones de la escena (escribir en el buscador) son eventos de
   teclado y clics de verdad.
3. **Comparación** (`tools/paridad/compare.py`): SSIM global ≥ 0,97 por
   escena; cajas ±2 px (textos `txt-*`: x, y y alto; botones `*-play`, que se
   anclan a la derecha y miden lo que su texto: borde derecho, y y alto);
   imagen Flutter | Slint | diferencias; `informe.html`, `informe.md`,
   `informe.json`. Sale con error si algo no pasa.

**Pruebas de interacción** (`ui/tests/interaccion.rs`): clics y teclado
sobre la UI y aserciones sobre el estado (modelo de Rust, globals de Slint,
acciones pedidas al núcleo), no sobre píxeles.

**Rendimiento** (`tools/medir.sh`): arranque hasta el primer fotograma, RSS y
PSS a 10 s, CPU en reposo, RSS/PSS tras 30 s de uso automatizado, bandeja
(menú + «Salir») y tamaño. Mediana de N repeticiones, Flutter frente a Slint
con los mismos datos.

**Añadir una escena** (cada fase): un `testWidgets` en
`parity_ref_test.dart` con sus cajas (`put('nombre', finder)`), `--refs`, y
la misma escena en `SCENES` de `paridad.rs` con `accessible-id` en los
elementos. Una pantalla está hecha cuando pasa el arnés **y** Sebas la ve
bien en el informe.

---

## 4. Fases

Verticales (una pantalla o flujo completo), ordenadas por riesgo, siempre
compilables y usables: lo que aún no existe muestra su título y no rompe
nada. Estimación en hilos de agente (como F0, que fue uno).

| Fase | Contenido | Por qué en este orden | Hecho cuando | Hilos |
|---|---|---|---|---|
| **0** ✅ | Base (tema, componentes, marco, bandeja, cierre, i18n), Instancias, arnés, medición, CI | — | ver §7 | 1 |
| **1** | Inicio con los 4 estilos, fondo con imagen + desenfoque + atenuado, acento desde imagen (`material-colors`), esfera ASCII, banners de actualización y fallo, flujo de lanzamiento con progreso (`Progress`/`TaskFinished`), escala de UI, tooltips, transición entre rutas | Es la pantalla principal y concentra los riesgos visuales (desenfoque, estilos, animaciones) | 10 goldens de inicio + `update_banner_es`, `crash_banner_es` ≥ 0,97 y cajas ±2 px; test de acento = mismo color que Flutter en 4 imágenes; lanzar una instancia real | 2–3 |
| **2** ✅ | Cuentas (panel, Microsoft con código, offline, Shard/Yggdrasil), skins con visor 3D, capas, caras de skin en el raíl | Visor 3D es el mayor riesgo técnico | `accounts_panel_es`, `ms_login_es`, `offline_account_en`, `skins_es`, `skins_offline_en`; geometría del visor con tests contra `skin_mesh.dart`; login real probado a mano | 2 |
| **3** | Detalle de instancia (6 pestañas), consola en vivo, crear instancia, cambiar versión, papelera, backups, mundos, capturas | Mucho volumen; la consola es el riesgo de rendimiento | `instance_*` ×7, `create_instance_es`, `change_version_es`, `trash_en`, `backup_restore_es`, `instance_menu_es`; consola con 5000 líneas sin bajar de 60 fps | 3 |
| **4** | Contenido (Modrinth/CurseForge, ficha, instalación, modpacks) y Servidores | Red y listas con imágenes | `content_*` ×3, `project_sheet_es`, `modpack_installing_es`, `servers_es`, `server_dialog_en` | 2 |
| **5** ✅ | Ajustes (todos los grupos, Java, Acerca de con `AboutSlint`), primer arranque (4 pasos, importar), Doctor | Formularios, poco riesgo | `settings_*` ×5, `first_run_*` ×4, `doctor_es` | 2 |
| **6** | Plataforma: Windows y macOS probados a mano, autoarranque, redimensionar sin marco, accesibilidad (Orca/Narrador), IME, HiDPI 1,25/1,5/2, empaquetado (AppImage/Flatpak/pacman, MSI, dmg) | Lo que el arnés no ve | checklist por plataforma (niri, GNOME, KDE, X11, Windows 11, macOS) y `medir.sh` en el PC de Sebas | 2 |
| **7** | Corte: una versión con las dos UIs, luego borrar `app/` y `app/rust` | — | una semana de uso de Sebas sin regresiones; plan en [`F7-corte.md`](F7-corte.md) | 1 |

Total restante: **~14–15 hilos** (12 si se acepta paridad «parecida» en
las pantallas de poco uso).

---

## 5. Licencia de Slint

**Decisión (Sebas, fase 5): Shard es software libre bajo GPLv3**
(`LICENSE`, `license = "GPL-3.0-only"` en el workspace de Cargo, `lcore`,
`shard-ui` y el bridge). Slint se usa con su licencia GPLv3 (una de las tres
de su cabecera SPDX: `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR
LicenseRef-Slint-Software-3.0`), así que no hay obligación de atribución:
el widget `AboutSlint` al pie de Ajustes queda como cortesía.

Las otras dos opciones, para el registro: Royalty-free 2.0 (gratis, obliga a
mostrar `AboutSlint` en «Acerca de» o la insignia en la web de descargas) y la
comercial (de pago). Con GPLv3 ninguna hace falta.

Compatibilidad de las dependencias con GPLv3 (revisada en F5 con
`cargo metadata`, todas las dependencias de `lcore` y `shard-ui`): ver
`docs/slint/licencias-f5.md`.

---

## 6. Riesgos y mitigación

| Riesgo | Prob. | Impacto | Mitigación |
|---|---|---|---|
| **Fuentes fraccionarias en el renderer por software** (nuevo, medido en F0): Slint 1.19 rasteriza el glifo a píxel entero truncado (13,5 px → 13 px; `fonts.rs`, `cast()` a `i16`) aunque el layout use 13,5. Se nota en el cuerpo de texto (13,5) y en 1,25×/1,5× | segura | bajo-medio | el arnés lo absorbe (SSIM 0,978–0,991); abrir issue/PR en Slint para redondear o usar tamaños fraccionarios; alternativa: tamaños enteros en el tema (13 o 14) si Sebas lo prefiere a ojo; FemtoVG/Skia no tienen el problema (más RAM) |
| Texto e IME (acentos, teclas muertas, CJK) | media | medio | F0 prueba «técnico» con eventos de teclado; F6 a mano: teclas muertas en X11/Wayland/Windows, fcitx/ibus; Slint usa el IME de winit |
| Accesibilidad | media | bajo-medio | Slint usa AccessKit; F0 ya da rol y etiqueta a botones, pestañas, casillas y campos (los tests los encuentran por etiqueta); F6 con Orca y Narrador |
| HiDPI | media | medio | escala por pantalla de winit; arte de tarjetas pintado a escala física (✅); F6 a 1,25/1,5/2 y escenas de paridad a 2× |
| Windows / macOS | media | medio | CI compila y pasa los tests en los dos (F0); a mano en F6: bandeja (Shell_NotifyIcon / NSStatusItem), ventana sin marco, `WindowMoveArea`, autoarranque |
| Redimensionar una ventana sin marco | alta | medio | winit no pone bordes de redimensionado sin decoraciones: zonas de borde con `drag_resize_window` (winit, feature `unstable-winit-030`) ✅ en F1; falta probar a mano en cada plataforma (F6) |
| **Línea base del texto** (nuevo, F1): Slint redondea la línea base y trunca el borde del glifo (`glyph.y.truncate()`); Skia no. Según el estilo el glifo queda ~1 px más abajo que en Flutter (bodySmall, labelSmall, bodyMedium) | segura | bajo | el arnés lo absorbe (SSIM 0,970–0,976 en Inicio); medido por estilo con `TextPainter` en Flutter; corregirlo a mano por estilo no se hizo porque a otras escalas el error es otro |
| Visor 3D de skins | media | alto | Slint no pinta triángulos con textura: geometría de `skin_mesh.dart` portada a Rust puro con tests, rasterizado propio (ortográfica, caras por texel en orden de pintor) a una imagen; F2 empieza por aquí |
| Desenfoque del fondo | segura | bajo | no hay filtro de blur: imagen desenfocada en Rust al cambiar fondo/sigma (`image`/`fast_image_resize`), en caché |
| Animaciones implícitas y `Hero` | segura | bajo | `animate` cubre casi todo; `Hero` → fundido + escala; capturar transiciones a 0/50/100 % si hace falta |
| Bandeja sin host SNI | baja | bajo | sin watcher (Bash, GNOME sin extensión) `SystemTrayIcon` falla: Shard lo registra y, como Flutter, solo minimiza; `tools/slint/sni-watcher.py` para medir sin panel |
| Dependencia de Slint (cambios de versión) | baja | medio | versión fijada (`=1.19.0`); subir de versión en su propio PR con el arnés en verde |

---

## 7. Resultados de la fase 0

**Paridad** (`tools/paridad.sh all`, informe en `docs/slint/paridad-f0/`):

| escena | SSIM | cajas ±2 px |
|---|---|---|
| instances_grid_es (= golden, byte a byte) | 0,9781 | 24/24 |
| instances_list_en (= golden) | 0,9798 | 23/23 |
| instances_empty_es | 0,9786 | 9/9 |
| instances_search_es | 0,9885 | 11/11 |
| instances_noresults_es | 0,9908 | 8/8 |

Lo que queda de diferencia es casi todo el borde de los glifos (Skia frente
al rasterizador de Slint) y el truncado de 13,5 px a 13 px (riesgos).

**Rendimiento** (`tools/medir.sh --runs 3`, mediana; datos en
`docs/slint/medicion-f0/`). Equipo de Bash: i5-12450H, sin GPU accesible:
weston headless + Xwayland, **las dos apps pintan por software**. Con GPU
real Flutter baja mucho (en el PC de Sebas: 188 MB); la tabla vale como
comparación relativa en el mismo equipo. Hay que repetirla en el PC de Sebas
y en Windows.

| métrica (fondo animado) | Flutter | Slint | Slint/Flutter |
|---|---|---|---|
| arranque hasta ventana visible | 288 ms | 92 ms | 32 % |
| PSS a 10 s | 283,6 MB | 32,4 MB | 11 % |
| PSS tras 30 s de uso | 291,0 MB | 33,6 MB | 12 % |
| CPU en reposo | 654,8 % | 31,7 % | 5 % |
| CPU en reposo, fondo quieto | 0,5 % | 0,1 % | — |
| bandeja (menú + «Salir», 6/6) | sí | sí | |
| binario / bundle (tar.zst -19) | 17,3 MB | 12,0 MB | 69 % |

**Pruebas:** 16 de unidad, 1 de escenas de paridad, 1 de interacción con 8
casos (búsqueda con acentos, lista/rejilla, Jugar y abrir, partida en
marcha, carga/error/vacío, raíl, diálogo de cierre, sin bandeja).

---

## 8. Resultados de la fase 1

**Paridad** (`tools/paridad.sh all`, informe y capturas lado a lado en
`docs/slint/paridad-f1/`). Referencias nuevas creadas con el método de F0
(`parity_ref_test.dart`, `--refs`): salen idénticas byte a byte a sus
goldens, salvo `home_empty_en`, que ya incluye el botón «Cuenta Shard» que
`main` añadió a Flutter sin regenerar su golden.

| escena | SSIM | cajas ±2 px |
|---|---|---|
| home_es | 0,9758 | 19/19 |
| home_downloading_es | 0,9700 | 20/20 |
| home_error_es | 0,9720 | 20/20 |
| home_empty_en | 0,9708 | 8/8 |
| home_style_graphite_es | 0,9757 | 19/19 |
| home_style_sebaspi_es | 0,9701 | 19/19 |
| home_style_landscape_es | 0,9731 | 19/19 |
| home_style_aurora_es | 0,9755 | 19/19 |
| web_home_graphite_es | 0,9755 | 19/19 |
| update_banner_es | 0,9727 | 20/20 |
| crash_banner_es | 0,9738 | 20/20 |

Las de F0 siguen pasando y suben un poco (0,978–0,992) por dos arreglos de
componentes compartidos (caja del `EmptyState`, píldora de actividad).
`compare.py` compone ahora lo transparente sobre negro antes de comparar
(escena web) y tiene la regla `*-btn` (botón anclado a la izquierda: x, y,
alto). Las dos más justas (0,9700 y 0,9701) lo son por el texto (línea base,
ver riesgos) y el grano de la esfera.

**Hecho en Rust (puro y probado):** `theme.rs` (paletas de los 4 estilos,
`AccentSet.fromSeed`, tonos de marca), `prefs.rs` (todo `ui.json`),
`accent.rs` (acento desde imagen: mismo color que Flutter en 6 imágenes; Wu,
k-means y escalado de Skia portados porque el crate da otro color),
`launch.rs` (máquina de `launch.dart`: tareas de progreso por instancia,
«Iniciando» con línea de listo o 20 s, fallos y cierres), `notices.rs`
(versión nueva y cierre inesperado), `home.rs` (instancia elegida,
recientes, ping, números compactos de intl), `backdrop.rs`, `appearance.rs`.

**Lanzamiento real** (`cargo run -p shard-ui --example lanzar_real`): con
una instancia b1.7.3 y una cuenta offline, un clic en «Jugar» descarga Java 8,
librerías y assets con progreso (`Descargando 1/10`), pasa a Iniciando y a En
juego en 12 s (también en «En marcha» y en la píldora); al matar el juego sale
«Reintentar», la nota de fallo y el aviso de cierre inesperado. Capturas en
`docs/slint/paridad-f1/lanzamiento-real/`. El clic va por el backend de
pruebas de Slint: en weston sin pantalla Xwayland se cae con los clics de
xdotool.

**CPU en reposo** (release, software, Xwayland sin GPU, 10 s): Grafito 35 %,
SebasPi (esfera a 15 fps) 21 %, Aurora y Paisaje 0 %. PSS en Inicio
52–65 MB (sin repetir con `medir.sh`).

**Pruebas:** 47 de unidad, 16 escenas de paridad, 18 casos de interacción
(cambiar instancia, jugar con progreso hasta En juego, temporizador de
Iniciando, fallo y cerrar la nota, aviso de cierre con Diagnosticar y Ver
registros, versión nueva con instalar/reiniciar/novedades, entrar a un
servidor, sin cuenta ni instancias, tooltip del raíl, estilos y escala de UI).

**Pendiente para otras fases:** Diagnosticar (Doctor, F5), Ver registros y
abrir instancia (F3), panel y alta de cuentas (F2), añadir servidor (F4):
los botones llaman a `Actions` y hoy solo dejan traza. Fundido entre rutas:
la sección nueva entra con fundido; la vieja se va sin él (sin golden).

---

## 9. Resultados de la fase 2

Cuentas (panel, login de Microsoft con código, alta offline,
cuentas guardadas no disponibles y quitar con confirmación,
cuenta activa en el raíl con la cara de su skin) y Skins (visor
3D girable con frente y espalda, cambiar skin por PNG o URL, clásica o
delgada, restablecer, capas), con el núcleo real (`accounts_backend.rs`).

**Paridad** (`tools/paridad.sh all`, informe en `docs/slint/paridad-f2/`).
Las referencias de cuentas abren el panel y los diálogos sobre Instancias, no
sobre Inicio como los goldens, para no depender de la fase 1.

| escena | SSIM | cajas ±2 px |
|---|---|---|
| accounts_panel_es | 0,9778 | 8/8 |
| ms_login_es | 0,9727 | 8/8 |
| offline_account_en | 0,9753 | 6/6 |
| skins_es | 0,9758 | 17/17 |
| skins_offline_en | 0,9766 | 5/5 |

**Visor 3D.** `skin_mesh.rs` porta `skin_mesh.dart` (cajas, UV, poses, luz por
cara, orden de pintor con el mismo `List.sort` de Dart, que no es estable y
decide las costuras) y rasteriza los triángulos como Skia sin antialias.
`skin_mesh::tests::igual_que_flutter` lo compara con lo que pinta
`SkinViewer` en Flutter (`tools/paridad/flutter/skin_mesh_ref_test.dart`):
mismo número de cuadriláteros y ≤ 0,033 % de píxeles distintos en 4 casos.

**Pruebas:** `tests/cuentas.rs` (clics y teclado; panel, cambiar y quitar
cuenta, alta offline con validación e Intro, login con cuenta atrás,
caducidad, reintento y cancelación, skins: modelo, URL, PNG válido e
inválido, capas, restablecer, arrastrar y doble clic en el visor, estados
sin cuenta y offline, y cuentas antiguas deshabilitadas) y
`tests/nucleo_cuentas.rs` (cuentas contra `lcore` real en una carpeta temporal).

**Piezas compartidas nuevas** (para las fases siguientes):
- `components/panels.slint`: `Panel`, `SectionTitle`, `Tag`, `ColorBadge`.
- `components/feedback.slint`: `FormDialog` (= `AppDialog` de common.dart, con
  icono), `DialogActions`, `ConfirmDialog` (= `confirm()`); `EmptyState` con
  `action-icon-size`.
- `components/inputs.slint`: `LabeledField` (etiqueta flotante, ayuda, error).
- `components/buttons.slint`: `FilledButton` sin ancho mínimo, con `danger`,
  `busy` e `icon-size`; `OutlinedButton` y `TextButton` con área de toque de
  48 como Material, y `TextButton` con icono y `enabled`.
- `Para` con el alto de línea del estilo (`line-height-factor`).
- `media.rs` (imágenes remotas en la misma caché que Flutter),
  `errors::Failure`, `fixtures::Recorder`.
- Lección de paridad: en Flutter el borde de un `Container` también empuja al
  hijo (relleno + 1); el visor mide 444 × 549, no 446 × 551.

**Pendiente:** login de Microsoft real completo, a mano (necesita a Sebas);
sensación del arrastre del visor a mano.

## 10. Resultados de la fase 3

Detalle de instancia (cabecera con paisaje, carpeta, menú «Más opciones»,
Jugar; nota de fallo; 6 pestañas) y los diálogos de instancias, con el
núcleo real. Cada pestaña o diálogo tiene su controlador en Rust
(`instance.rs` y, suscritos a `DetailEvent`, `inst_content.rs`, `worlds.rs`,
`screenshots.rs`, `backups.rs`, `console.rs`, `inst_settings.rs`,
`create_instance.rs`, `change_version.rs`, `trash.rs`) con su trait de
acciones (`CoreX` contra `lcore`, `fixtures::Recorder` en tests).

**Paridad** (`tools/paridad.sh all`, informe en `docs/slint/paridad-f3/`):

| escena | SSIM | cajas ±2 px |
|---|---|---|
| instance_menu_es | 0,9718 | 16/16 |
| instance_content_es | 0,9773 | 54/54 |
| instance_worlds_es | 0,9758 | 40/40 |
| instance_screenshots_es | 0,9780 | 26/26 |
| instance_backups_es | 0,9723 | 44/44 |
| instance_logs_es | 0,9745 | 29/29 |
| instance_settings_es | 0,9727 | 28/28 |
| change_version_es | 0,9792 | 40/40 |
| trash_en | 0,9740 | 18/18 |
| **backup_restore_es** | **0,9642** | 24/24 |
| **create_instance_es** | **0,9675** | 22/22 |

Las dos que no llegan a 0,97 tienen la geometría al píxel (todas las cajas,
colores de fondo y la línea base de cada texto medida por perfil, ±0,5 px);
pierden en la forma del glifo de los textos de 13,5 px, que llenan esos
diálogos: es el riesgo de §6 (Slint rasteriza a 13 px). Probado sin éxito,
todo sobre las 38 escenas: rasterizar a 14 compensando el avance con
`letter-spacing` (35 → 31 escenas), pesos 500 para bodyMedium/bodySmall
(→ 25), un `stroke` de 0,25 px del color del texto (→ 33), el velo de
`showDialog` a `Colors.black54` (sin efecto). El arreglo de verdad es en
Slint (tamaño de glifo fraccionario en `i-slint-renderer-software`: el tamaño
es un `i16` desde `match_font`); queda como decisión de Sebas.

**Consola:** lista virtualizada (`ListView`), búfer acotado y lotes de 50 ms
o 200 líneas como el bridge (`backend::pump_events`). Con 5000 líneas, a
1280 × 800 con el renderer por software y `opt-level=3`: fotograma de
14–15 ms (quieta, desplazando y llegando 200 líneas; ventana vacía 12,4 ms),
bajo los 16,7 ms. Comando en `tests/instancia_registros.rs`.

**Pruebas:** `tests/instancia_{contenido,mundos,copias,registros,ajustes,dialogos}.rs`
(clics y teclado sobre la UI, lo pedido al núcleo y el estado) y
`tests/nucleo_{contenido,mundos,copias,dialogos}.rs` (contra `lcore` real en
una carpeta temporal, sin red: lo que queda en disco). Lógica pura con tests
en cada módulo (filtros, fechas, tamaños, validación, días de papelera…).

**Piezas compartidas nuevas:** `components/menu.slint` (`MenuPanel`,
`MenuEntry`, `MenuDivider`, en una capa y no en `PopupWindow`, que el arnés
no mide); `PlayButton { medium }`; `LabeledField.select-all()` y
`text-size` (bodyLarge por defecto); `SegmentedButton` con `icons` y
`enabled`; en `Controller`: `open_instance(id, tab)`, `show_logs`,
`set_opener`, `set_dialog_hooks`, `actions()`, `instance_item`,
`launch_failure`, `now()`. Núcleo: `Core::add_datapack`.

**Diferencias con Flutter:** Mundos añade datapacks con selector de archivos
(Flutter mandaba a Contenido); la consola descarta líneas tardías de una
partida anterior y empieza vacía si la partida ya estaba abierta al arrancar.

**Pendiente:** «Añadir»/«Explorar» de Contenido de la instancia solo navega a
Contenido (falta pasarle instancia y tipo); Escape no cierra los diálogos;
sin probar con red (versiones de Minecraft/loaders, actualizar e identificar
contenido) ni el portapapeles real; a mano: rueda con 5000 líneas.

## 11. Resultados de la fase 4

(Numerada 11 para dejar la 10 a la fase 3, que se integra después.)

Contenido (búsqueda en Modrinth y CurseForge con filtros, tipos y scroll
infinito; destino al entrar desde una instancia; ficha lateral con versiones
compatibles, «Ya está instalado» e instalación; modpacks desde la ficha, un
archivo o una URL, con progreso de la etapa `modpack`; clave de API de
CurseForge en el llavero) y Servidores (lista reordenable con estado en vivo,
«Entrar» con su instancia y cuenta, añadir/editar con validación, copiar,
quitar con confirmación, importar de `servers.dat`), con el núcleo real
(`content_backend.rs`, `servers::CoreServers`, `curseforge::CoreKeys`).

**Paridad** (`tools/paridad.sh all`, informe en `docs/slint/paridad-f4/`).
Las referencias salen idénticas byte a byte a los goldens de Flutter.

| escena | SSIM | cajas ±2 px |
|---|---|---|
| content_search_es | 0,9733 | 33/33 |
| content_target_es | 0,9707 | 34/34 |
| content_curseforge_en | 0,9791 | 16/16 |
| project_sheet_es | 0,9726 | 16/16 |
| modpack_installing_es | 0,9702 | 7/7 |
| servers_es | 0,9769 | 17/17 |
| server_dialog_en | 0,9712 | 9/9 |

**Pruebas:** `tests/contenido.rs` (clics y teclado: búsqueda por
generaciones, espera al teclear, tipos, error y reintento, página siguiente
al bajar, ficha con versiones, instalar una versión o la última, error al
instalar, destino con «Instalado», «Volver a la instancia», CurseForge sin
clave hasta guardarla, modpack por archivo y URL con progreso, intentos
viejos, error y abrir la instancia; Servidores: «Entrar», actualizar estado,
diálogo con validación e Intro, editar, copiar, quitar con confirmación,
importar y arrastrar para reordenar) y `tests/nucleo_servidores.rs` (lo mismo
contra `lcore` real en una carpeta temporal: `servers.json` cambia como
debe; Contenido contesta la primera búsqueda, con o sin red).

**Piezas compartidas nuevas o cambiadas** (para las fases siguientes):
- `components/select.slint`: `SelectButton` + `SelectMenuLayer` (menú en una
  capa propia). Regla de Slint aprendida: ningún layout puede ser hijo
  directo de un componente con `preferred-width: lay.preferred-width` fuera
  de `lay`, porque le pasa su ancho máximo.
- `components/pills.slint`: `PillTabs`.
- `components/curseforge_key.slint` + `curseforge.rs`: `CurseforgeKey`
  (también lo usa Ajustes).
- `TextStyle.nudge`: corrección vertical del glifo medida con el arnés
  (body-medium −2, body-small/label-medium/label-small −1). `Wrapped.spaced`
  (de F5) corrige además el reparto del interlineado (Slint mitad y mitad,
  Flutter según el ascendente).
- Campos (`TextField`, `LabeledField`): el texto escrito en body-large (15),
  como Flutter. `OutlinedButton` con `enabled` y `visible-height`.
- Lección de paridad: en filas de alto impar, Flutter manda el medio píxel
  del centrado hacia abajo (`ceil`).

**Pendiente para F3** (en `main` aún no hay detalle de instancia; al rebasar
F3 sobre F4):
- `InstContent::go_browse(id, kind)` →
  `crate::content::with(|c| c.open_for(id, Some(kind), None))` (con el mundo
  en los datapacks); `open_for` ya fija versión, loader, tipo y la ruta.
- `content.rs`: «Volver a la instancia» (`back_to_instance`) →
  `self.shell.open_instance(&id, Some(InstanceTab::Content))`, y «Abrir
  instancia» tras un modpack (`modpack_open_instance`) →
  `self.shell.open_instance(&id, None)`. Hoy llaman a
  `Actions::open_instance`, que en `main` solo deja un log.

**Pendiente:** probar a mano una instalación real de mod y de modpack con
red; el arrastre de servidores a mano (sensación).
---

## 10. Resultados de la fase 5

Ajustes, Doctor y primer arranque, contra el núcleo real.

- **Ajustes** (`screens/settings.slint`, `settings.rs`, `settings_backend.rs`):
  General (idioma al momento, al cerrar, varias partidas, autoarranque con
  `auto-launch`: `.desktop` en Linux, registro en Windows, LaunchAgent en
  macOS; en AppImage usa `$APPIMAGE` y en Flatpak `flatpak run`), Apariencia
  (4 estilos con miniatura quieta, fondo propio copiado a
  `<datos>/backgrounds/`, acento del estilo/automático/preset, desenfoque,
  oscurecido, modo rendimiento → `ui.json`, mismas claves que Flutter),
  Juego (memoria hasta la RAM del equipo con `sysinfo`, argumentos de JVM),
  Java (detectadas, instalar 8/17/21/25 con progreso), Descargas,
  Integraciones (clave de CurseForge con el diálogo compartido de F4,
  `CurseforgeKey`; quitar pide confirmación) y Acerca de (versión, buscar
  actualizaciones, carpeta de datos al portapapeles con `arboard`,
  `AboutSlint` de cortesía). Los deslizadores y el texto se guardan tras
  400/500 ms como Flutter; al salir de la página se guarda lo pendiente.
- **Doctor** (`screens/doctor.slint`, `doctor.rs`): se abre desde «Diagnosticar»
  (`Actions::diagnose`, el mismo punto que usa el menú del detalle de F3),
  analiza con `Core::diagnose`, aplica arreglos (uno a la vez; vuelve a
  analizar y recarga las instancias) y abre el crash report con `open`.
- **Primer arranque** (`screens/first_run.slint`, `first_run.rs`): se decide
  antes de pintar (`needs_first_run`, como `main.dart`); idioma, importar de
  Roxy y `.minecraft` simulando antes (plan y luego importación real con
  progreso), cuenta (**solo Microsoft y offline**: decisión de Sebas, sin
  cuentas Shard) y resumen; «Saltar» o «Ir a Shard» escriben
  `first_run_done` en `ui.json`. Con el asistente pendiente la app no
  arranca oculta.
- **Licencia:** Shard pasa a GPLv3 (§5, `LICENSE`,
  `docs/slint/licencias-f5.md`, `tools/licencias.py`: 768 crates, ningún
  conflicto).

**Paridad** (`tools/paridad.sh all`, informe en `docs/slint/paridad-f5/`):

| escena | SSIM | cajas ±2 px |
|---|---|---|
| settings_es | 0,9790 | 16/16 |
| settings_appearance_es | 0,9805 | 23/23 |
| settings_java_es | 0,9700 | 19/19 |
| settings_integrations_es | 0,9737 | 10/10 |
| settings_update_en | 0,9761 | 10/10 |
| first_run_welcome_es | 0,9728 | 15/15 |
| first_run_import_es | 0,9757 | 13/13 |
| first_run_account_en | 0,9872 | 14/14 |
| first_run_done_es | 0,9896 | 12/12 |
| doctor_es | 0,9703 | 8/8 |

Notas de las referencias:
- Las cajas de Ajustes solo cuentan lo que se ve en la ventana (Slint no
  expone lo recortado por el `Flickable`); la escena copia el desplazamiento
  de Flutter (`scroll_y` en el JSON).
- `first_run_account_en` no se regenera: Flutter aún muestra la tarjeta de
  cuenta Shard. La referencia es el golden con dos tarjetas y las cajas
  `choice-*` se midieron en él (nota en el JSON; el test de Flutter queda
  `skip`).
- `doctor_es` se abre sobre Instancias, no sobre el detalle (fase 3).

**Piezas compartidas nuevas:** `components/controls.slint` (`Switch`,
`Slider`, `SegmentedButton`, `ValueBox`, `MemorySlider`, `SettingRow`,
`Divider`), `Fmt.memory`/`Fmt.one-decimal` con separador decimal por
idioma, `Tag { dot }`, `TextField { font-family; font-size }`,
`Wrapped { spaced }` (interlineado de Flutter en todas las líneas, alto por
línea redondeado como el párrafo de Flutter; unificado con F4, que añadió
`TextStyle.nudge` y el reparto del interlineado en d7c9dc1), `prefs::save`/`UiPrefs::to_json`.

**Pruebas:** `tests/fase5.rs` (clics y teclado: idioma, cierre, interruptores,
estilo y acento → `ui.json`, memoria con el teclado y JVM con espera, instalar
Java con progreso y error, quitar clave con confirmación, copiar, buscar
versión; Doctor: informes viejos descartados, crash report, un arreglo a la
vez, sano, error; asistente completo de bienvenida a «Ir a Shard» y «Saltar»)
y `tests/nucleo_fase5.rs` (contra `lcore` real: `settings.json` y `ui.json`
cambian, Doctor sobre una instancia real e importación real de un
`.minecraft` de prueba con `$HOME` temporal).

**Pendiente / a mano:** autoarranque real en Windows y macOS; selector de
imagen (portal) y portapapeles en Wayland a mano; importar un Roxy real.
Fallo previo, no de esta fase: `core/tests/fixtures/update/payload.AppImage`
lo ignora `.gitignore` (`*.AppImage`), así que dos tests de `lcore::update`
fallan en cualquier checkout limpio.
