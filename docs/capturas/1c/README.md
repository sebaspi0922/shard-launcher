# 1c: la UI en cualquier tamaño de ventana

Capturas del arnés sin ventana (`tools/capturas-adaptable.sh`, renderer por
software) con los datos de ejemplo. «Ventana» es el tamaño físico; «layout» es
el tamaño lógico que ve Slint después de la escala del sistema y de la escala
de UI (`ui_scale_for`, entre 0,8 y 1,5 respecto a 1280 × 800).

## Qué cambia con el ancho

| Ancho lógico | Qué pasa |
|---|---|
| < 1100 | El raíl (que ya era solo de iconos) pasa de 76 a 60 px. |
| Inicio, columna principal < 780 | Dos recientes en vez de tres, con el nombre entero; si aun así no cabe, globo al pasar el puntero. |
| Detalle de instancia < 1100 | Ajustes en una columna; en Mundos la lista cede sitio y, si el panel mide menos de 640, modo y dificultad van bajo su título. |
| ≥ 1440 útiles | La lista de instancias va en dos columnas. |
| > 1600 útiles | La sección no se estira más: 1600 de ancho máximo, centrada. Las rejillas siguen sumando columnas hasta ahí. |

El tamaño mínimo de la ventana sigue siendo 960 × 600 lógicos (768 × 480 px a
100 %). A 800×600 con escala 150–200 % y a 1366×768 con 200 % la pantalla es
más pequeña que ese mínimo, así que no hay captura: ahí no cabe la ventana.

## Tabla

| Ventana | Escala | Layout | Inicio | Instancias | Mundos |
|---|---|---|---|---|---|
| 768×480 (mínimo) | 100 % | 960 × 600 | ![](inicio-768x480.webp) | ![](instancias-768x480.webp) | ![](mundos-768x480.webp) |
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

## Antes y después

| Caso | Antes | Después |
|---|---|---|
| Inicio a 800×600: nombres de las recientes cortados | ![](antes-inicio-800x600.webp) | ![](inicio-800x600.webp) |
| Mundos a 800×600: controles fuera del panel | ![](antes-mundos-800x600.webp) | ![](mundos-800x600.webp) |
| Asistente a 800×600: el texto se cortaba con «…» | ![](antes-bienvenida-800x600.webp) | ![](bienvenida-800x600.webp) |
| Doctor a 1366×768 y 150 %: el diálogo no cabía | ![](antes-doctor-1366x768-150.webp) | ![](doctor-1366x768-150.webp) |
| Inicio con error a 1366×768 y 150 %: textos encimados | ![](antes-inicio-error-1366x768-150.webp) | ![](inicio-error-1366x768-150.webp) |
| Inicio a 3440×1440: estirado | ![](antes-inicio-3440x1440.webp) | ![](inicio-3440x1440.webp) |
| Lista de instancias a 3440×1440: filas de 2200 px | ![](antes-lista-3440x1440.webp) | ![](lista-3440x1440.webp) |
