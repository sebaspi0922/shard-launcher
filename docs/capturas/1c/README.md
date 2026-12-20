# 1c: the UI at any window size

Screenshots from the windowless harness (`tools/capturas-adaptable.sh`, software
renderer) with the sample data. "Window" is the physical size; "layout" is the
logical size that Slint sees after the system scale and the UI scale
(`ui_scale_for`, between 0.8 and 1.5 relative to 1280 × 800).

## What changes with the width

| Logical width | What happens |
|---|---|
| < 1100 | The rail (which was already icons only) goes from 76 to 60 px. |
| Inicio, main column < 780 | Two recent items instead of three, with the full name; if it still does not fit, a tooltip on hover. |
| Instance detail < 1100 | Settings in one column; in Mundos the list gives up space and, if the panel is narrower than 640, mode and difficulty go under their title. |
| ≥ 1440 usable | The instance list goes in two columns. |
| > 1600 usable | The section stops stretching: 1600 maximum width, centered. The grids keep adding columns up to that point. |

The minimum window size is still 960 × 600 logical (768 × 480 px at
100 %). At 800×600 with 150–200 % scale and at 1366×768 with 200 % the screen is
smaller than that minimum, so there is no screenshot: the window does not fit there.

## Table

| Window | Scale | Layout | Inicio | Instancias | Mundos |
|---|---|---|---|---|---|
| 768×480 (minimum) | 100 % | 960 × 600 | ![](inicio-768x480.webp) | ![](instancias-768x480.webp) | ![](mundos-768x480.webp) |
| 800×600 | 100 % | 1000 × 750 | ![](inicio-800x600.webp) | ![](instancias-800x600.webp) | ![](mundos-800x600.webp) |
| 1366×768 | 100 % | 1423 × 800 | ![](inicio-1366x768.webp) | ![](instancias-1366x768.webp) | ![](mundos-1366x768.webp) |
| 1920×1080 | 100 % | 1422 × 800 | ![](inicio-1920x1080.webp) | ![](instancias-1920x1080.webp) | ![](mundos-1920x1080.webp) |
| 2560×1440 | 100 % | 1707 × 960 | ![](inicio-2560x1440.webp) | ![](instancias-2560x1440.webp) | ![](mundos-2560x1440.webp) |
| 3440×1440 | 100 % | 2293 × 960 | ![](inicio-3440x1440.webp) | ![](instancias-3440x1440.webp) | ![](mundos-3440x1440.webp) |
| 1366×768 | 150 % | 1138 × 640 | ![](inicio-1366x768-150.webp) | ![](instancias-1366x768-150.webp) | ![](mundos-1366x768-150.webp) |
| 1920×1080 | 150 % | 1422 × 800 | ![](inicio-1920x1080-150.webp) | ![](instancias-1920x1080-150.webp) | ![](mundos-1920x1080-150.webp) |
| 2560×1440 | 150 % | 1422 × 800 | ![](inicio-2560x1440-150.webp) | ![](instancias-2560x1440-150.webp) | ![](mundos-2560x1440-150.webp) |
| 3440×1440 | 150 % | 1911 × 800 | ![](inicio-3440x1440-150.webp) | ![](instancias-3440x1440-150.webp) | ![](mundos-3440x1440-150.webp) |
| 1920×1080 | 200 % | 1200 × 675 | ![](inicio-1920x1080-200.webp) | ![](instancias-1920x1080-200.webp) | ![](mundos-1920x1080-200.webp) |
| 2560×1440 | 200 % | 1422 × 800 | ![](inicio-2560x1440-200.webp) | ![](instancias-2560x1440-200.webp) | ![](mundos-2560x1440-200.webp) |
| 3440×1440 | 200 % | 1911 × 800 | ![](inicio-3440x1440-200.webp) | ![](instancias-3440x1440-200.webp) | ![](mundos-3440x1440-200.webp) |

## Before and after

| Case | Before | After |
|---|---|---|
| Inicio at 800×600: names of the recent items cut off | ![](antes-inicio-800x600.webp) | ![](inicio-800x600.webp) |
| Mundos at 800×600: controls outside the panel | ![](antes-mundos-800x600.webp) | ![](mundos-800x600.webp) |
| Assistant at 800×600: the text was cut off with "…" | ![](antes-bienvenida-800x600.webp) | ![](bienvenida-800x600.webp) |
| Doctor at 1366×768 and 150 %: the dialog did not fit | ![](antes-doctor-1366x768-150.webp) | ![](doctor-1366x768-150.webp) |
| Inicio with error at 1366×768 and 150 %: overlapping texts | ![](antes-inicio-error-1366x768-150.webp) | ![](inicio-error-1366x768-150.webp) |
| Inicio at 3440×1440: stretched | ![](antes-inicio-3440x1440.webp) | ![](inicio-3440x1440.webp) |
| Instance list at 3440×1440: 2200 px rows | ![](antes-lista-3440x1440.webp) | ![](lista-3440x1440.webp) |
