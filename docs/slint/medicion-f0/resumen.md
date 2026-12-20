# Summary (medians)

## Anim mode

| metric | flutter | slint | Slint/Flutter |
|---|---|---|---|
| startup until window visible (X11) | 288 ms | 92 ms | 32 % |
| startup according to the app (marker) | 330 ms | 69 ms | 21 % |
| RSS at 10 s | 299.1 MB | 37.9 MB | 13 % |
| PSS at 10 s | 283.6 MB | 32.4 MB | 11 % |
| idle CPU (10→20 s) | 654.8 % | 31.7 % | 5 % |
| RSS after 30 s of use | 304.7 MB | 39.0 MB | 13 % |
| PSS after 30 s of use | 291.0 MB | 33.6 MB | 12 % |
| tray (menu + Salir) | yes | yes | |

## Still mode

| metric | flutter | slint | Slint/Flutter |
|---|---|---|---|
| startup until window visible (X11) | 282 ms | 60 ms | 21 % |
| startup according to the app (marker) | 320 ms | 34 ms | 11 % |
| RSS at 10 s | 298.4 MB | 37.8 MB | 13 % |
| PSS at 10 s | 284.9 MB | 32.3 MB | 11 % |
| idle CPU (10→20 s) | 0.5 % | 0.1 % | 20 % |
| RSS after 30 s of use | 301.7 MB | 39.0 MB | 13 % |
| PSS after 30 s of use | 288.1 MB | 33.5 MB | 12 % |
| tray (menu + Salir) | yes | yes | |

## Size

| | flutter | slint |
|---|---|---|
| as is | 65.8 MB | 36.0 MB |
| tar.zst -19 | 17.3 MB | 12.0 MB |
