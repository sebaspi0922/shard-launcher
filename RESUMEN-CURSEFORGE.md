# Mods de CurseForge que el autor dejó apagados

**PR #599**, en borrador contra `main`, rama `packs/curseforge-optional-off`. Sin fusionar.
Encaja sin conflictos con cada uno de los PR #593 a #597.

## Qué cambió

- Antes: Shard instalaba encendidos los archivos con `"required": false`. Lo confirmé con una prueba
  que fallaba.
- Ahora se descargan y se verifican igual, pero quedan apagados con `.disabled`, el mecanismo que
  Shard ya usaba. Salen en la lista y se encienden con un clic. Si falta `required`, cuenta como
  encendido.
- **Resource packs y shaders:** Shard sí sabe apagarlos, así que los opcionales también quedan
  apagados. Prism hace lo mismo.

## Qué encontré y no cambié

- **Actualizar o reparar un pack:** Shard no lo tiene. Instalar un pack crea siempre una instancia
  nueva. Al cambiar la versión de un mod, se respeta lo que la persona encendió o apagó.
- **Descarga manual:** no existe para packs de Java. Si CurseForge no da el enlace, Shard prueba la
  dirección de su CDN y avisa. Si esa descarga falla, falla el pack entero, también por un mod
  apagado. Ya era así con los opcionales.
- **Exportar packs:** todavía no existe en Shard.
- **Modrinth:** un archivo con `env.client = optional` se instala encendido y sin aviso, igual que uno
  obligatorio. Solo se salta `unsupported`. Prism, en cambio, pregunta.
- Si el pack trae su propia copia del mod en `overrides`, gana esa copia y queda encendida, como antes.

## Qué se probó

- 8 pruebas nuevas. 4 fallaban antes y ahora pasan: `required` true, false y ausente; resource packs y
  shaders; mod sin enlace oficial; y cambio de versión con un mod encendido a mano y otro apagado a
  mano, más reinstalar el pack sin tocar la primera instancia ni su mundo.
- Todas las pruebas de `lcore` pasan. Dos de permisos no pueden pasar como root: las corrí aparte con
  un usuario normal y pasan.
- `clippy` limpio. `cargo fmt --check` solo señala `core/tests/cli_un_documento.rs`, que este PR no toca.

## Lo más débil

1. No se probó con un pack real de CurseForge: hacen falta red y una clave de API.
2. El mod sin enlace oficial se comprobó hasta el plan de instalación, no la descarga.
3. No hay un aviso que diga «este pack trae N mods apagados»: solo se ve en la lista. Añadirlo toca los
   textos de la interfaz.
4. No abrí la ventana de la app. Lo probado es la lista que da el core.

CURSEFORGE_FIN
