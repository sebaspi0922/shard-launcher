---
name: shard
description: "Gestiona Minecraft con el CLI de Shard (`shard`): diagnosticar por qué una instancia crashea, actualizar mods sin romperla y montar una instancia o un modpack a partir de una descripción («quiero un pack técnico para la 1.21.1 con Fabric»). Úsala cuando el usuario hable de sus instancias de Minecraft, mods, modpacks, crashes o del launcher Shard."
---

# Shard: Minecraft desde el CLI

Shard es un launcher de Minecraft. Su CLI `shard` hace todo lo que hace la app:
instancias, mods (Modrinth y CurseForge), modpacks, backups, logs y el
diagnóstico de crashes (`doctor`). Tú orquestas el CLI; no edites a mano los
archivos de la instancia salvo que el usuario lo pida.

## Cómo llamarlo

(Si tienes el servidor MCP `shard mcp` conectado, sus herramientas hacen lo
mismo con backup incluido; las reglas de abajo valen igual. Si una falla
después de hacer el backup, el error trae `backup.id` para volver atrás.)

- Si `shard` no está en el PATH, búscalo en el paquete de Shard del usuario:
  `Shard-<v>-linux-x86_64.AppImage --cli …` (el AppImage, con `--cli` delante),
  `Shard-<v>-linux-x86_64/shard` (tar.gz),
  `%LOCALAPPDATA%\Programs\Shard\shard.exe` (instalador de Windows),
  `Shard-<v>-windows-x86_64\shard.exe` (ZIP) o
  `/Applications/Shard.app/Contents/MacOS/shard` (macOS).
- Siempre con `--json` y lee stdout como un único documento JSON.
- Si el usuario te da un directorio de datos, pásalo en cada orden:
  `shard --data-dir <dir> --json …`.
- Mira el código de salida antes de leer el resultado:

| Código | Qué pasó | Qué hacer |
|---|---|---|
| 0 | bien | lee el resultado y su campo `warnings` si lo trae |
| 2 | argumentos o entrada no válidos | corrige la orden (mira `shard <orden> --help`) |
| 3 | no existe (instancia, cuenta, versión) | lista lo que hay y elige |
| 4 | instancia ambigua | repite con uno de los `candidates` |
| 5 | red o descarga | reintenta una vez; si sigue, díselo al usuario |
| 6 | cuenta o credenciales (p. ej. falta la clave de CurseForge) | pide al usuario que lo resuelva él |
| 7 | estado (juego abierto, falta Java) | explica y pide que cierre el juego, o `shard java install <major>` |
| 1 | fallo interno o de disco | para y enséñale el `message` |

- Los errores llegan como `{"error": "<tipo>", "message": "…", "exit_code": N}`.
  Decide con `error`, no con el texto. Si hay `cause` (p. ej. `no_ca_certs`,
  `tls_cert_time`, `dns`), afina el motivo: con certificados o TLS no
  reintentes y pásale al usuario el `message`, que dice qué hacer.
- Usa el **id** de la instancia (`shard --json instance list`), no el nombre:
  dos instancias pueden llamarse igual.
- Los avisos (`warnings`) son información útil: cuéntaselos al usuario.

## Reglas

1. **Mira antes de cambiar.** Toda orden que cambia contenido tiene
   `--dry-run`: `content install`, `content updates --apply` y
   `modpack install`. Córrela primero, enseña el plan y cambia después.
2. **Backup antes de cambiar.** `content updates --apply` hace uno solo. Antes
   de cualquier otro cambio en una instancia que ya existe (instalar o quitar
   mods, `doctor --fix`, `instance set`) haz
   `shard --json backup create <id> --label "<qué vas a hacer>"` y guarda el
   `id` del backup para poder volver atrás.
3. **Nunca borres para siempre.** No uses `instance purge`, `world delete`,
   `backup delete` ni `content remove` sin que el usuario lo pida con esas
   palabras. Para quitar un mod que estorba, mejor `content disable`.
4. **No toques cuentas ni claves** (`account …`, `settings set-curseforge-key`).
5. **No lances el juego** sin que te lo pidan; para comprobar que todo se
   descarga e instala usa `shard --json launch <id> --print` (instala y
   devuelve el comando sin abrir el juego). Necesita una cuenta activa; si no
   la hay, sáltalo y díselo al usuario.
6. Pide confirmación al usuario antes de aplicar algo que no pidió
   explícitamente (un arreglo del doctor, una actualización a beta).

## Flujo 1: «¿por qué crashea?»

1. `shard --json instance list` → elige el id.
2. `shard --json doctor <id>` → `diagnoses` ordenados por gravedad. Cada uno
   trae `title`, `explanation`, `confidence` (0-100), `culprit` (a menudo el
   mod culpable) y, si se puede arreglar solo, `fix`.
3. Si hace falta más contexto: `shard --json logs <id> --crash` (el crash report
   más reciente) y `shard --json logs <id> --tail 300` (final de `latest.log`).
   Busca la primera excepción y los mods que aparecen en el stack trace.
4. Explica la causa en una o dos frases y propone el arreglo.
5. Con su sí: `backup create`, después `shard --json doctor <id> --fix <diagnosis.id>`
   (o `content disable <id> <archivo>` si el culpable es un mod).
6. `doctor` y `logs` leen el log de la **última partida**: hasta que el juego
   vuelva a arrancar seguirán mostrando el error viejo. Para comprobar el
   arreglo sin abrir el juego usa `shard --json launch <id> --print` (instala
   lo que falte) y `content list <id>`; dile al usuario que lo pruebe y que
   vuelvas a pasar `doctor` después.

## Flujo 2: actualizar sin romper

1. `shard --json content updates <id>` → lista de actualizaciones. Fíjate en
   `latest.release`: si es `beta` o `alpha` y lo instalado era estable, avísalo;
   puede romper.
2. `shard --json content updates <id> --apply --dry-run` → el plan exacto.
   Enséñaselo al usuario.
3. `shard --json content updates <id> --apply` → hace el backup (`backup.id`) y
   aplica (`applied`).
4. `shard --json doctor <id>` para ver que no aparece nada nuevo.
5. Si algo se rompe: `shard --json backup restore <id> <backup.id>` (con el juego
   cerrado) y cuéntale qué actualización falló.

## Flujo 3: montar un modpack desde una descripción

Primero decide con el usuario la versión de Minecraft y el loader (Fabric por
defecto para mods de cliente). Comprueba la versión con
`shard --json version list`.

**Si existe un modpack que encaja**, es lo más estable:

1. `shard --json content search "<tema>" --type modpack --mc <v> --loader <l> --limit 5`.
2. `shard --json content versions <slug> --mc <v>` → toma el archivo primario
   (`files[].primary`) de la versión elegida.
3. `shard --json modpack install <url> --dry-run` → nombre, versión, loader y
   lista de archivos. Enséñalo.
4. `shard --json modpack install <url> [--name "<nombre>"]`.

**Si no, móntalo mod a mod:**

1. `shard --json instance create "<nombre>" --mc <v> --loader <l>` (sin
   `--loader-version` usa el estable más nuevo).
2. Para cada necesidad, `shard --json content search "<qué>" --instance <id> --limit 5`
   (ya filtra por versión y loader). Prefiere proyectos con muchas descargas y
   actualizados hace poco.
3. `shard --json content install <id> <slug1> <slug2> … --dry-run` → revisa
   `installed`, `skipped` y `warnings` (las dependencias se añaden solas).
4. `shard --json content install <id> <slug1> <slug2> …`. Repetirla no duplica
   nada: lo que ya está va a `skipped`.
5. `shard --json launch <id> --print` para dejar el juego y el loader
   descargados, y `shard --json doctor <id>` como última revisión.

## Ediciones: Java, Bedrock y Horizon

Cada instancia tiene una edición (`edition` en el JSON): `java` (la de siempre),
`bedrock` (Minecraft Bedrock, con un motor externo) o `horizon` (cliente
Horizon, Minecraft 26.3).

- `shard --json instance list [--edition java|bedrock|horizon]`.
- Crear: `instance create <nombre> --mc <v> [--loader L]` (Java),
  `instance create <nombre> --edition bedrock [--engine <motor>]` o
  `instance create <nombre> --edition horizon [--build latest|<tag>]`. Los
  flags de una edición no van con otra (`invalid_input`).
- Abrir: `launch <id>` o `launch --edition <e>` (la jugada más recientemente).
  Es lanzar el juego: solo si el usuario lo pide.
- Motores: `engines status [--edition bedrock|horizon]` dice si el motor o la
  build está instalada; `engines install <motor> [--build T]` lo descarga (solo
  si el usuario lo pide).
- En el MCP: `list_instances` y `create_instance` aceptan `edition`,
  `engines_status` e `install_engine` llevan los motores, y `launch_instance`
  abre el juego.

## Referencia rápida

- `instance list [--edition E] | show <id> | create <nombre> --mc <v> [--loader L]`
- `instance create <nombre> --edition bedrock [--engine M] | --edition horizon [--build B]`
- `launch <id> | launch --edition <e>`
- `engines status [--edition E] | engines install <motor> [--build T] [--dry-run]`
- `content search <texto> [--type mod|resourcepack|shader|datapack|modpack] [--instance <id>]`
- `content list <id> | enable <id> <archivo> | disable <id> <archivo>`
- `content install <id> <proyecto>... [--version <id>] [--world W] [--dry-run]`
  (`--version` es el campo `id` de `content versions`, no `version_number`; por
  defecto se elige la release compatible más nueva, que suele ser lo que quieres)
- `content updates <id> [--apply [--dry-run]]`
- `modpack install <ruta|url> [--name N] [--dry-run]`
- `backup create <id> [--label L] | list <id> | restore <id> <backup>`
- `doctor <id> [--fix <diagnóstico>]`, `logs <id> [--tail N] [--crash]`
- Contrato del JSON: `docs/cli-json.md` del repo de Shard.
