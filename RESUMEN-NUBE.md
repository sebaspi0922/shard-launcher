# Resumen: el Doctor acierta más con fallos reales

## Qué quedó

Cuatro PR en borrador contra `main`. No dependen entre sí y juntos se fusionan sin conflictos.

- **#601 `doctor/real-bench`**: banco nuevo con 62 fallos reales de issues públicos, cada uno con su enlace y el porqué del culpable. No cambia el Doctor.
- **#602 `doctor/blame-the-right-mod`**: culpa al mod que falló y no a otro que salía cerca en el registro. Es el que más mejora.
- **#603 `doctor/loader-too-old`**: si lo viejo es el cargador (Fabric, Quilt, Forge o NeoForge), ya no culpa al mod.
- **#604 `doctor/server-and-config-crashes`**: ve fallos de servidor que antes callaba y arregla memorias mal escritas como `-Xmx4GB`.

## Resultado

Con los tres arreglos juntos, en los 62 casos reales:

| Mitad | | Causa | Culpable | Arreglo | Acusa a un inocente | No está seguro |
|---|---|---:|---:|---:|---:|---:|
| Para mejorar (31) | antes | 58,1 % | 41,7 % | 38,7 % | 16,1 % | 41,7 % |
| | después | 83,9 % | 79,2 % | 58,1 % | 0,0 % | 20,8 % |
| Final (31) | antes | 71,0 % | 50,0 % | 38,7 % | 12,9 % | 35,0 % |
| | después | 80,6 % | 75,0 % | 51,6 % | 6,5 % | 20,0 % |

El banco antiguo (70 casos) no empeora en nada: el culpable sube del 69,8 al 74,4 %.

La mitad final se separó antes de tocar reglas y se midió una sola vez, al terminar. El #604 por sí solo no mueve esa mitad: su mejora solo se ve en la otra.

## Qué probé

- 19 pruebas nuevas en los tres arreglos. 15 fallan sin su arreglo; las otras 4 vigilan que no se acuse sin pruebas.
- Todas las pruebas de `lcore` en cada rama: solo fallan 2 (`borrar_con_papelera_inaccesible…` e `id_libre_con_instancias_inaccesibles…`). En `main` fallan igual en esta máquina, porque corre como administrador.
- `clippy` limpio y los textos de los diagnósticos de la interfaz, bien.
- **No probé** la app abierta con un fallo real, ni Windows, ni macOS, ni el resto de pruebas de la interfaz.

## Límites del banco

- Los registros son trozos, no archivos enteros: los leí con un lector web que solo da citas cortas.
- No pude abrir mclo.gs, Pastebin ni Gist, así que los informes que solo tenían eso quedaron fuera.
- Con 31 casos por mitad, un caso son unos 3 puntos.
- De 66 casos, una segunda revisión independiente quitó 4 por dudosos.

## Qué falta

- Configuración de un mod dañada: ahora muestra el error, pero no dice la causa ni ofrece arreglo.
- El limpiador de datos personales a veces cambia «AMD» por «host». No quita nada de más importante, pero conviene afinarlo.
- No pude leer ni escribir en `sebas-cerebro`: esta sesión solo tenía acceso a `shard-launcher`.

## Qué debe decidir Sebas

1. **Textos nuevos en `ui/`.** Harían falta dos avisos propios: «mod de cliente en un servidor» y «configuración de un mod dañada». No los hice porque `ui/` era de la otra sesión. Recomiendo añadirlos cuando acabe.
2. **Botones nuevos.** El Doctor no sabe «actualizar el cargador» ni «actualizar el driver gráfico». Son los arreglos que más faltan. Recomiendo empezar por el cargador.
3. **Orden para fusionar.** Recomiendo #601 primero, luego #602, #603 y #604, y al final actualizar la línea base del banco.

NUBE_FIN
