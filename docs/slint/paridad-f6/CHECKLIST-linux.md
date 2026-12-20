# Phase 6 on Linux: checklist of what the harness does not see

Tested on 2026-12-10 on the Bash server (Debian 13, no GPU or graphical session), with the release binary
(`cargo build --release -p shard-ui`, software renderer, the default one) and the sample data
(`shard-ui --seed`). Each test runs in its own headless compositor, with its own `XDG_RUNTIME_DIR`, session bus and
accessibility bus: it does not touch any graphical session.

| Environment | What for |
|---|---|
| sway 1.10 headless (wlroots, pixman), scale 1 / 1.25 / 1.5 / 2 | Wayland: borders, move, HiDPI, AT-SPI, keyboard |
| Xwayland inside that sway, empty `WAYLAND_DISPLAY` | X11 (winit x11) with a window manager |
| Weston 14 headless (desktop with maximize) | maximize |

Input: a virtual pointer (`zwlr_virtual_pointer_v1`, `tools/f6-linux/vpointer.py`) gives real `wl_pointer`
events; keyboard with `wtype` (Wayland) and `xdotool` (X11); controls through AT-SPI, as Orca would do. Scripts in
`tools/f6-linux/` (see "Repeat it" at the end).

## Summary

| Item | Result |
|---|---|
| Resize the frameless window from the 8 borders (Wayland and X11, 1 / 1.25 / 1.5 / 2) | ok |
| Move by dragging the title bar (Wayland and X11) | ok |
| Maximize (Weston) | ok |
| HiDPI 1 / 1.25 / 1.5 / 2: sharp text and nothing cut off | **fixed** in [#74](https://github.com/sebaspi0922/shard-launcher/pull/74) |
| Size imposed by the compositor crossing 1280 × 800 | **fixed** in #74 |
| Accessibility: names and roles in the AT-SPI tree | **fixed** in [#75](https://github.com/sebaspi0922/shard-launcher/pull/75) |
| Window name for the desktop (app_id / WM_CLASS) | **fixed** in [#76](https://github.com/sebaspi0922/shard-launcher/pull/76) |
| Text with accents, dead keys and Compose (Wayland and X11) | ok |
| IME (ibus, fcitx5) | pending: no IME can be installed without sudo |
| Autostart: `.desktop` in `~/.config/autostart` | ok; `XDG_CONFIG_HOME`, `Icon=` and final newline **fixed** |
| Orca with speech, niri, real GNOME/KDE | pending: Sebas (below) |

## 1. Resize the frameless window

**How.** `probe_resize.sh`: for each border and corner, it opens Shard, puts the pointer 1-3 px inside the border, presses,
drags 150 × 100 px in 5 steps and releases; it compares the window rectangle in sway before and after. Same on X11
(`probe_resize.sh NOMBRE x11`).

**Result: ok.** The 8 borders change the size in the right direction on Wayland at 1, 1.25, 1.5 and 2, and on X11
at 1. Example at 1.5: `se 1120x640 → 1270x740`, `nw 200,150 1120x640 → 50,50 1270x740`, `w → 50,150 1240x640`. Shrinking
also works (`se −120,−30 → 1024x616`). The cursor changes to the resize arrow at the corner
([screenshot](redimensionar-esquina.png)).

`probe_move.sh`: dragging the title bar moves the window (Wayland and X11: `400,220 → 480,260`). Double click
does not maximize in sway because sway has no maximize; in Weston, «Maximizar» (Maximize, pressed through AT-SPI) fills the screen
below the panel and the button becomes «Restaurar» (Restore) ([screenshot](weston-maximizar.png)).

Xvfb without a window manager is no use for this: the app asks the manager to move and resize
(`_NET_WM_MOVERESIZE`), and without a manager nobody does it. That is why X11 was tested with Xwayland inside sway.

## 2. HiDPI 1 / 1.25 / 1.5 / 2

**How.** Headless sway with `output … scale` 1 (1920×1080), 1.25 and 1.5 (2560×1440) and 2 (3840×2160); capture with grim
of the freshly opened window; then, sizes imposed by the compositor (`swaymsg resize set`, like a tiling
manager) and dragging the corner crossing 1280 × 800 (where the UI scale of #24/#71 changes).

**Before: it failed.** With the software renderer, part of the text was painted at a different scale than its box: bigger and
cut off at the bottom (`¿A qué jugamos hoy?`, `jugar`, `amigos`, `¿` without the top part), or smaller (rail
icons, `SESIÓN`). It happened when opening with the window below 1280 × 800 (UI scale < 1; Sebas's screen
is 1280 × 720, so always) and when opening at 125, 150 and 200 %. With an imposed size of 1300×800 → 1200×760
the «Maximizar» and «Cerrar» buttons were missing. The parity harness does not see it because it fixes the scale before the first layout; with
femtovg it did not happen.

![before, 150 %](hidpi-150-antes.png)

**Cause.** The UI scale is applied with `ScaleFactorChanged`; if it changes while the window is being built, Slint 1.19
leaves entries of its text cache shaped at the old scale (open upstream: slint-ui/slint#15411 and #15414).

**Fix (#74).** After each scale change, another round-trip one (`× 1,001` and back) on the next turn of the
loop and again after 150 ms. It can be removed when Slint fixes it.

**After: ok.** Text at its size and sharp at the four scales, nothing cut off; full title bar in the
three imposed sizes and in the drag in both directions.

![after, 150 %](hidpi-150-despues.png)

![1 / 1.25 / 1.5 / 2](hidpi-1-125-150-2.png)

![title bar with imposed size: 1000×620, 1300×800→1000×620, 1300×800→1200×760, drag](barra-titulo-tamano-impuesto.png)

## 3. Accessibility (AT-SPI tree)

**How.** `probe_atspi.sh` sets `org.a11y.Status.IsEnabled = true` (what Orca does on startup), opens Shard and reads
the tree with pyatspi. `atspi_tabs.py` activates each tab of the rail with its default action (like Orca) and counts
the visible controls, the ones without a name and the nodes whose name is a glyph. Result in
[atspi-pestanas.json](atspi-pestanas.json).

**Before.** Buttons with role and name: fine. But each icon came out as an `unknown` node with the glyph as its name (29
in Home alone, `\ue037`, `\ue5cd`…; Orca would read them as loose characters), and the search box of Instances and
Content was an `entry` without a name.

**Fix (#75).** `Icon` carries the `Text` inside with `accessible-role: none` (like `Txt`); `TextField` takes the hint
as its name.

**After: ok.**

| Tab | controls | unnamed | glyphs |
|---|---|---|---|
| Home | 28 | 0 | 0 |
| Instances | 30 | 0 | 0 |
| Content | 43 | 1 | 0 |
| Servers | 19 | 0 | 0 |
| Skins | 16 | 0 | 0 |
| Settings | 29 | 0 | 0 |

Roles: `page tab` (rail and subtabs), `button` («Jugar», «Cambiar instancia», «Minimizar», «Maximizar», «Cerrar», «Añadir
cuenta»…), `toggle button` (switches and segmented controls in Settings), `combo box`, `entry`, `list item` (instances,
mods). The sort dropdown of Content stays unnamed (it has no prefix); Orca reads its value
(«Relevancia»).

Notes for later improvement: the three «Jugar» buttons in Recent have the same name (the context comes from the row, which is a
`list item` with the instance name).

## 4. Text: accents, dead keys and Compose

**How.** Focus in the Instances search box through AT-SPI; virtual keyboard with `wtype` (Wayland) and `xdotool` (X11); what was
typed is read through AT-SPI (`atspi_entry.py read`). Dead keys and Compose are resolved by winit with xkbcommon and the
system Compose table.

**Result: ok.**

| Input | Wayland | X11 |
|---|---|---|
| `íñá` direct | `íñá` | `íñá` |
| `dead_acute` + `e` | `é` | `é` |
| `Multi_key` `n` `~` | `ñ` | `ñ` |
| `dead_diaeresis` + `u` | `ü` | not tested |

![Wayland](ime-wayland.png) ![X11](ime-x11.png)

Capital letters with an accent (`Ñ`, `Ú`) came out in lowercase, but that is the tools' doing: `wtype` and `xdotool`
upload their own keymap with a single letter per key and XKB gives the lowercase without Shift. `ÑANDÚ`
typed directly with wtype did go in correctly. Check it with Sebas's keyboard.

**IME (ibus, fcitx5): pending.** No package can be installed without sudo and the test needs the input method
running (`text-input-v3` on Wayland, XIM on X11).

Seen in passing, already fixed: when the text did not fit in the search box, the field did not scroll to the cursor and
the end of what was typed stayed hidden (see the Wayland screenshot). Now `TextField` and `LabeledField` scroll
like Slint's `LineEdit`.

## 5. Autostart

**How.** With `HOME` in a test folder, «Abrir al iniciar sesión» (Open at login) is turned on in Settings (through AT-SPI), the
file is read, Shard is reopened to see that the switch reflects it, and it is turned off.

**Result: ok.** It creates `~/.config/autostart/Shard.desktop` (the one from the original test, before the fix below):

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

On reopening, the switch shows as on; when turned off, the file is deleted. In the AppImage, `Exec` carries
`$APPIMAGE` (the stable path, not the mount) and in quotes if it has spaces. `--background` only hides the
window if there is a tray (`StatusNotifierWatcher`); without a tray it opens normally. ([screenshot](autoarranque-ajustes.png))

Minor details, **fixed**: the `auto-launch` crate wrote to `~/.config/autostart` even if
`XDG_CONFIG_HOME` was set, and the `.desktop` had no `Icon=` or final newline. Now Linux does not use the crate (it stays
for Windows and macOS): `ui/src/autostart_linux.rs` writes to `$XDG_CONFIG_HOME/autostart` if it is absolute and not
empty, or to `~/.config/autostart`; in Flatpak it uses `$HOST_XDG_CONFIG_HOME` (never the sandbox's `XDG_CONFIG_HOME`).
The `.desktop` carries `Icon=dev.shard.Shard` and a final newline, the `Exec` is escaped according to the Desktop Entry spec
(it passes `desktop-file-validate`) and the write is atomic. Migration: the `~/.config/autostart/Shard.desktop` of
earlier versions counts as on and is deleted when turning it on or off, only if Shard wrote it.

## 6. Window name for the desktop

Seen in the tests: with no `app_id` on Wayland and with class `shard-ui` on X11, the desktop does not link the window to
`dev.shard.Shard.desktop` (generic icon in the bar and in Alt+Tab). **Fixed in #76**: `app_id` and `WM_CLASS`
`dev.shard.Shard` (measured with `swaymsg -t get_tree`, also with femtovg).

## What needs Sebas

On his PC (niri, 1280 × 720, MSI monitor), with the AppImage that includes #74-#76:

1. Open Shard: the Home text is not cut off (above all `¿A qué jugamos hoy?` and the `g`/`j`).
2. Resize from one border and one corner; shrink and enlarge crossing the screen size.
3. Type `canción`, `Ñandú` and `pingüino` in the search box with his keyboard (capital letters with an accent included).
4. Turn on «Abrir al iniciar sesión», log out and back in: Shard starts in the Noctalia tray.
5. Check that the Noctalia bar shows the Shard icon for its window.
6. Orca (`orca`, with speech): Tab through Home and through Settings; it should read «Jugar, botón», «Abrir al iniciar
   sesión, interruptor» and no strange characters.
7. If he uses ibus or fcitx5, type with it in a field.

## Windows and macOS: what to test by hand

It cannot be done from Linux. By platform:

- **Frameless window:** resize from the 8 borders, move by the bar, double click to maximize; on Windows,
  Aero Snap (Win+arrows and dragging to the screen edge) and that the maximized window does not cover the taskbar;
  on macOS, that the system traffic lights do not appear over the own buttons and that double click respects the
  system preference.
- **HiDPI:** Windows at 125, 150 and 175 % and moving the window between two monitors with different scales (this is where
  winit sends `ScaleFactorChanged`: check that the text does not end up at another size, #74); macOS Retina and an
  external monitor at 1×.
- **Tray:** icon in the Windows tray (Shell_NotifyIcon) and in the macOS menu bar (NSStatusItem);
  «Segundo plano» (Background) on close, coming back from the icon, «Jugar …» and «Salir» (Quit) in the menu.
- **Autostart:** Windows, entry in `HKCU\…\Run` with the path in quotes if it has spaces; macOS, LaunchAgent
  in `~/Library/LaunchAgents`; on both, that it starts hidden with `--background`.
- **Accessibility:** Narrator (Windows) and VoiceOver (macOS): same walkthroughs as with Orca.
- **Text:** Windows with a Spanish keyboard (accents with a dead key) and Microsoft IME (Japanese); macOS with
  Option+e, e and the accent palette when holding a key.
- **Packaging:** Windows installer or zip (exe icon, SmartScreen), macOS `.app`/`.dmg` (icon,
  unsigned Gatekeeper), and that the built-in update works on both.

## Repeat it

```sh
tools/f6-linux/preparar.sh                       # once: sway, grim, wtype, pyatspi… without sudo, in ~/f6-tools
cargo build --release -p shard-ui
tools/f6-linux/run.sh s15 start 1.5 2560x1440    # headless sway at 150 %
tools/f6-linux/probe_resize.sh s15               # 8 borders (add x11 for X11)
tools/f6-linux/probe_move.sh s15
tools/f6-linux/probe_configure.sh s15 /tmp/t.png "1300x800 1000x620"
tools/f6-linux/probe_cross.sh s15 /tmp/c.png
tools/f6-linux/probe_atspi.sh s15 /tmp/arbol.json
tools/f6-linux/run.sh s15 in "python3 $PWD/tools/f6-linux/atspi_tabs.py /tmp/pestanas.json"
tools/f6-linux/run.sh s15 shot /tmp/captura.png
tools/f6-linux/weston_max.sh /tmp/weston
tools/f6-linux/run.sh s15 stop
```
