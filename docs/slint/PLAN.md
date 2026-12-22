# Shard → Slint: UI migration plan

Date: 2026-11-25 · Status: phases 0, 1, 2 and 5 delivered (3 and 4 in progress
in parallel).

Decision already made by Sebas: the whole UI moves from Flutter (`app/`) to Slint
(`ui/`), with practically identical UX. Flutter stays untouched in `app/` until
the cutover (phase 7). Measurements that justified it (Sebas's PC, niri): Slint
30 MB PSS versus 188 MB for Flutter, startup 131 ms versus 387 ms,
tray OK in Noctalia. Platforms: Linux (Wayland and X11), Windows and macOS.

Contents:

1. [Inventory of the Flutter app and its Slint equivalent](#1-inventory)
2. [Architecture](#2-architecture)
3. [Parity harness](#3-parity-harness)
4. [Phases](#4-phases)
5. [Slint license](#5-slint-license)
6. [Risks and mitigation](#6-risks-and-mitigation)
7. [Phase 0 results](#7-phase-0-results)
8. [Phase 1 results](#8-phase-1-results)
9. [Phase 2 results](#9-phase-2-results)
10. [Phase 5 results](#10-phase-5-results)

---

## 1. Inventory

App size: 124 `.dart` files, ~20.5 K hand-written lines in
`lib/ui` + `lib/core`. Bridge: 16 modules in `app/rust/src/api`, ~105
functions and an event stream. 46 goldens of 1280 × 800 in
`app/test/goldens`. Legend: ✅ done in F0 · ➖ direct equivalent in Slint
· ⚠️ gap (it has to be built) · 🔴 risk.

### 1.1 Routes and screens (go_router, `app/lib/app.dart`)

| Flutter route | Files | Slint | Goldens (parity scenes) | Phase |
|---|---|---|---|---|
| frame (`ShellRoute`) | `shell/app_shell.dart`, `title_bar.dart`, `backdrop.dart`, `update_banner.dart`, `ui_scale.dart` | ✅ `MainWindow` + `NavRail` + `TitleBar` + `Atmosphere`; `Route` enum instead of URL; ✅ (F1) background by style or image + blur + dimming (`Backdrop`), notices, UI scale, fade between routes, tooltips | all | 0 / 1 |
| `/instances` | `instances/instances_page.dart` | ✅ `screens/instances.slint` (grid, list, search, loading, error, empty, no results) | `instances_grid_es`, `instances_list_en` + 3 new scenes | 0 |
| `/` Home | `home/home_page.dart` (684) | ✅ `screens/home.slint` + `HomeState`; 4 styles (Grafito, Aurora, Paisaje, SebasPi with ASCII sphere) | `home_es`, `home_empty_en`, `home_error_es`, `home_downloading_es`, `home_style_*` ×4, `web_home_graphite_es` | 1 |
| `/instances/:id?tab=` | `instance_detail_page.dart` + 6 tabs (content, worlds, screenshots, backups, settings, logs) | ⚠️ `InstanceView { id, tab }` | `instance_*` ×7 | 3 |
| `/content` | `content/content_page.dart`, `project_sheet.dart`, `install.dart`, `modpack_dialog.dart` | ⚠️ search + side sheet | `content_search_es`, `content_curseforge_en`, `content_target_es`, `project_sheet_es`, `modpack_installing_es` | 4 |
| `/servers` | `servers/*` | ⚠️ list with ping, reorder | `servers_es`, `server_dialog_en` | 4 |
| `/skins` | `skins/skins_page.dart`, `skin_viewer.dart`, `skin_mesh.dart` | ✅ `screens/skins.slint` + viewer in Rust (`skin_mesh.rs`) | `skins_es`, `skins_offline_en` | 2 |
| `/settings` | `settings/settings_page.dart`, `appearance_group.dart`, `java_group.dart`, `curseforge_key_dialog.dart` | ✅ `screens/settings.slint` + `settings.rs` (all groups, Java, autostart, custom background, `AboutSlint`) | `settings_*` ×5 | 5 |
| `/welcome` | `first_run/first_run_page.dart` (1154) | ✅ `screens/first_run.slint` + `first_run.rs` (4 steps, import from Roxy and `.minecraft`; Microsoft and offline accounts only) | `first_run_*` ×4 | 5 |

Transitions: `_fade` between routes (260 ms) → animated `opacity` on the
route container. `Hero` (3 uses) → coordinated fade + scale; it is accepted that
the transition is not identical (there is no golden for transitions).

### 1.2 Dialogs and menus (19 `showDialog`/menus in 17 files)

| Dialog | Origin | Phase |
|---|---|---|
| «¿Cerrar Shard?» (Close Shard?: ask / background / remember) | `shell/app_shell.dart` | ✅ 0 |
| Accounts panel, Microsoft login (device code), offline account | `accounts/*` | ✅ 2 |
| Create instance, change version, trash, instance menu | `instances/*` | 3 |
| Restore backup, delete backup, full-screen screenshot (arrows ←/→) | `instances/backups_tab.dart`, `screenshots_tab.dart` | 3 |
| Modpack, project sheet | `content/*` | 4 |
| Server (add/edit), confirm delete | `servers/*` | 4 |
| Doctor, CurseForge key, confirm, text | `doctor/*`, `settings/*`, `widgets/common.dart` | ✅ 5 (Doctor and confirm; the CurseForge key is shared with Content, F4) |
| Dropdown selector (`select_button.dart`) | `widgets/` | 3 |

Base: ✅ `AppDialog` (scrim, panel with strong border and shadow, `@children`).

### 1.3 Components (`ui/widgets`, `ui/theme`)

| Flutter | Slint | Status |
|---|---|---|
| `tokens.dart`, `app_theme.dart`, `styles.dart` | `theme.slint`: `Palette` (AppColors), `Theme` (spacing, radii, motion, shadows, `blend`), `Type` (TextTheme) | ✅ Grafito; ⚠️ the other 3 styles and accents (F1) |
| Text (`TextTheme` with `height`) | `Txt`: same height as Flutter's paragraph and proportional distribution of the line spacing (Inter metrics) | ✅ |
| `FilledButton`, `OutlinedButton`, `TextButton`, `IconButton.outlined`, `SegmentedButton` | `buttons.slint` (48 touch area like Material) | ✅ |
| `PlayButton` (6 phases) | `PlayButton` (+ `large`) + `Fmt.launch-label` | ✅ with real progress (`launch.rs`) |
| `TextField` (filled, prefix, clear) | `inputs.slint` `TextField` | ✅ |
| `Checkbox`, `Switch`, `Slider` (`memory_slider`), `Tooltip`/`SideTooltip`, `Tag`, `Panel`, `SettingRow` | ✅ `Checkbox`; ✅ (F1, `components/common.slint`) `Panel`, `Tag`, `Overline`, `TonalIconButton`, tooltips (`TipArea` + `TipLayer`); ⚠️ the rest | 1–5 |
| `EmptyState`, `ErrorNote` (with «Detalles»), `SnackBar` (`showToast`) | `feedback.slint` | ✅ |
| `CircularProgressIndicator` | `Spinner` (arc with `Path`) | ✅ |
| `art.dart`: block landscape, instance icon, brand mark | ✅ landscape in Rust (`art.rs`, same hash and `Random` as Dart, tested), icon and brand mark in Slint | ✅ |
| `atmosphere.dart` (animated Grafito background) | `Atmosphere` | ✅ |
| `avatar.dart` (generated face / skin face) | `PlayerAvatar` + `face.rs` | ✅ generated; ⚠️ downloaded skin (F2) |
| `ascii_sphere.dart`, `backdrop.dart` (image + blur + dimming) | ✅ `backdrop.rs`: sphere painted on the CPU at 15 fps with atlas and bilinear sampling like `drawAtlas`; three-box blur (like Skia) when the size or the setting changes | 1 |
| `smooth_scroll.dart` (smooth wheel) | native `Flickable`; ⚠️ compare the feel by hand | 1 |
| `skin_mesh.dart`, `skin_viewer.dart` | 🔴 see risks | 2 |
| `launch_feedback.dart`, `crash_banner.dart`, `update_banner.dart` | ✅ `LaunchFailureNote` (feedback.slint), `components/banners.slint` + `notices.rs` | 1 |
| `media.dart` (mod icons by URL, cache) | ⚠️ download in tokio + `Image::from_rgba8` | 3 |
| `material_symbols_icons` | ✅ subset of Material Symbols Rounded with the same axes as Flutter (`tools/slint/subset_icons.py`, reads `icons.slint`) | ✅ |

### 1.4 Animations

| Flutter (uses) | Slint |
|---|---|
| `AnimatedContainer` (12), `AnimatedOpacity` (6), `AnimatedPositioned` (1) | `animate <prop> { duration; easing }` (✅ in hover, rail, Play, notice) |
| `AnimatedSlide` (2), `AnimatedSwitcher` (2) | `animate x/y` + `opacity`; switcher = two children with cross-faded opacity |
| `AnimationController` (2), `Ticker` (9), `CustomPaint` (16) | `animation-tick()` (background ✅), Rust `Timer` for what should not run at 60 fps |
| `Hero` (3) | ⚠️ fade + scale (accepted difference) |
| `Motion.emphasized` `Cubic(0.16, 1, 0.3, 1)`, `easeOutCubic` | `cubic-bezier(...)` |
| Performance mode / reduce motion | ✅ `Theme.motion = false` and still background (`ui.json` `performance`) |

### 1.5 Loading, error and empty states

Each screen with data has the four Riverpod `AsyncValue` states:
loading (`Spinner`), error (`ErrorNote` with the error kind text and detail),
empty (`EmptyState`) and data. In Slint: `enum LoadState { loading, ready,
failed }` per screen in its global and Rust decides which. Error texts: ✅
`errors.rs` uses the same `kind → ARB key` table as `errors.dart`.

### 1.6 Keyboard shortcuts

Few: ←/→ arrows in the screenshot viewer, Esc to close dialogs,
Enter to accept in fields, wheel with modifiers for horizontal scrolling
(`smooth_scroll.dart`). Slint: `FocusScope`/`key-pressed` in the
component; `TextInput.accepted`. Phases 3 and 5.

### 1.7 i18n

`ui/i18n/app_{es,en}.arb` (formerly `app/lib/l10n`): 633 keys, 27 plurals (with `=0` in
some), 108 with arguments, no `select`. ✅ `build.rs` converts the ARB files
to gettext catalogs and Slint bundles them (`@tr("clave")`, no context).
The ARB files remain the only source of texts. Conventions in
`ui/src/arb.rs`: arguments `{0}`, `{1}`… in the order of the template
(`app_es.arb`), plural variable `{n}`, `=0` as key `<clave>.zero`.
Language: core setting → system language → Spanish (same as
`app.dart`). For the little that is formatted in Rust there is `i18n::text`. Relative
dates and play time: ✅ `fmt.slint` (same rules as `format.dart`).
✅ A test fails if a `@tr` uses a key that does not exist in both ARB files.

### 1.8 Settings and preferences

- Core (`settings.json`, via `lcore`): language, Azure client,
  `close_behavior` (✅ used), several games, default memory and JVM,
  Java per version, simultaneous downloads, check for updates.
- UI (`<datos>/ui.json`, the same file Flutter reads): `style`,
  `accent`, `background`, `image`, `blur`, `dim`, `performance` (✅ read),
  `first_run_done`.

### 1.9 Window, tray and system

| Flutter | Slint | Status |
|---|---|---|
| `window_manager`: frameless, 1280 × 800, minimum 960 × 600, drag, double click maximizes, min/max/close | `no-frame`, `WindowMoveArea` + `double-clicked`, `set_minimized`/`set_maximized` | ✅ ⚠️ resize from the edge (risks) |
| `close_behavior` (ask / tray / quit), Alt+F4 | `Shell` + `on_close_requested` | ✅ |
| `tray_manager`: open, play the last one, quit; click opens | `SystemTrayIcon` (SNI/ksni on Linux) | ✅ |
| `--background` (hidden startup) | `shard-ui --background` | ✅ |
| `launch_at_startup` | ⚠️ `auto-launch` crate (registry, LaunchAgent, `.desktop`) | 6 |
| `file_selector` (modpack, background, skin) | ⚠️ `rfd` (XDG portal on Linux) | 1–4 |
| `url_launcher` (15) | ⚠️ `open` crate / `webbrowser` | 2–5 |
| `ui_scale.dart` | ✅ window scale factor = system × UI (`appearance.rs`), minimum 960 × 600 at system scale | 1 |

### 1.10 Core events

`lcore::events::Event`: `Progress`, `TaskFinished`, `AccountsChanged`,
`GameStarted`, `GameLog`, `GameCrashed`, `GameExited`. ✅ F0 listens to
`GameStarted`/`GameExited`/`GameCrashed`/`AccountsChanged` (game state
in cards and in the title bar, reload). ⚠️ `Progress` and
`TaskFinished` (downloads, launch with progress) in F1; `GameLog` with the
same grouping of 50 ms / 200 lines as the bridge, in F3 (console).

---

## 2. Architecture

```
shard-launcher/
  core/          lcore (unchanged)
  app/           Flutter, untouched until the cutover
  ui/            crate shard-ui (binary shard-ui)
    build.rs     ARB → .po and UI compilation
    slint/       theme, icons, fmt, components/*, screens/*, app.slint
    src/
      main.rs        thin layer: arguments, tokio, core, window, tray
      controller.rs  Rust state → Slint globals/models; callbacks
      backend.rs     tasks against lcore on tokio and core events
      window.rs      close, tray, background
      instances.rs   pure screen logic (order, search, phases)
      art.rs face.rs procedural art (same result as Dart)
      arb.rs i18n.rs errors.rs prefs.rs fixtures.rs
    tests/       paridad.rs, contraste.rs, interaccion.rs
  tools/         paridad.sh, paridad/, medir.sh, slint/
```

**`ui` uses `lcore` directly.** No serialization or mirror types: a
`Backend { core: lcore::Core, rt: tokio::Handle }` calls the core.

**State: Rust is the source of truth.** Each screen has:
- a pure, tested Rust model (`instances::Model`: list, search, view,
  launch phases);
- an `export global <Pantalla>State` in Slint with `in` properties and
  callbacks;
- `Controller::refresh` copies the model to the UI (`VecModel` updated row
  by row: without recreating elements, without losing hover).
Slint only keeps view state (hover, focus, text being typed). Whatever
must persist or affect other screens goes back to Rust through a callback.

**Threads.** The UI runs on the main thread (Slint event loop). The
core runs on a 2-thread tokio runtime. Each action is
`rt.spawn(async { … core … ; post(move |ctl| ctl.…) })`; `post` uses
`slint::invoke_from_event_loop`. The UI never waits for the core, except at
startup (`Core::open` and settings: reading a few local JSON files, to paint the
first frame already with language and settings; measured: 70 ms to the first
frame from `main`).

**The ~105 bridge functions.** They disappear as a layer: each was
`on_rt(core.xxx())` + conversion to flat types. In Slint they become methods of
`Backend` (or of the controller of their screen) that call `lcore` and
deliver the result with `post`:

| Bridge module | Functions | Where it goes | Phase |
|---|---|---|---|
| `app` (start, events, logs) | 6 | `main.rs` + `backend::pump_events` ✅ | 0 / 3 |
| `instances` | 12 | `backend` + `instances.rs` (list ✅, launch ✅) | 0 / 3 |
| `accounts`, `skins` | 7 + 6 | `accounts` | 2 |
| `worlds`, `backups`, `import` | 9 + 8 + 5 | `instance_detail` | 3 / 5 |
| `content` | 16 | `content` | 4 |
| `servers` | 7 | `servers` | 4 |
| `settings`, `java`, `ui_prefs`, `update`, `doctor` | 3 + 2 + 3 + 3 + 2 | `settings` (`prefs.rs` ✅ read) | 1 / 5 |

**Event stream.** `core.subscribe()` (tokio broadcast) → a task
distributes to the controllers with `post`. Game logs are grouped
(50 ms or 200 lines) before crossing to the UI thread, as today.

**Fake data.** `fixtures.rs` = `fake_bridge.dart` (same ids, names,
relative dates). The parity harness and the interaction tests use it, and
`shard-ui --seed DIR` writes it with `lcore` for `tools/medir.sh`. In each
phase the part of `fake_bridge.dart` that is needed gets ported.

**Renderer.** Software by default (it is the one that gave 30 MB); `SLINT_BACKEND`
allows FemtoVG/OpenGL. The same software renderer paints the parity
scenes, so what is compared is what the user sees.

---

## 3. Parity harness

Used in all phases. One command:

```sh
tools/paridad.sh <escena|all> [--refs] [--out DIR] [--no-fail]
```

1. **Flutter references** (`tools/paridad/ref/<escena>.{png,json}`, in the
   repo). `tools/paridad/flutter/parity_ref_test.dart` generates them with
   `flutter test` (`--refs`): same `pumpApp`, `FakeBridge`, fonts and
   1280 × 800 as the goldens; scenes that repeat a golden give the same
   PNG byte for byte (`instances_grid_es` = golden). The JSON carries the boxes of
   the key elements and the instant of the animated background. The test lives outside
   `app/` and is only copied to run it. CI does not need Flutter.
2. **Slint capture** (`ui/tests/paridad.rs`): Slint test backend
   with the real software renderer, no window or GPU, simulated time,
   scale 1, background still at the same instant as the reference, same
   data (`fixtures`). It exports PNG and boxes by `accessible-id`. The
   interactions of the scene (typing in the search box) are real keyboard
   events and clicks.
3. **Comparison** (`tools/paridad/compare.py`): global SSIM ≥ 0.97 per
   scene; boxes ±2 px (`txt-*` texts: x, y and height; `*-play` buttons, which are
   anchored to the right and measure what their text measures: right edge, y and height);
   Flutter | Slint | differences image; `informe.html`, `informe.md`,
   `informe.json`. It exits with an error if anything fails.

**Interaction tests** (`ui/tests/interaccion.rs`): clicks and keyboard
on the UI and assertions on the state (Rust model, Slint globals,
actions requested from the core), not on pixels.

**Performance** (`tools/medir.sh`): startup to the first frame, RSS and
PSS at 10 s, idle CPU, RSS/PSS after 30 s of automated use, tray
(menu + «Salir») and size. Median of N repetitions, Flutter versus Slint
with the same data.

**Adding a scene** (each phase): a `testWidgets` in
`parity_ref_test.dart` with its boxes (`put('nombre', finder)`), `--refs`, and
the same scene in `SCENES` of `ui/tests/escenas/mod.rs` with `accessible-id` on the
elements. A screen is done when it passes the harness **and** Sebas sees it
right in the report.

---

## 4. Phases

Vertical (one screen or a full flow), ordered by risk, always
compilable and usable: whatever does not exist yet shows its title and breaks
nothing. Estimate in agent threads (like F0, which was one).

| Phase | Content | Why in this order | Done when | Threads |
|---|---|---|---|---|
| **0** ✅ | Base (theme, components, frame, tray, close, i18n), Instances, harness, measurement, CI | — | see §7 | 1 |
| **1** | Home with the 4 styles, background with image + blur + dimming, accent from image (`material-colors`), ASCII sphere, update and failure banners, launch flow with progress (`Progress`/`TaskFinished`), UI scale, tooltips, transition between routes | It is the main screen and concentrates the visual risks (blur, styles, animations) | 10 home goldens + `update_banner_es`, `crash_banner_es` ≥ 0.97 and boxes ±2 px; accent test = same color as Flutter on 4 images; launch a real instance | 2–3 |
| **2** ✅ | Accounts (panel, Microsoft with code, offline, Shard/Yggdrasil), skins with 3D viewer, capes, skin faces in the rail | The 3D viewer is the biggest technical risk | `accounts_panel_es`, `ms_login_es`, `offline_account_en`, `skins_es`, `skins_offline_en`; viewer geometry with tests against `skin_mesh.dart`; real login tested by hand | 2 |
| **3** | Instance detail (6 tabs), live console, create instance, change version, trash, backups, worlds, screenshots | A lot of volume; the console is the performance risk | `instance_*` ×7, `create_instance_es`, `change_version_es`, `trash_en`, `backup_restore_es`, `instance_menu_es`; console with 5000 lines without dropping below 60 fps | 3 |
| **4** | Content (Modrinth/CurseForge, sheet, installation, modpacks) and Servers | Network and lists with images | `content_*` ×3, `project_sheet_es`, `modpack_installing_es`, `servers_es`, `server_dialog_en` | 2 |
| **5** ✅ | Settings (all groups, Java, About with `AboutSlint`), first run (4 steps, import), Doctor | Forms, low risk | `settings_*` ×5, `first_run_*` ×4, `doctor_es` | 2 |
| **6** | Platform: Windows and macOS tested by hand, autostart, frameless resize, accessibility (Orca/Narrator), IME, HiDPI 1.25/1.5/2, packaging (AppImage/Flatpak/pacman, MSI, dmg) | What the harness does not see | checklist per platform (niri, GNOME, KDE, X11, Windows 11, macOS) and `medir.sh` on Sebas's PC | 2 |
| **7** | Cutover: one version with both UIs, then delete `app/` and `app/rust` | — | one week of use by Sebas without regressions; plan in [`F7-corte.md`](F7-corte.md) | 1 |

Total remaining: **~14–15 threads** (12 if "similar" parity is accepted on
the rarely used screens).

---

## 5. Slint license

**Decision (Sebas, phase 5): Shard is free software under GPLv3**
(`LICENSE`, `license = "GPL-3.0-only"` in the Cargo workspace, `lcore`,
`shard-ui` and the bridge). Slint is used under its GPLv3 license (one of the three
in its SPDX header: `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR
LicenseRef-Slint-Software-3.0`), so there is no attribution obligation:
the `AboutSlint` widget at the bottom of Settings stays as a courtesy.

The other two options, for the record: Royalty-free 2.0 (free, requires
showing `AboutSlint` in «Acerca de» (About) or the badge on the downloads website) and the
commercial one (paid). With GPLv3 neither is needed.

Compatibility of the dependencies with GPLv3 (reviewed in F5 with
`cargo metadata`, all dependencies of `lcore` and `shard-ui`): see
`docs/slint/licencias-f5.md`.

---

## 6. Risks and mitigation

| Risk | Prob. | Impact | Mitigation |
|---|---|---|---|
| **Fractional fonts in the software renderer** (new, measured in F0): Slint 1.19 rasterizes the glyph at a truncated integer pixel (13.5 px → 13 px; `fonts.rs`, `cast()` to `i16`) even if the layout uses 13.5. It shows in the body text (13.5) and at 1.25×/1.5× | certain | low-medium | the harness absorbs it (SSIM 0.978–0.991); open an issue/PR in Slint to round or use fractional sizes; alternative: integer sizes in the theme (13 or 14) if Sebas prefers it by eye; FemtoVG/Skia do not have the problem (more RAM) |
| Text and IME (accents, dead keys, CJK) | medium | medium | F0 tests "technical" with keyboard events; F6 by hand: dead keys on X11/Wayland/Windows, fcitx/ibus; Slint uses winit's IME |
| Accessibility | medium | low-medium | Slint uses AccessKit; F0 already gives role and label to buttons, tabs, checkboxes and fields (tests find them by label); F6 with Orca and Narrator |
| HiDPI | medium | medium | per-screen scale from winit; card art painted at physical scale (✅); F6 at 1.25/1.5/2 and parity scenes at 2× |
| Windows / macOS | medium | medium | CI builds and passes the tests on both (F0); by hand in F6: tray (Shell_NotifyIcon / NSStatusItem), frameless window, `WindowMoveArea`, autostart |
| Resizing a frameless window | high | medium | winit does not add resize borders without decorations: border zones with `drag_resize_window` (winit, feature `unstable-winit-030`) ✅ in F1; still to be tested by hand on each platform (F6) |
| **Text baseline** (new, F1): Slint rounds the baseline and truncates the glyph edge (`glyph.y.truncate()`); Skia does not. Depending on the style the glyph ends up ~1 px lower than in Flutter (bodySmall, labelSmall, bodyMedium) | certain | low | the harness absorbs it (SSIM 0.970–0.976 on Home); measured per style with `TextPainter` in Flutter; correcting it by hand per style was not done because at other scales the error is different |
| 3D skin viewer | medium | high | Slint does not paint textured triangles: geometry of `skin_mesh.dart` ported to pure Rust with tests, own rasterizing (orthographic, faces per texel in painter's order) to an image; F2 starts here |
| Background blur | certain | low | there is no blur filter: image blurred in Rust when the background/sigma changes (`image`/`fast_image_resize`), cached |
| Implicit animations and `Hero` | certain | low | `animate` covers almost everything; `Hero` → fade + scale; capture transitions at 0/50/100 % if needed |
| Tray without an SNI host | low | low | without a watcher (Bash, GNOME without an extension) `SystemTrayIcon` fails: Shard logs it and, like Flutter, only minimizes; `tools/slint/sni-watcher.py` to measure without a panel |
| Slint dependency (version changes) | low | medium | pinned version (`=1.19.0`); bump the version in its own PR with the harness green |

---

## 7. Phase 0 results

**Parity** (`tools/paridad.sh all`, report in `docs/slint/paridad-f0/`):

| scene | SSIM | boxes ±2 px |
|---|---|---|
| instances_grid_es (= golden, byte for byte) | 0.9781 | 24/24 |
| instances_list_en (= golden) | 0.9798 | 23/23 |
| instances_empty_es | 0.9786 | 9/9 |
| instances_search_es | 0.9885 | 11/11 |
| instances_noresults_es | 0.9908 | 8/8 |

What remains of the difference is almost all glyph edges (Skia versus
Slint's rasterizer) and the truncation from 13.5 px to 13 px (risks).

**Performance** (`tools/medir.sh --runs 3`, median; data in
`docs/slint/medicion-f0/`). Bash machine: i5-12450H, no accessible GPU:
weston headless + Xwayland, **both apps paint in software**. With a real GPU
Flutter drops a lot (on Sebas's PC: 188 MB); the table is valid as a
relative comparison on the same machine. It has to be repeated on Sebas's PC
and on Windows.

| metric (animated background) | Flutter | Slint | Slint/Flutter |
|---|---|---|---|
| startup until the window is visible | 288 ms | 92 ms | 32 % |
| PSS at 10 s | 283.6 MB | 32.4 MB | 11 % |
| PSS after 30 s of use | 291.0 MB | 33.6 MB | 12 % |
| idle CPU | 654.8 % | 31.7 % | 5 % |
| idle CPU, still background | 0.5 % | 0.1 % | — |
| tray (menu + «Salir», 6/6) | yes | yes | |
| binary / bundle (tar.zst -19) | 17.3 MB | 12.0 MB | 69 % |

**Tests:** 16 unit tests, 1 parity-scenes test, 1 interaction test with 8
cases (search with accents, list/grid, Play and open, game
running, loading/error/empty, rail, close dialog, no tray).

---

## 8. Phase 1 results

**Parity** (`tools/paridad.sh all`, report and side-by-side captures in
`docs/slint/paridad-f1/`). New references created with the F0 method
(`parity_ref_test.dart`, `--refs`): they come out byte-for-byte identical to their
goldens, except `home_empty_en`, which already includes the «Cuenta Shard» button that
`main` added to Flutter without regenerating its golden.

| scene | SSIM | boxes ±2 px |
|---|---|---|
| home_es | 0.9758 | 19/19 |
| home_downloading_es | 0.9700 | 20/20 |
| home_error_es | 0.9720 | 20/20 |
| home_empty_en | 0.9708 | 8/8 |
| home_style_graphite_es | 0.9757 | 19/19 |
| home_style_sebaspi_es | 0.9701 | 19/19 |
| home_style_landscape_es | 0.9731 | 19/19 |
| home_style_aurora_es | 0.9755 | 19/19 |
| web_home_graphite_es | 0.9755 | 19/19 |
| update_banner_es | 0.9727 | 20/20 |
| crash_banner_es | 0.9738 | 20/20 |

The F0 ones keep passing and go up a little (0.978–0.992) thanks to two fixes to
shared components (`EmptyState` box, activity pill).
`compare.py` now composites transparent areas over black before comparing
(web scene) and has the `*-btn` rule (button anchored to the left: x, y,
height). The two tightest (0.9700 and 0.9701) are so because of the text (baseline,
see risks) and the grain of the sphere.

**Done in Rust (pure and tested):** `theme.rs` (palettes of the 4 styles,
`AccentSet.fromSeed`, brand tones), `prefs.rs` (all of `ui.json`),
`accent.rs` (accent from image: same color as Flutter on 6 images; Wu,
k-means and Skia's scaling were ported because the crate gives another color),
`launch.rs` (machine of `launch.dart`: progress tasks per instance,
«Iniciando» with a ready line or 20 s, failures and closes), `notices.rs`
(new version and unexpected close), `home.rs` (chosen instance,
recent, ping, intl compact numbers), `backdrop.rs`, `appearance.rs`.

**Real launch** (`cargo run -p shard-ui --example lanzar_real`): with
a b1.7.3 instance and an offline account, one click on «Jugar» downloads Java 8,
libraries and assets with progress (`Descargando 1/10`), goes to «Iniciando» and to «En
juego» in 12 s (also in «En marcha» and in the pill); when the game is killed
«Reintentar», the failure note and the unexpected close notice appear. Captures in
`docs/slint/paridad-f1/lanzamiento-real/`. The click goes through Slint's test
backend: in weston without a screen Xwayland crashes with xdotool clicks.

**Idle CPU** (release, software, Xwayland without GPU, 10 s): Grafito 35 %,
SebasPi (sphere at 15 fps) 21 %, Aurora and Paisaje 0 %. PSS in Home
52–65 MB (not repeated with `medir.sh`).

**Tests:** 47 unit, 16 parity scenes, 18 interaction cases
(change instance, play with progress up to «En juego», «Iniciando» timer,
failure and closing the note, close notice with «Diagnosticar» and «Ver
registros», new version with install/restart/what's new, enter a
server, no account or instances, rail tooltip, styles and UI scale).

**Pending for other phases:** «Diagnosticar» (Doctor, F5), «Ver registros» and
open instance (F3), accounts panel and sign-up (F2), add server (F4):
the buttons call `Actions` and today only leave a trace. Fade between routes:
the new section enters with a fade; the old one leaves without it (no golden).

---

## 9. Phase 2 results

Accounts (panel, Microsoft login with code, offline sign-up,
saved accounts that are unavailable and remove with confirmation,
active account in the rail with the face of its skin) and Skins (rotatable
3D viewer with front and back, change skin by PNG or URL, classic or
slim, reset, capes), with the real core (`accounts_backend.rs`).

**Parity** (`tools/paridad.sh all`, report in `docs/slint/paridad-f2/`).
The account references open the panel and the dialogs over Instances, not
over Home like the goldens, so as not to depend on phase 1.

| scene | SSIM | boxes ±2 px |
|---|---|---|
| accounts_panel_es | 0.9778 | 8/8 |
| ms_login_es | 0.9727 | 8/8 |
| offline_account_en | 0.9753 | 6/6 |
| skins_es | 0.9758 | 17/17 |
| skins_offline_en | 0.9766 | 5/5 |

**3D viewer.** `skin_mesh.rs` ports `skin_mesh.dart` (boxes, UV, poses, light per
face, painter's order with the same `List.sort` as Dart, which is not stable and
decides the seams) and rasterizes the triangles like Skia without antialiasing.
`skin_mesh::tests::igual_que_flutter` compares it with what
`SkinViewer` paints in Flutter (`tools/paridad/flutter/skin_mesh_ref_test.dart`):
same number of quadrilaterals and ≤ 0.033 % different pixels in 4 cases.

**Tests:** `tests/cuentas.rs` (clicks and keyboard; panel, switch and remove
account, offline sign-up with validation and Enter, login with countdown,
expiry, retry and cancel, skins: model, URL, valid and invalid
PNG, capes, reset, drag and double click in the viewer, no-account
and offline states, and old disabled accounts) and
`tests/nucleo_cuentas.rs` (accounts against real `lcore` in a temporary folder).

**New shared pieces** (for the next phases):
- `components/panels.slint`: `Panel`, `SectionTitle`, `Tag`, `ColorBadge`.
- `components/feedback.slint`: `FormDialog` (= `AppDialog` of common.dart, with
  icon), `DialogActions`, `ConfirmDialog` (= `confirm()`); `EmptyState` with
  `action-icon-size`.
- `components/inputs.slint`: `LabeledField` (floating label, help, error).
- `components/buttons.slint`: `FilledButton` without minimum width, with `danger`,
  `busy` and `icon-size`; `OutlinedButton` and `TextButton` with a 48
  touch area like Material, and `TextButton` with icon and `enabled`.
- `Para` with the line height of the style (`line-height-factor`).
- `media.rs` (remote images in the same cache as Flutter),
  `errors::Failure`, `fixtures::Recorder`.
- Parity lesson: in Flutter the border of a `Container` also pushes the
  child (padding + 1); the viewer measures 444 × 549, not 446 × 551.

**Pending:** full real Microsoft login, by hand (needs Sebas);
feel of the viewer drag, by hand.

## 10. Phase 3 results

Instance detail (header with landscape, folder, «Más opciones» menu,
Play; failure note; 6 tabs) and the instance dialogs, with the real
core. Each tab or dialog has its controller in Rust
(`instance.rs` and, subscribed to `DetailEvent`, `inst_content.rs`, `worlds.rs`,
`screenshots.rs`, `backups.rs`, `console.rs`, `inst_settings.rs`,
`create_instance.rs`, `change_version.rs`, `trash.rs`) with its actions trait
(`CoreX` against `lcore`, `fixtures::Recorder` in tests).

**Parity** (`tools/paridad.sh all`, report in `docs/slint/paridad-f3/`):

| scene | SSIM | boxes ±2 px |
|---|---|---|
| instance_menu_es | 0.9718 | 16/16 |
| instance_content_es | 0.9773 | 54/54 |
| instance_worlds_es | 0.9758 | 40/40 |
| instance_screenshots_es | 0.9780 | 26/26 |
| instance_backups_es | 0.9723 | 44/44 |
| instance_logs_es | 0.9745 | 29/29 |
| instance_settings_es | 0.9727 | 28/28 |
| change_version_es | 0.9792 | 40/40 |
| trash_en | 0.9740 | 18/18 |
| **backup_restore_es** | **0.9642** | 24/24 |
| **create_instance_es** | **0.9675** | 22/22 |

The two that do not reach 0.97 have pixel-exact geometry (all the boxes,
background colors and the baseline of each text measured per profile, ±0.5 px);
they lose on the glyph shape of the 13.5 px texts, which fill those
dialogs: it is the risk of §6 (Slint rasterizes at 13 px). Tried without success,
all over the 38 scenes: rasterizing at 14 compensating the advance with
`letter-spacing` (35 → 31 scenes), weight 500 for bodyMedium/bodySmall
(→ 25), a 0.25 px `stroke` of the text color (→ 33), the `showDialog` scrim
at `Colors.black54` (no effect). The real fix is in
Slint (fractional glyph size in `i-slint-renderer-software`: the size
is an `i16` from `match_font`); it is left as Sebas's decision.

**Console:** virtualized list (`ListView`), bounded buffer and batches of 50 ms
or 200 lines like the bridge (`backend::pump_events`). With 5000 lines, at
1280 × 800 with the software renderer and `opt-level=3`: frame of
14–15 ms (still, scrolling and with 200 lines arriving; empty window 12.4 ms),
under 16.7 ms. Command in `tests/instancia_registros.rs`.

**Tests:** `tests/instancia_{contenido,mundos,copias,registros,ajustes,dialogos}.rs`
(clicks and keyboard on the UI, what is asked of the core and the state) and
`tests/nucleo_{contenido,mundos,copias,dialogos}.rs` (against real `lcore` in
a temporary folder, no network: what is left on disk). Pure logic with tests
in each module (filters, dates, sizes, validation, trash days…).

**New shared pieces:** `components/menu.slint` (`MenuPanel`,
`MenuEntry`, `MenuDivider`, in a layer and not in `PopupWindow`, which the harness
does not measure); `PlayButton { medium }`; `LabeledField.select-all()` and
`text-size` (bodyLarge by default); `SegmentedButton` with `icons` and
`enabled`; in `Controller`: `open_instance(id, tab)`, `show_logs`,
`set_opener`, `set_dialog_hooks`, `actions()`, `instance_item`,
`launch_failure`, `now()`. Core: `Core::add_datapack`.

**Differences with Flutter:** Worlds adds datapacks with a file picker
(Flutter sent you to Content); the console discards late lines from a previous
game and starts empty if the game was already open at startup.

**Pending:** «Añadir»/«Explorar» of the instance's Content only navigates to
Content (instance and type are not passed yet); Escape does not close the dialogs;
not tested with network (Minecraft versions/loaders, updating and identifying
content) or the real clipboard; by hand: wheel with 5000 lines.

## 11. Phase 4 results

(Numbered 11 to leave 10 for phase 3, which is integrated later.)

Content (search in Modrinth and CurseForge with filters, types and infinite
scroll; target when entering from an instance; side sheet with compatible
versions, «Ya está instalado» and installation; modpacks from the sheet, a
file or a URL, with progress of the `modpack` stage; CurseForge API key
in the keyring) and Servers (reorderable list with live status,
«Entrar» with its instance and account, add/edit with validation, copy,
remove with confirmation, import from `servers.dat`), with the real core
(`content_backend.rs`, `servers::CoreServers`, `curseforge::CoreKeys`).

**Parity** (`tools/paridad.sh all`, report in `docs/slint/paridad-f4/`).
The references come out byte-for-byte identical to Flutter's goldens.

| scene | SSIM | boxes ±2 px |
|---|---|---|
| content_search_es | 0.9733 | 33/33 |
| content_target_es | 0.9707 | 34/34 |
| content_curseforge_en | 0.9791 | 16/16 |
| project_sheet_es | 0.9726 | 16/16 |
| modpack_installing_es | 0.9702 | 7/7 |
| servers_es | 0.9769 | 17/17 |
| server_dialog_en | 0.9712 | 9/9 |

**Tests:** `tests/contenido.rs` (clicks and keyboard: search by
generations, wait while typing, types, error and retry, next page
on scrolling down, sheet with versions, install a version or the latest, error on
install, target with «Instalado», «Volver a la instancia», CurseForge without a
key until it is saved, modpack by file and URL with progress, old
attempts, error and open the instance; Servers: «Entrar», refresh status,
dialog with validation and Enter, edit, copy, remove with confirmation,
import and drag to reorder) and `tests/nucleo_servidores.rs` (the same
against real `lcore` in a temporary folder: `servers.json` changes as it
should; Content answers the first search, with or without network).

**New or changed shared pieces** (for the next phases):
- `components/select.slint`: `SelectButton` + `SelectMenuLayer` (menu in its
  own layer). Slint rule learned: no layout may be a direct
  child of a component with `preferred-width: lay.preferred-width` outside
  `lay`, because it passes its maximum width to it.
- `components/pills.slint`: `PillTabs`.
- `components/curseforge_key.slint` + `curseforge.rs`: `CurseforgeKey`
  (Settings also uses it).
- `TextStyle.nudge`: vertical glyph correction measured with the harness
  (body-medium −2, body-small/label-medium/label-small −1). `Wrapped.spaced`
  (from F5) also fixes the distribution of the line spacing (Slint half and half,
  Flutter according to the ascent).
- Fields (`TextField`, `LabeledField`): typed text in body-large (15),
  like Flutter. `OutlinedButton` with `enabled` and `visible-height`.
- Parity lesson: in rows of odd height, Flutter sends the half pixel of
  the centering downward (`ceil`).

**Pending for F3** (in `main` there is no instance detail yet; when rebasing
F3 onto F4):
- `InstContent::go_browse(id, kind)` →
  `crate::content::with(|c| c.open_for(id, Some(kind), None))` (with the world
  in datapacks); `open_for` already sets version, loader, type and the route.
- `content.rs`: «Volver a la instancia» (`back_to_instance`) →
  `self.shell.open_instance(&id, Some(InstanceTab::Content))`, and «Abrir
  instancia» after a modpack (`modpack_open_instance`) →
  `self.shell.open_instance(&id, None)`. Today they call
  `Actions::open_instance`, which in `main` only leaves a log.

**Pending:** test a real mod and modpack installation by hand with
network; dragging servers by hand (feel).
---

## 10. Phase 5 results

Settings, Doctor and first run, against the real core.

- **Settings** (`screens/settings.slint`, `settings.rs`, `settings_backend.rs`):
  General (language at once, on close, several games, autostart with
  `auto-launch`: `.desktop` on Linux, registry on Windows, LaunchAgent on
  macOS; in AppImage it uses `$APPIMAGE` and in Flatpak `flatpak run`), Appearance
  (4 styles with still thumbnail, own background copied to
  `<datos>/backgrounds/`, accent of the style/automatic/preset, blur,
  dimming, performance mode → `ui.json`, same keys as Flutter),
  Game (memory up to the machine's RAM with `sysinfo`, JVM arguments),
  Java (detected, install 8/17/21/25 with progress), Downloads,
  Integrations (CurseForge key with the F4 shared dialog,
  `CurseforgeKey`; removing asks for confirmation) and About (version, check for
  updates, data folder to the clipboard with `arboard`,
  `AboutSlint` as a courtesy). The sliders and the text are saved after
  400/500 ms like Flutter; when leaving the page what is pending is saved.
- **Doctor** (`screens/doctor.slint`, `doctor.rs`): opened from «Diagnosticar»
  (`Actions::diagnose`, the same point the F3 detail menu uses),
  analyzes with `Core::diagnose`, applies fixes (one at a time; it analyzes
  again and reloads the instances) and opens the crash report with `open`.
- **First run** (`screens/first_run.slint`, `first_run.rs`): it is decided
  before painting (`needs_first_run`, like `main.dart`); language, import from
  Roxy and `.minecraft` simulating first (plan and then real import with
  progress), account (**Microsoft and offline only**: Sebas's decision, no
  Shard accounts) and summary; «Saltar» or «Ir a Shard» write
  `first_run_done` in `ui.json`. With the wizard pending the app does not
  start hidden.
- **License:** Shard moves to GPLv3 (§5, `LICENSE`,
  `docs/slint/licencias-f5.md`, `tools/licencias.py`: 768 crates, no
  conflicts).

**Parity** (`tools/paridad.sh all`, report in `docs/slint/paridad-f5/`):

| scene | SSIM | boxes ±2 px |
|---|---|---|
| settings_es | 0.9790 | 16/16 |
| settings_appearance_es | 0.9805 | 23/23 |
| settings_java_es | 0.9700 | 19/19 |
| settings_integrations_es | 0.9737 | 10/10 |
| settings_update_en | 0.9761 | 10/10 |
| first_run_welcome_es | 0.9728 | 15/15 |
| first_run_import_es | 0.9757 | 13/13 |
| first_run_account_en | 0.9872 | 14/14 |
| first_run_done_es | 0.9896 | 12/12 |
| doctor_es | 0.9703 | 8/8 |

Notes on the references:
- The Settings boxes only count what is visible in the window (Slint does not
  expose what is clipped by the `Flickable`); the scene copies Flutter's
  scroll offset (`scroll_y` in the JSON).
- `first_run_account_en` is not regenerated: Flutter still shows the Shard
  account card. The reference is the golden with two cards and the
  `choice-*` boxes were measured on it (note in the JSON; the Flutter test is left
  as `skip`).
- `doctor_es` opens over Instances, not over the detail (phase 3).

**New shared pieces:** `components/controls.slint` (`Switch`,
`Slider`, `SegmentedButton`, `ValueBox`, `MemorySlider`, `SettingRow`,
`Divider`), `Fmt.memory`/`Fmt.one-decimal` with decimal separator by
language, `Tag { dot }`, `TextField { font-family; font-size }`,
`Wrapped { spaced }` (Flutter's line spacing on all lines, height per
line rounded like Flutter's paragraph; unified with F4, which added
`TextStyle.nudge` and the line spacing distribution in d7c9dc1), `prefs::save`/`UiPrefs::to_json`.

**Tests:** `tests/fase5.rs` (clicks and keyboard: language, close, switches,
style and accent → `ui.json`, memory with the keyboard and JVM with wait, install
Java with progress and error, remove key with confirmation, copy, search
version; Doctor: old reports discarded, crash report, one fix at a
time, healthy, error; full wizard from welcome to «Ir a Shard» and «Saltar»)
and `tests/nucleo_fase5.rs` (against real `lcore`: `settings.json` and `ui.json`
change, Doctor on a real instance and real import of a test
`.minecraft` with a temporary `$HOME`).

**Pending / by hand:** real autostart on Windows and macOS; image
picker (portal) and clipboard on Wayland by hand; import a real Roxy.
Earlier failure, not from this phase: `core/tests/fixtures/update/payload.AppImage`
is ignored by `.gitignore` (`*.AppImage`), so two `lcore::update` tests
fail on any clean checkout.
