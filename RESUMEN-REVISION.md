# Revisión de los seis PR (#703 a #708)

Los 13 puntos eran ciertos y están arreglados, cada uno en la rama de su PR. Cada arreglo lleva una prueba que falla sin él, salvo un detalle del punto 5. La renovación tras un 401 (#706) ya se prueba entera. Los 4 fallos de cuentas están en un PR nuevo, el [#713](https://github.com/sebaspi0922/shard-launcher/pull/713). Nada está fusionado.

## Lo que tienes que hacer

1. Poner los textos nuevos de los PR. Están al final, sin firmas. El de #707 no cambia.
2. Quitar la firma del #713: es la última línea de su texto.
3. Fusionar #713 después de #706. Si fusionas #706 con «squash», #713 dará conflicto. Se arregla con esto, que ya probé:

   ```
   git fetch origin
   git checkout fix/removed-accounts-stay-removed
   git rebase --onto origin/main 434adf4a50b92d9eb9ee9eedf7eebdd9355994e2
   git push --force-with-lease
   ```

   Los otros seis entran con «squash» sin conflictos en este orden: #703, #704, #707, #705, #708, #706.
4. Borrar la rama `lab/bugs-datos`: este entorno no deja borrar ramas. Orden: `git push origin --delete lab/bugs-datos`

## Punto por punto

### #704 Instancias

| Punto | Qué era | Cómo quedó |
|---|---|---|
| 1 | Con `survival` dañada, buscar «Survival» daba `survival-2`, y se borraba su mundo | Las dañadas también cuentan. Si es la única, sale su error; si hay varias, sale `ambiguous_instance` |
| 2 | Con «Época» y «época», el nombre exacto salía ambiguo | Vuelve a servir. Mira la decisión 1 |
| 3 | Borrar la instancia mientras se actualizaba un mod o se instalaba Horizon podía recrear su carpeta. Lo reproduje cuando el servidor falla y la descarga vuelve a empezar | La instalación falla y no deja nada |

### #705 Restos

| Punto | Qué era | Cómo quedó |
|---|---|---|
| 4 | En `horizon/downloads` se borraba cualquier archivo viejo | Solo se borran los nombres que pone Shard |
| 5 | Tras un día suspendido, otro Shard podía borrar una instalación en marcha | Horizon usa su turno por versión. La importación de Bedrock tiene ahora un candado propio. En un disco sin candados, los restos de Horizon se quedan; esto último no tiene prueba |
| 6 | Los restos de Bedrock solo se limpiaban al importar | Los de la carpeta de Shard se limpian al abrir. Los que quedan en las carpetas del juego, al importar otra vez; el texto del PR ya lo dice |
| 7 | Si `backups/<id>` ya existía, las copias quedaban escondidas | Se juntan sin pisar nada. Si dos se llaman igual, una se queda dentro de la instancia y sale un aviso en el registro |

### #708 Cierre y comandos

| Punto | Qué era | Cómo quedó |
|---|---|---|
| 8 | `instance set x mc " 1.21.1 "` fallaba | Los espacios no cuentan |
| 9 | Con el enlace roto en `game/`, `host update-mods` borraba los mods del servidor | Da el error y no toca nada |
| 10 | Al quitar el archivo apagado, la respuesta llevaba el proyecto y la versión del activo | Ya no los lleva |
| 11 | Un `SHARD_DATA_DIR` vacío no estaba probado ni descrito | Hacía falta. Ahora la ventana deja leerlo al núcleo; si está vacío, abre la carpeta de siempre. Tiene prueba y está en el texto |

### #703 Copias

| Punto | Qué era | Cómo quedó |
|---|---|---|
| 12 | Si dos instancias comparten mundos, restaurar una borraba lo jugado en la otra | Cuentan las partidas de las dos: la restauración se detiene y no cambia nada |
| 13 | Copiar un mundo al servidor o borrar la dueña de los mundos no miraba si la otra jugaba | Se rechaza mientras cualquiera de las dos juega |

### #706 y #713 Cuentas

- **#706:** la prueba nueva conserva el refresh token y usa servidores falsos de Microsoft, Xbox y Minecraft. Comprueba que cada paso usa lo que dio el anterior, que se guarda la sesión nueva y que el juego abre con ella. Si quito la renovación, falla.
- **#713:** ninguno de los 4 fallos se puede provocar desde fuera.
  - Una cuenta quitada volvía a la lista si llegaba tarde la respuesta de Minecraft.
  - Una cuenta quitada mientras se renovaba dejaba su sesión en el llavero.
  - Un inicio de sesión que no se podía guardar dejaba lo mismo.
  - Uno cancelado mientras se guardaba, también.

## Lo que notará la persona

- Si una instancia está dañada, un comando con su nombre puede pedir el id en vez de elegir otra.
- Si dos instancias comparten mundos y una está jugando, no se puede copiar uno de esos mundos al servidor ni borrar la instancia que los tiene.
- Si jugó en la otra instancia tras la copia previa, la restauración se detiene.
- Una cuenta quitada ya no vuelve sola.
- Si se quita una cuenta mientras un comando pide sus datos, el comando responde `account_not_found`.

## Decisiones tuyas

1. **«Mismo» y «mismo» siguen siendo ambiguos**, aunque se escriba el nombre exacto. Ya era así en `main` y hay una prueba que lo exige, así que no lo cambié. Lo que empeoró #704 eran solo los nombres con tilde. Recomiendo dejarlo: es más seguro para borrar.
2. **Duplicar la instancia dueña de mundos compartidos** solo mira su propia partida, aunque la otra esté jugando. Lo vi leyendo el código y no lo probé. Es el mismo caso del punto 13; recomiendo arreglarlo aparte.

## Qué comprobé

Las siete ramas juntas, con el `main` de hoy:

- Núcleo en Linux: 2008 de 2011. Las 3 que fallan son por ejecutarse como administrador; sin serlo, pasan.
- Núcleo en Windows de verdad: 1744 de 1744.
- Núcleo en macOS de verdad: 1965 de 1965, en un Mac con Apple Silicon y en uno con Intel.
- Ventana en Linux, sin contraste ni imágenes de referencia, que corren en el CI: 545 de 545.
- Clippy: limpio.
- La ventana y Clippy se comprobaron justo antes de que entrara #711 en `main`; el núcleo, con #711 ya dentro.
- CI: los siete PR en verde, 10 comprobaciones cada uno.

Sin probar: cuentas reales de Microsoft, los llaveros de cada sistema, un equipo suspendido de verdad y un Minecraft real con mundos compartidos.

## Textos nuevos de los PR

Cada bloque es el texto completo, listo para pegar.

### #703

````markdown
Ways in which a restore, a deletion or the automatic backups could lose worlds, found in a review of the player's data. Each one has a test that fails on `main`.

| What the person does | What happened | Now |
|---|---|---|
| Plays while a backup is being restored, or between the safety copy and the restore | What was played is deleted, and no backup has it | The restore stops and changes nothing |
| Deletes a world while a backup or a restore is running | A backup with half a world, or the deleted world comes back | It waits for its turn |
| Has two instances that share `saves/` by a link, and plays in the other one between the safety copy and the restore | What was played is deleted, and no backup has it | The restore stops and changes nothing |
| Restores only the worlds from a backup whose `saves/` is empty (the game makes it when it opens) | Every world is deleted and it says "restored" | It is refused, as when there is no `saves/` |
| Restores only the worlds with `saves/` linked to a disk that is not connected | The link is replaced: when the disk is back, its worlds are no longer in the instance | It is refused until the disk is there |
| Has two instances that share `saves/` by a link, and plays in one | From the other one, the worlds in use can be copied, also to an own server, edited, deleted or replaced, or deleted with the instance that has them | It is refused while the game is open |
| Has one world linked to a disk that is not connected | The automatic backups without it push out the ones that have it | The last ones with that world are kept |
| Turns off automatic backups, or lowers the limit, while a pass is running | The pass still copies, and prunes with the old settings | The settings are read again with the turn |
| Loses power seconds after a restore | The restored files can be empty and the previous ones already gone | The files are flushed before the previous ones are deleted |
| Has `backups/` linked to a disk that is not connected | "No backups" | The error of the disk |
| On Windows, an antivirus has a restored file open | The restore fails | It waits, like the other renames |
| Has `._` files that macOS leaves on other disks | They show up as backups and screenshots | They are ignored |

A deletion of a world can now wait for a backup of that instance to end (up to 15 minutes, like the other operations that take that turn).

## Before and after

No visual changes: nothing in `ui/` is touched.

## Docs

- [x] The README, guides and docs that describe this are updated here, or nothing in them changes. (`docs/cli-json.md`: `world delete` waits, and `backups_error` in the MCP's `instance_details`.)

## How it was tested

- `cargo nextest run -p lcore`, filtered to backups, worlds, leftovers, sessions and servers, plus the backup integration tests: all pass; the ones added for each row fail without the change.
- The power cut was tried on an ext4 image copied seconds after the restore: on `main` the restored files had 0 bytes; with this change, none did.
- The Windows test (`a_restore_waits_for_who_has_a_new_file_open`) fails on `main` in a Windows runner.
- This branch together with the others of the same review and today's `main`: the whole `lcore` suite, 2008 of 2011 passed. The other 3 fail only as root, also on `main`, and pass without it. On macOS and Windows runners, all passed (1965 and 1744). Clippy is clean.

Not changed: the copy made before a restore still counts for the limit of automatic backups, so restoring several times still deletes older ones. That is part of #654.

**Not tested:** a real power cut, and a real Minecraft with shared worlds (the open game is simulated).
````

### #704

````markdown
The trash and the ids of the instances: what could be lost or end in the wrong place. Each case has a test that fails on `main`.

| What the person does | What happened | Now |
|---|---|---|
| Deletes for good an entry of the trash that cannot be deleted whole (a file in use, a folder of another user) | A half-deleted entry stays and can be "recovered" | It leaves the trash in one step first; what is left is deleted at a later start |
| Recovers an instance with the disk full | Its `instance.json` can be cut, and the instance disappears from the list | The original is kept |
| Has one entry in the trash that cannot be deleted | The other expired ones are never deleted either | It goes on with the rest |
| Deletes an instance with the clock behind | The next start with the right clock purges it from the trash at once | It counts from its own last date, if that is later |
| Deletes an instance while a mod, an update, Horizon or a backup is being installed in it | Its folder appears again, and it comes back from the trash as `name-2` | The install fails and leaves nothing |
| Asks, by id or by name, for an instance whose `instance.json` is damaged | Shard acts on another one with a similar name: `world delete Survival …` deletes the world of `survival-2` | It gives the error of that one or, if several have the name, `ambiguous_instance` |
| Looks for an instance with accents in another case (`ÉPICA`) | It is not found | It is found |
| Has `instances/` or the trash linked to a disk that is not connected | An empty list, and an offer to create an instance | The error of the disk |
| Deletes an instance while the disk of `backups/` is not connected | Its backups stay behind, and the next instance with that name gets them | It is not deleted until the disk is there |

An instance used while the clock was *ahead* now stays in the trash until that date plus 30 days: with a wrong clock it is better to keep it than to delete it early.

## Before and after

No visual changes: nothing in `ui/` is touched.

## Docs

- [x] The README, guides and docs that describe this are updated here, or nothing in them changes. (`docs/cli-json.md`: a damaged instance counts too.)

## How it was tested

- `cargo nextest run -p lcore`: the `instance` tests, and the new `trash_whole_or_nothing`, `find_instance` and `instance_deleted_meanwhile`. The ones that need a denied permission were run without root.
- Not covered: an instance deleted with the clock behind *and* not played for 30 days is still purged at the next start.
- This branch together with the others of the same review and today's `main`: the whole `lcore` suite, 2008 of 2011 passed. The other 3 fail only as root, also on `main`, and pass without it. On macOS and Windows runners, all passed (1965 and 1744). Clippy is clean.

**Not tested:** a disk that is really unplugged (it is simulated by renaming its folder).
````

### #705

````markdown
What a Shard that is killed halfway leaves behind, and could not finish or clean. Each case has a test that fails on `main`.

| What the person does | What happened | Now |
|---|---|---|
| Shard is killed while restoring an instance that is a link to another disk | The next start does not look there: `game/` stays set aside | It is finished, like the others |
| The same, with a linked `game/` or `saves/` set aside | It does not go back | It goes back |
| Shard is killed while recovering an instance from the trash | Its backups stay inside the instance, and it seems to have none | They go to their place at the next start. If the instance already has new backups there, they join them; one with the same name stays inside, and the log says so |
| Shard is killed while installing a Horizon build, or downloading the Bedrock engine or an own server | The files, sometimes gigabytes, stay forever | They are deleted at a later start: after 24 hours if it was unpacking, one hour if it was downloading |
| Shard is killed while importing Bedrock content | The same | What it left in Shard's own cache is deleted at a later start; what it left in the folders of the game, at the next import, after 24 hours |
| Downloads a file with a very long name (about 80 Chinese characters) | "File name too long", although the name fits on the disk | It is downloaded |
| On Windows, makes a backup or a download of more than an hour, and another Shard opens (a command, the MCP) | The second one deletes the file that the first one is writing | It leaves it |
| Has the data on NFS | The cleanup never works: NFS does not lock a file opened only for reading | It works |

Only names that Shard itself gives are deleted, and never what another Shard is using, even if the computer slept for days in the middle. Where the disk has no locks and that cannot be known, the Horizon leftovers stay.

## Before and after

No visual changes: nothing in `ui/` is touched.

## Docs

- [x] The README, guides and docs that describe this are updated here, or nothing in them changes.

## How it was tested

- `cargo nextest run -p lcore`: leftovers, backups, downloads, Bedrock, Horizon, content and own servers, 624 passed; new `trash_restore_killed` and `locks_on_nfs`.
- This branch together with the others of the same review and today's `main`: the whole `lcore` suite, 2008 of 2011 passed. The other 3 fail only as root, also on `main`, and pass without it. On macOS and Windows runners, all passed (1965 and 1744). Clippy is clean.

**Not tested:** a real NFS mount. The test puts the rule of the Linux kernel in the place of `flock`.
````

### #706

````markdown
Four problems with accounts. Each one has a test that fails on `main`.

| What the person does | What happened | Now |
|---|---|---|
| Changes their Minecraft name | Shard shows the new name, but the game opens with the old one until they sign in again | The game opens with the new one |
| Takes more than 5 minutes to enter the Microsoft code, which lasts 15 | The sign-in fails while the app still shows time left | It waits as long as the code lasts |
| Had the clock ahead when the session was renewed | Refreshing the account fails with HTTP 401 until the token expires | The token is renewed, once |
| Has two accounts with the same name (`Steve` and `steve`, or one offline) and uses the name in the CLI | "The account does not exist" | The one written the same is used; otherwise the error gives the ids |

## Before and after

No visual changes: nothing in `ui/` is touched.

## Docs

- [x] The README, guides and docs that describe this are updated here, or nothing in them changes.

## How it was tested

- `cargo nextest run -p lcore`: accounts, sign-in, secrets, `auth_flow`, `cuenta_fuera_del_camino`, `cuentas_json_conserva` and `offline_sin_red`, 65 passed.
- The renewal after a 401 runs whole, with the refresh token and fake servers in the place of Microsoft, Xbox and Minecraft: the new token is the one that is saved and that the game opens with.
- The sign-in tests start their own server with a self-signed certificate made for them. The key in `core/src/auth/msa.rs` is only that: it is used nowhere else.
- This branch together with the others of the same review and today's `main`: the whole `lcore` suite, 2008 of 2011 passed. The other 3 fail only as root, also on `main`, and pass without it. On macOS and Windows runners, all passed (1965 and 1744). Clippy is clean.

**Not tested:** real Microsoft and Mojang servers.
````

### #708

````markdown
Commands that acted on something else than what was asked for, and games that did not close or open well. Each case has a test that fails on `main`.

| What the person does | What happened | Now |
|---|---|---|
| Closes a game whose Java is a wrapper script (`prime-run`…) | Shard says "closed" while the real Java is still saving the world: a backup or a restore can start | It waits for the real Java |
| That game was opened with `--detach` | Its play time counts as 0 | It is counted |
| Uses a relative data folder (`--data-dir target/sample-data`, as CONTRIBUTING says) | The game does not find its files | It opens |
| `instance set java-path ./jdk/bin/java` | The game does not open | The path is taken from the current folder |
| `instance set mc 1.20.9`, which does not exist | It is saved, and the game no longer opens | `version_not_found`, as in `instance create` |
| `content remove x.jar.disabled` with `x.jar` active too | The active one is deleted | The disabled one is deleted, and the answer does not give it the project and version of the active one |
| `servers remove 1` with a server named `1` | Another one, whose id begins with 1, is deleted | The name goes first, as with instances |
| `host update-mods` when the server's instance no longer exists, or its `mods/` or `game/` is on a disk that is not connected | Every mod of the server is deleted | It gives the error and touches nothing |
| Opens Servers with a damaged `servers.json` | It loads forever and "Refresh" does nothing | It says why, and "Refresh" reads it again |

The app no longer reads `SHARD_DATA_DIR` by itself: it leaves it to the core, as the CLI does. That is where a relative folder is made absolute. An empty `SHARD_DATA_DIR` still opens the usual folder.

## Before and after

Only the Servers page with a damaged `servers.json` changes: instead of the endless spinner there is the usual error note, the same component as in Worlds. The rest has no visual changes.

## Docs

- [x] The README, guides and docs that describe this are updated here, or nothing in them changes. (`docs/cli-json.md`: `instance set mc` and `java-path`.)

## How it was tested

- `cargo nextest run -p lcore`: launch, sessions, servers, content, own servers, CLI and MCP: 538 passed; new `relative_data_dir`.
- `cargo nextest run -p shard-ui`: the library, servers, keyboard, tokens and texts: 370 passed; new `nucleo_servidores_ilegible` and, on Linux, `empty_data_dir`.
- This branch together with the others of the same review and today's `main`: the whole `lcore` suite, 2008 of 2011 passed. The other 3 fail only as root, also on `main`, and pass without it. On macOS and Windows runners, all passed (1965 and 1744). Clippy is clean. The whole `shard-ui` suite, without the contrast tests (they run in the CI): 545 passed.

**Not tested:** a real `prime-run`; the wrapper is a script. On Windows the wait for a wrapper does not exist, as before.
````

REVISION_FIN
