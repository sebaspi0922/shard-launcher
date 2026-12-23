# Tamaños mal declarados y laboratorio de modpacks

- **PR #606** (nuevo, borrador, rama `packs/declared-size`): arregla los packs que declaran mal el tamaño.
- **PR #597** (borrador, rama `packs/modpack-lab`): laboratorio corregido y texto del PR al día.

Nada está fusionado.

## Qué cambió

### Tamaño mal declarado (#606)

- En un modpack, si el SHA-1 coincide, un tamaño mal declarado ya no hace fallar la instalación.
- Un archivo con otro hash sigue fallando. Sin hash, sigue mandando el tamaño.
- La descarga sigue teniendo tope: el doble de lo declarado más 64 MiB. Si el pack declara 0, cuenta
  como «no se sabe» y vale el tope de 4 GiB que ya existía.
- Mojang, loaders, Java y los mods sueltos se comprueban igual de estricto que antes.
- **CurseForge tenía el mismo problema** con el tamaño que da su API. Queda arreglado también.
- **Después de instalar** nadie da esos archivos por rotos ni los vuelve a bajar: el tamaño declarado
  no se guarda, reparar solo mira los archivos del juego y las actualizaciones comparan hashes. Una
  instalación cortada no deja nada a medias: la siguiente empieza de cero. Shard no actualiza packs
  enteros.

### Laboratorio (#597)

- La sonda pide el comando al lanzamiento real (`prepare_launch`), así que usa su mismo Java. Usa una
  cuenta offline que solo existe en su carpeta de datos. Compila sin #595.
- La tabla dice qué Java se eligió y cuál pedía el juego, por ejemplo `21 (asks for 17)`.
- Si un archivo se rechaza solo por su tamaño, la tabla lo dice y nombra el que falló.
- El texto del PR cuenta los 100 packs reales: 46 ok, 50 review, 2 pack y 2 shard.

## Cómo se probó

- Pruebas nuevas con el tamaño corto, largo y en 0, en Modrinth y CurseForge. Fallaban antes con el
  mismo error que Better MC. También hay de hash malo, sin hash y servidor que no termina nunca.
- Pasan las pruebas de `lcore`, salvo dos de permisos que no pueden pasar como root y que salté. El
  conjunto completo corrió antes del último retoque; después repetí las de contenido, instalación,
  descargas y red. `clippy` limpio.
- Laboratorio: 19 pruebas de Python y 33 packs inventados. Con Java 21 instalado, los packs con mods que
  piden Java 17 reciben 21 en esta rama y 17 al juntar #595: ahora el laboratorio sí ve ese cambio.
- Con todos los PR de packs juntos no hay conflictos, y de los fallos conocidos solo queda
  `second-url` (Shard no prueba el segundo enlace de un archivo).

## Qué no se probó

1. **Los packs reales.** Aquí Modrinth está cerrado. Hay que repetir fuera Better MC BMC2 v40 y BMC4 v59
   con #606, y los 100 con la sonda nueva: la columna de Java de la corrida anterior no mide #595.
2. Añadir o actualizar un mod suelto sigue comprobando el tamaño que da la API. Si la API de Modrinth
   tiene los mismos tamaños malos, eso fallaría. Conviene mirarlo fuera con uno de esos archivos.
3. No abrí la ventana de la app.

TAMANO_FIN
