# Playing with friends

Design of 2026-12-19, made from a reading of the repo at `da7e2df`; what changed later in `main` belongs to Horizon and Bedrock and does not touch this design. Each external fact carries its source at the end, in "Sources", all consulted on 2026-12-19. What nobody checked is marked [VERIFICAR] and nothing is built on top of it without testing it first.

There are three cases:

1. **Java without a server.** Shard installs e4mc in the instance. When the player opens their world to LAN, Shard shows the link `algo-algo.cl.e4mc.link` and a «Copiar invitación» (copy invitation) button. No ports to open and no accounts to create.
2. **Own Java server** (Vanilla or Fabric with the instance's mods; Paper later). Shard creates it, turns it on, turns it off, shows who is on and copies the world. So that people can join from outside, it publishes it with the official playit.gg agent, using the user's playit account.
3. **Bedrock server.** The same with the official Bedrock Dedicated Server (BDS) and a playit UDP tunnel.

Everything can also be done from the CLI and the MCP, except what requires the user to read something and say yes (the EULA) or what touches secrets (linking playit).

## Decisions taken

Three open decisions of the design were closed this way. They can be revisited: if they change, this document and D10 are corrected.

- **A. Where the Bedrock server comes from.** Shard downloads the BDS from Mojang's official link, after the user ticks the EULA checkbox. «Importar zip» (import zip) stays as plan B if the links API changes or the user prefers to download it themselves.
- **B. Where it shows.** An «Amigos» (friends) tab per instance. Own servers also appear in Servidores, with the «Tuyo» (yours) label.
- **C. playit tunnel.** Guided for now: Shard opens playit and tells the user what to create. It is automated only if playit allows it in its terms.

## What the user sees

### Where it is

A new tab, **«Amigos»**, in the detail of each instance (`InstanceTab.friends` in `ui/slint/screens/instance.slint`), between «Mundos» and «Capturas». It also appears in Bedrock instances, which today only have «Registros» and «Ajustes». Own servers also show as one more card on the Servidores screen, with the «Tuyo» label, so that the owner joins with the usual «Entrar» button. Exactly where it goes is decision B of "Decisions taken".

Each state has a single filled button (`FilledButton`). The rest goes as text, an outline button or in the «Más» (more) menu.

### Java with e4mc

| State | What it says | Main button |
|---|---|---|
| Fabric, Quilt, NeoForge or Forge instance without e4mc | **«Juega en tu mundo con amigos.»** «Shard instala e4mc, un mod libre. Cuando abras tu mundo a LAN te da un link y tus amigos entran desde su Minecraft normal, sin mods y sin abrir puertos. La conexión suele pasar por los servidores de e4mc; puede ser directa si tú y tu amigo tienen una versión reciente del mod.» (Play in your world with friends. Shard installs e4mc, a free mod. When you open your world to LAN it gives you a link and your friends join from their normal Minecraft, without mods and without opening ports. The connection usually goes through e4mc's servers; it can be direct if you and your friend both have a recent version of the mod.) | «Preparar para amigos» |
| Vanilla instance | The same, and when pressed a dialog appears: «Para esto la instancia necesita Fabric. Shard hace una copia de seguridad, cambia el loader a Fabric e instala e4mc. Tus mundos no cambian.» (For this the instance needs Fabric. Shard makes a backup, changes the loader to Fabric and installs e4mc. Your worlds do not change.) | «Preparar para amigos» → «Cambiar a Fabric e instalar» |
| Version without an e4mc build (Forge 1.21 or newer, MC older than 1.17, 26.4 for now), also if an e4mc for another version is active | «e4mc no tiene versión para Forge 1.21.1. Puedes crear un servidor más abajo.» (e4mc has no version for Forge 1.21.1. You can create a server below.) | none in this part |
| e4mc installed, game closed | «Listo. Abre el juego, entra a tu mundo y pulsa Esc › Abrir a LAN. El link aparece aquí.» (Ready. Open the game, enter your world and press Esc › Open to LAN. The link appears here.) | «Jugar» |
| Game open, no link yet | «Esperando el link. Dentro del juego: Esc › Abrir a LAN › Iniciar mundo en LAN.» (Waiting for the link. Inside the game: Esc › Open to LAN › Start LAN World.) | none |
| Link received | The domain in large monospaced type. Below: «Cambia cada vez que abres el mundo. Quien lo tenga puede entrar mientras siga abierto.» (It changes every time you open the world. Whoever has it can join while it stays open.) | «Copiar invitación» (notice: «Invitación copiada») |

«Copiar invitación» copies what the friend pastes in Shard, in «Unirme a un amigo»: the address and, if the world has mods that the friend needs too, the list of those mods, and the notice says so (see "Joining a friend"). A friend without Shard puts the address in Multijugador › Agregar servidor (Multiplayer › Add server), which accepts nothing behind it: for that, the «Más» menu has «Copiar solo la dirección» (copy only the address).

In the tab's «Más» menu: «Quitar e4mc» (remove e4mc; it disables it with `set_content_enabled`, it does not delete it; with the game open, which keeps e4mc and the world published, it asks to close it first) and «Qué es e4mc» (what is e4mc; it opens https://e4mc.link).

Before installing, the confirmation dialog says once: «Mientras el mundo esté abierto a LAN, el tráfico del juego suele pasar por un servidor de e4mc, que lleva una sola persona. No tiene política de privacidad publicada. Si tú y tu amigo tienen una versión reciente de e4mc, la conexión puede ser directa y cada uno podría ver la IP del otro. Con e4mc instalado, cada vez que abras a LAN el mundo queda accesible desde internet.» (While the world is open to LAN, the game traffic usually goes through an e4mc server, run by a single person. It has no published privacy policy. If you and your friend both have a recent version of e4mc, the connection can be direct and each of you could see the other's IP address. With e4mc installed, every time you open the world to LAN it becomes reachable from the internet.) The last point matters because e4mc publishes as soon as it is opened to LAN (`hostEnabled = true` by default).

The direct connection is Dialtone, added in e4mc 6.0.0 and on by default (`dialtoneHostEnabled`, `dialtonePlayerEnabled`). It needs the mod on both sides; without it, the friend goes through the relay. Shard installs the newest build Modrinth has for the loader and Minecraft version, which on Minecraft 1.17 and NeoForge 1.20.1 is older than 6.0 and only uses the relay. That is why the texts say "a recent version".

"Ready" needs an active build that Modrinth lists for the instance's loader and Minecraft version (`compatible` in `lan_status`). The range inside the jar is not enough: e4mc 6.2.3 declares `minecraft >=26.1-` and Fabric loads it on 26.4, where the game crashes. If there is another build that fits, the tab offers «Preparar para amigos», which replaces it. The same goes for Fabric API, which e4mc needs: if it is missing, off or for another version, it is not "Ready" and that button puts it right. Of an e4mc added by hand only the jar is known: with one for another loader or Minecraft version, or without the mods it asks for, it is not "Ready" either. Without network, or if Modrinth does not know the build, it is not called incompatible.

### Joining a friend

Servidores › «Unirme a un amigo» (join a friend): one field for what the friend sent and one button, «Entrar». Shard asks the world for its version, chooses the instance and opens the game in that world. There are no accounts of ours, no list and no server. It shows the page of that instance, where the player sees how it is going and, if the game does not open, why. «Reintentar» there enters the same world.

The same dialog says what is missing, one thing at a time:

| What is missing | Main button | Other way out |
|---|---|---|
| No Microsoft account: the world checks with Mojang that the player bought the game | «Añadir cuenta» (add account) | «Seguir sin ella» (continue without it), if there is another account |
| No instance of that version | «Preparar y entrar» (set up and join): it creates the instance and the game is downloaded when it opens | |
| No instance of that version and the world has mods | «Crear instancia» (create instance), which then opens its content | |
| The instance does not have some of the mods | «Añadir mods» (add mods), which opens its content | «Entrar igual» (join anyway) |

**What the code is.** The e4mc address and nothing else, unless the world has mods that add blocks or items. Then the loader and the ids of those mods go behind it:

```
quiet-otter.cl.e4mc.link
quiet-otter.cl.e4mc.link neoforge create farmersdelight
```

It names 12 mods at most. If there are more, it ends with how many: `+3`. Those can only be counted, so for them Shard says "at least 3 more", by how many mods with blocks or items the friend has. Why this and not something else, tested with real games on 2026-12-24:

- **The version is not in the code because the world says it.** A world open with e4mc answers the server list ping with its version (`1.21.1`). So the address alone, which is what older versions of Shard and e4mc itself give, is also a valid code. It just cannot say that the world has mods: there, Shard prepares an instance without them and the game gives the reason.
- **The mods are in the code because the world does not say them.** NeoForge only answers `"isModded": true`, also without any mod that the friend needs, and says neither the loader nor the mods.
- **Only the mods that the friend needs are named**: the active ones that have models of blocks or items of their own, except the Fabric ones that say they are for one side only. e4mc, Sodium or a minimap do not stop anybody from joining. What Modrinth says about each side is not used: it calls Create optional on the client. A mod that has to be on both sides without adding blocks or items is not seen, and there the game itself gives the reason.

**Which instance.** The same Minecraft version and, for a world with mods, the same loader (Fabric and Quilt count as one). For a world without mods, one with no blocks or items of its own, which the game could refuse. Among those that fit: the one that lacks fewest mods, then the one with fewest mods of its own that add blocks or items, and then the one played last.

**The first time.** In an instance that was just created, Minecraft shows its own welcome screen (narrator and language) before anything else. It joins the world after «Continue» (seen on 1.21.1). Shard does not skip it: it is where a player who needs the narrator turns it on.

**What is not trusted.** The code comes from someone else, and so does the version that the world says:

- Only an e4mc address is accepted, with the same pattern as when reading the log. The address of another server is refused, and the message points to «Añadir servidor».
- The code is at most 1024 characters long, and if one part of it is wrong it is refused whole. Loader and mods are only compared with what is on disk: nothing is searched for, downloaded or opened because of them.
- An instance is only created after a click, and only for a version in Mojang's list.
- Mods are never installed from here.

**What the relay answers.** For an address without a world, the relay answers by itself: version `e4mc`, protocol `-1`. That is how Shard knows that the world is closed. The relay also cuts the connection if the ping carries a negative protocol, which is what Shard sends to other servers (`-1`, "it does not matter"), so here it sends `0`.

### Own Java server

Experimental, and for now only in the CLI (`shard host`) and the MCP: the app does not
have the screens this section describes yet.

Below the e4mc part, separated: «¿Quieres que entren aunque tú no estés jugando? Crea un servidor.» (Do you want people to be able to join even when you are not playing? Create a server.) with an outline button «Crear servidor» (create server). In a Vanilla instance without e4mc this is the only block with a filled button.

**«Crear servidor» dialog:**

- Type: «Igual que esta instancia (Fabric 0.16.9, 12 mods)» (same as this instance), «Vanilla». Paper comes in with PR 12 with the text «Paper (plugins, sin tus mods)» (Paper, plugins, without your mods). Quilt, Forge and NeoForge instances only see «Vanilla» and the note «Tus mods no van: por ahora el servidor solo copia mods de Fabric.» (Your mods do not go along: for now the server only copies Fabric mods.)
- World: «Nuevo» (new) or «Copiar "Mi casa" de esta instancia» (copy "Mi casa" from this instance; it copies `saves/<world>` to the server folder).
- Unchecked checkbox: «Acepto el EULA de Minecraft» (I accept the Minecraft EULA), with the link «Leer el EULA» (read the EULA) to https://www.minecraft.net/en-us/eula.
- «Crear» (create) stays disabled until the user ticks the checkbox.

**Server card:**

| State | What it says | Main button |
|---|---|---|
| Off | «Apagado · última copia hace 2 días» (Off · last copy 2 days ago) | «Prender» (turn on) |
| On, not published | «Prendido · solo en este equipo» (On · only on this machine) | «Invitar amigos» (invite friends; the first time it leads to linking playit) |
| Linking playit | «Se abrió tu navegador. Entra a tu cuenta de playit y aprueba este equipo. Shard no ve tu contraseña.» (Your browser opened. Sign in to your playit account and approve this machine. Shard does not see your password.) | none (a «Cancelar») |
| On and published | The public address and «En línea: 2 de 10 · Ana, Beto» (Online: 2 of 10 · Ana, Beto) | «Invitar» |

«Invitar» opens a dialog with a field «Nombre de tu amigo en Minecraft» (your friend's name in Minecraft) and the button «Agregar y copiar link» (add and copy link): it adds the name to the whitelist (`whitelist add`) and copies the address. «Solo entran los que invites» (only people you invite can join) comes on; it can be turned off in the «Más» menu, with the notice «Cualquiera que encuentre la dirección podrá entrar» (anyone who finds the address will be able to join). It is on because the playit address, unlike e4mc's, does not change and server scanners find it.

«Más» menu of the card: «Apagar» (turn off), «Copiar el mundo» (copy the world; «Copia guardada: 19 dic, 18:40, 124 MB»), «Ver consola» (view console), «Abrir carpeta» (open folder), «Dejar de publicar» (stop publishing), «Borrar servidor» (delete server; to the trash, like instances).

When closing Shard with a server on: «Tu servidor sigue prendido.» (Your server is still on.) with «Apagarlo y salir» (turn it off and quit) and «Dejarlo prendido» (leave it on). The server does not depend on the window (see "Processes").

### Bedrock

The «Amigos» tab of a Bedrock instance starts with a note: «Si tus amigos tienen cuenta de Xbox y los tienes agregados, pueden entrar a tu mundo desde el juego sin servidor.» (If your friends have an Xbox account and you have added them, they can join your world from the game without a server.) [VERIFICAR that each engine allows it: Store on Windows surely; BedrockOnLinux, mcpelauncher and Blockintosh, nobody tested.]

Then, «Crear servidor de Bedrock» (create Bedrock server) as the main button. The dialog is the Java one with two differences: the checkbox says «Acepto el EULA de Minecraft y la Política de privacidad de Microsoft» (I accept the Minecraft EULA and the Microsoft Privacy Statement) with its two links (the same ones minecraft.net puts next to the download), and below goes «Si el servidor se cierra por un error, envía un informe a Microsoft» (If the server closes because of an error, send a report to Microsoft), which the zip's own how-to says.

- On Mac there is no button: «Mojang no publica el servidor de Bedrock para Mac.» (Mojang does not publish the Bedrock server for Mac.)
- On Linux other than Ubuntu the notice «Mojang solo lo da por bueno en Ubuntu 22.04 o posterior. Puede funcionar igual.» (Mojang only endorses it on Ubuntu 22.04 or later. It may work anyway.) appears and the user may continue.
- Inviting asks for the Gamertag: «Gamertag de tu amigo» (your friend's Gamertag) and «Agregar y copiar» (add and copy). Bedrock asks for address and port separately, so the card shows them on two lines with a copy button each, and «Copiar invitación» copies `address:port`.

### Servidores screen

Own servers appear at the top with the «Tuyo» label, their state and «Entrar» (it connects to `127.0.0.1:<port>`). A friend's e4mc link goes in «Unirme a un amigo» (see "Joining a friend"); a playit address, in the current «Agregar servidor» dialog.

## How it works inside

### New core modules

| Module | What it does |
|---|---|
| `core/src/lan.rs` | e4mc: install, read the link from the log, remove. |
| `core/src/lan/join.rs` | The code for a friend: write it, read it, and choose the instance that joins. |
| `core/src/hosting/mod.rs` | `HostedServer`, `server.json`, paths, `list/create/remove`. It is not called `servers` because `core/src/servers.rs` is already the list of servers to join. |
| `hosting/consent.rs` | Record of the accepted EULA. |
| `hosting/java.rs` | Download and prepare Vanilla and Fabric; the instance's mods; `server.properties`. |
| `hosting/bedrock.rs` | Download or import the BDS, extract, `server.properties`, `allowlist.json`. |
| `hosting/process.rs` | Supervisor, orderly stop, record shared between processes. |
| `hosting/world.rs` | Players and world copy. |
| `playit/` (`release.rs`, `agent.rs`, `link.rs`) | Verified download of the agent, linking, tunnels. |

### Data on disk

They follow D5 (metadata outside the game folder, copies apart):

```
<datos>/hosting/<id>/server.json     metadata, no secrets
<datos>/hosting/<id>/server/         working folder: jar or bedrock_server, world, server.properties, logs/
<datos>/hosting/<id>/.run.json       pid of the supervisor and of the server, start time, socket path
<datos>/backups/hosting-<id>/        world copies
<datos>/playit/<versión>/playit[.exe]
<datos>/playit/agent.json            version, "linked: yes/no", tunnel ids (nothing secret)
```

`server.json`: `id`, `name`, `instance_id`, `kind` (`vanilla`, `fabric`, `paper`, `bedrock`), `mc`, `loader_version`, `port`, `memory_mb`, `allowlist_only`, `publish`, `tunnel { id, address }`, `eula`, `created_at`. The public address is not secret and can go here.

### EULA

- `server.json.eula = { accepted_at, url, via: "ui" | "cli" }`. It is only written when the user ticks the checkbox in the UI or types `yes` in an interactive terminal (`shard host eula`).
- It is asked per server, just as Mojang asks it in each `eula.txt`.
- Java: Shard writes `eula=true` in `eula.txt` right before starting and only if that record exists. It never leaves it written in advance.
- Bedrock: the zip download does not start without the record, because on minecraft.net the checkbox comes before the download button.
- Without the record, `start` returns `consent_required` (code 7) with the message «The user must accept the Minecraft EULA in Shard before server {id} can start: they run `shard host eula {id}` in a terminal». The MCP cannot create that record: the command is excluded (see "CLI and MCP").

### Verified downloads

Everything goes through `Http` (`core/src/net.rs`), with the usual User-Agent, `Shard/<versión> (fast, open-source Minecraft launcher)`, which carries no personal data, and respecting `--offline`.

| What | From where | How it is verified |
|---|---|---|
| e4mc | Modrinth, project `qANg5Jrr`, files on `cdn.modrinth.com` | sha512 from the API; `Content::install` already does it. For 26.x Modrinth returns the `-modern` build alone, because it is the only one that declares those versions. |
| Fabric API (dependency of e4mc) | Modrinth `P7dR8mSH` | same; `install_content` installs the required dependencies. |
| Vanilla server.jar | `piston-meta.mojang.com` → version JSON → `downloads.server` | sha1 and size (`download_one`). |
| Fabric for server | Plan A: `meta.fabricmc.net/v2/versions/loader/{mc}/{loader}/server/json` [VERIFICAR that this endpoint exists] and each library from `maven.fabricmc.net` with its `.sha1` (`maven_sha1`), as is already done with the client. Plan B: `fabric-installer` from the maven with its `.sha256` and `server -mcversion X` [VERIFICAR flags]. | The all-in-one `/server/jar` publishes no hash: it is not used. |
| Paper (PR 12) | Fill v3 `fill.papermc.io/v3/projects/paper/...`, only `STABLE` builds | sha256 from the API (`download_sha256`). |
| Server Java | Azul, Corretto or Adoptium, like the client (`ensure_java(major)`) | already verified. The major comes from `javaVersion.majorVersion` (Vanilla) or `java.version.minimum` (Paper). |
| BDS | official link (`serverBedrockWindows` or `serverBedrockLinux`) from the API used by the minecraft.net page; plan B, the user imports the zip they downloaded themselves | No sha256 is published. The `Content-MD5` of the response is compared, which detects corruption, and the sha256 seen is saved to warn if the same file name changes content. Authenticity comes from TLS with minecraft.net. |
| playit agent | `github.com/playit-cloud/playit-agent/releases`, pinned version (today v2.1.1) | sha256 pinned in a table inside Shard per version and platform, which also has to match the `digest` from the GitHub API. On Windows, only the `-signed.exe` and a valid Authenticode signature [VERIFICAR the signer's name]. On macOS, `playit-macos-universal.tar.gz` [VERIFICAR whether it comes notarized]. If something does not match: `hash_mismatch` and it is not run. |

Hosts to add to `HOSTS_REDIRECCION`, with their test in `net/redirecciones.rs`, if any of these downloads redirects: `papermc.io` (covers `fill-data.papermc.io`) and `minecraft-services.net`. `mojang.com`, `minecraft.net`, `fabricmc.net`, `github.com` and `githubusercontent.com` are already there.

Paper's documentation asks for a User-Agent that identifies the program with a contact URL. Only for requests to Fill, the project's public URL is added: it belongs to the product, not to the user, so the rule of not sending personal data is kept. [VERIFICAR what the repo's public URL is; `Cargo.toml` has no `repository`.]

### Server mods

«Igual que esta instancia» (same as this instance) copies the jars from the instance's `game/mods` (already verified when they were installed) to `server/mods`, with these rules:

- Each jar is opened and `fabric.mod.json` is read. If `environment` is `"client"`, it is not copied. If it is `"server"`, `"*"` or absent, it is. Nested jars (`META-INF/jars`) are not looked at.
- Second source: `server_side == "unsupported"` in Modrinth also excludes it [VERIFICAR field names in the Modrinth docs].
- e4mc is never copied: its author advises against it on dedicated servers.
- If the instance moved to another Minecraft version or loader, nothing is copied: the server stays on the one it was made with. Another version of Fabric Loader goes to the server with the mods.
- Before each «Prender», the list is compared with the instance's. If it changed, the card says «La instancia tiene 2 mods nuevos» (the instance has 2 new mods) with «Actualizar mods del servidor» (update server mods) in the menu. The server does not change by itself.
- If a mod that goes to the server depends on one that is client-only, a warning is given and it is not started.

### Processes

Today `stop_game` kills the group with `SIGKILL` and there is no gentle shutdown. With a server that can break the world, so the server does not reuse the game record (`games`). It also does not count for `check_instance_free`: if it did, the user could not play while hosting.

- **Supervisor.** `shard __host-run <id>` is a hidden mode of the same executable, like the log relay (`__mask-log`). It is launched detached with `detach()`. It opens the server with stdin on a pipe and keeps it open, copies the output to `server/logs/` and, if the server is published, also starts the playit agent.
- **Control.** The supervisor listens on a local socket: Unix with 0600 permissions at `<datos>/hosting/.ctl/<hash>.sock` (folder 0700; the path of a socket cannot exceed 104 bytes on macOS and the server folder may be longer), or a named pipe on Windows. The UI, the CLI and the MCP talk to it with typed commands (`status`, `stop`, `list`, `allow-add`, `backup`, `subscribe`), never with free text for the console. Candidate crate: `interprocess` [VERIFICAR license and Windows support].
- **Orderly stop.** Java receives `stop`; Bedrock also receives `stop`. It waits up to 60 s for the process to exit and, if it does not, `kill_group`. After that the playit agent is closed by closing its stdin.
- **Record.** `.run.json` follows the pattern of `.last_launch.json`. To know whether the pid is still the server, looking for the folder in the arguments is not enough, because `java -jar server.jar` does not carry it. The process start time and the executable are saved, and they are compared with `sysinfo`.
- **Ready.** Java prints `Done (…)! For help, type "help"` and Bedrock `Server started.` [VERIFICAR both texts with a real server].
- **New events** in `events.rs`: `ServerStarted`, `ServerReady`, `ServerLog`, `TunnelReady { address }`, `ServerExited`, `LanLink { instance_id, domain }`. They are tagged like the others, so the `--json` CLI and the UI receive them the same way.

### Reading the e4mc link

- Live: the watcher in `launch.rs` looks at each `GameLog`.
- If the game was opened detached (the MCP does it this way): `lan_link` reads the log with `read_log`, or line by line if it is longer than the tail `read_log` gives: e4mc writes the link only once.
- In the app, the «Amigos» tab does the same with a game of another process: every 5 s while the tab is in view, also with a link, because that is how it knows that it changed or ended.
- The line is `Domain assigned: <dominio>`. How it starts depends on the loader, not on the system. Seen in real games on Linux with e4mc 6.2.3:

  | Loader | Line |
  |---|---|
  | Fabric, Quilt | `[09:06:44] [Netty Server IO #3/INFO]: Domain assigned: …` (`Netty Epoll IO` in 26.3) |
  | NeoForge, Forge | `[09:22:30] [Netty Server IO #5/INFO] [e4mc/]: Domain assigned: …`; in `game/logs/latest.log`, with the date: `[24dic2026 09:22:30.809]` |

- It is accepted if it meets all of this:
  - It does not contain `[CHAT]`, so nobody can forge it by typing in chat.
  - Right before `Domain assigned:` comes the `e4mc` logger. Fabric and Quilt do not write the logger: there, the thread has to be one e4mc speaks from (a network thread of the integrated server, or e4mc's own). Chat, commands and names are written from `Server thread` and `Render thread`.
  - The domain matches `^[a-z0-9-]+-[a-z0-9-]+\.([a-z0-9-]+\.)*e4mc\.link$`.
- The log text is data. It is never interpreted as a command or opened as a URL.
- The link is cleared with any of these:
  - The answer to `/e4mc stop`, in each language e4mc is translated to (`Local game no longer publicly hosted` in the rest).
  - A line from the `e4mc_minecraft-init` thread, which opens each session: `/e4mc restart` closes the previous one without saying so.
  - `Stopping server`, which the integrated server writes when the player leaves the world. It is missing when Shard stops the game, because log4j closes first.
  - The end of the game.
- `error in e4mc` does not clear it. e4mc writes the same line when only its direct connection fails, and there the link still works through the relay. If the relay itself drops the session, the log may say nothing and the link stays until the world closes.
- On Windows with Java 17 or older (Minecraft up to 1.20.4) the game's console is not UTF-8, and the letters Shard cannot read arrive as `�`. The answer to `/e4mc stop` is still recognized with one of them in place of each accent. In languages where a letter takes several bytes, such as Chinese or Korean, it may not be, and the link stays until the world closes.
- What the text of the log cannot tell apart: a mod that writes a player's text with its line breaks could forge a whole line, header included. Minecraft escapes them in the chat.

### Players and world copy

- **Players in Java:** Server List Ping to `127.0.0.1:<port>` with `ping_server_with` (it already exists and returns up to 100 sample names). For the full list, `list` is used through the console [VERIFICAR the format, it changes between versions].
- **Players in Bedrock:** there is no RakNet ping in Shard. `list` is used through the console [VERIFICAR that BDS accepts it on stdin].
- **Copy in Java, running:** `save-off`, `save-all flush`, wait for the save line [VERIFICAR the text, it is usually «Saved the game»], compress the world folder and `save-on`. `save-on` goes in a guard that runs even if the copy fails.
- **Copy in Bedrock, running:** `save hold`, repeat `save query` until it returns the list of files with their lengths, copy each file truncated to that length and `save resume`. This is how the zip's how-to explains it.
- **Off:** it is copied directly.
- The format of `backup.rs` is reused (zip and index with `pinned` and retention) with another path.

### What is written to `server.properties`

- `online-mode=true`. It cannot be changed from Shard.
- `white-list=true` (Java) or `allow-list=true` (Bedrock) while «Solo entran los que invites» is on.
- `server-ip=127.0.0.1` by default, because the playit agent connects over loopback; this way the server is not open to the local network. «Visible en mi red» (visible on my network) changes it [VERIFICAR that BDS respects `server-ip`].
- Port 25565 (Java) or 19132 (Bedrock); if it is taken, the next free one.
- For Bedrock, `server-portv6` is left as it comes: the tunnel only uses IPv4.

### playit

**Linking the account.** Only from the UI or from `shard playit link` in a terminal.

1. Shard starts the agent without a key.
2. The agent gives the linking URL (`https://playit.gg/claim/<código>` [VERIFICAR]) and Shard opens it in the browser.
3. The user signs in to playit and approves the machine. Shard never sees the email or the password.
4. When the agent obtains the key, Shard saves it in the keyring (`shard.playit`, user `agent`) and deletes the file the agent left behind.

[VERIFICAR how `playitd --ipc stdio` exposes this: the README documents the mode, not the messages. It has to be tested with the real binary on an isolated machine before PR 7.]

**Starting the agent with the key.** The agent reads it from `--secret-path <archivo>`, from an argument or, in Docker, from `SECRET_KEY`.

- Argument: never, because it shows in `ps`.
- Plan A: environment variable, if the native binary accepts it [VERIFICAR].
- Plan B: a 0600 file in a private folder (`$XDG_RUNTIME_DIR` on Linux; on Windows and macOS, `<datos>/playit/run/` with permissions for the user only), written right before starting and deleted on stop.

**Tunnel.** Type `minecraft-java` (TCP) or `minecraft-bedrock` (UDP) to `127.0.0.1:<port>`. Who creates it is decision C of "Decisions taken". The public address is read from the agent or from `rundata` and saved in `server.json`.

**Masking.** The agent's output goes through `mask` before reaching `ServerLog` or a file, as is already done with the session token.

**One agent at a time.** v1 allows a single published server at a time. [VERIFICAR the limits of the free plan: number of tunnels, and whether Bedrock's UDP is free.]

### Secrets

- The playit key lives only in the keyring. It is not in `server.json`, `agent.json` or `settings`, it appears in no CLI or MCP output and is not left in logs.
- A test walks `<datos>` and the `--json` output looking for the test key.
- Shard stores nothing from Xbox, Google or the playit login. The Gamertags and names typed for the whitelist are not secrets.
- A limit that has to be said clearly: an agent with shell access, running as the same user, can read the keyring just like Shard. Shard reduces the exposure (no files at rest, no output, no MCP tool), but it cannot prevent that; it is up to the operating system.

## CLI and MCP

Commands and errors are in English, as the convention for agent-facing texts requires (#447). Each new command needs its row in `catalog.rs` (it is not yet in `main`; it comes in the branch `todoterreno/mcp-paridad`; see PR 4).

### Commands

```
shard lan setup <instancia> [--switch-to-fabric] [--dry-run]
shard lan link <instancia> [--wait <segundos>]
shard lan off <instancia>
shard lan join <código> [--prepare] [--anyway] [--dry-run]

shard host create <instancia> [--kind same|vanilla|fabric|paper|bedrock] [--world new|<mundo>] [--name <nombre>] [--dry-run]
shard host list
shard host status <servidor>            state, players, address
shard host eula <servidor>              shows the link and asks for «yes»; without an interactive terminal it fails
shard host start <servidor> [--publish]
shard host stop <servidor>
shard host invite <servidor> [--player <nombre>]   adds to the whitelist and returns the address
shard host uninvite <servidor> <nombre>
shard host backup <servidor>
shard host logs <servidor> [--tail <n>]
shard host console <servidor>           interactive console, for people only
shard host update-mods <servidor> [--dry-run]
shard host remove <servidor>            to the trash

shard playit install [--dry-run]
shard playit link                       opens the browser; only with an interactive terminal
shard playit unlink
shard playit status                     installed, version, linked yes or no
```

`lan setup` on a Vanilla instance fails with `invalid_input` unless it carries `--switch-to-fabric`. It makes a copy first, like the «Cambiar versión» dialog; that logic moves from `ui/src/change_version.rs` to the core.

### New errors

Each with its row in the table of `docs/cli-json.md` and its variant in `error.rs`:

| `error` | Code |
|---|---|
| `server_not_found` | 3 |
| `playit_not_linked` | 6 |
| `consent_required`, `server_running`, `server_not_running`, `unsupported_platform` | 7 |

### MCP tools

| Tool | Access | Confirmation |
|---|---|---|
| `lan_setup` | write, idempotent, `dry_run` | with `switch_to_fabric` it asks for `confirm` |
| `lan_link` | read | no |
| `list_hosted_servers`, `server_status` | read | no |
| `create_server` | write, `dry_run` | no; the server is left as «falta aceptar el EULA» (the EULA must be accepted) |
| `start_server` | write, open world | `confirm` always, because with `publish` it exposes a port to the internet |
| `stop_server` | write | `confirm` if there are players inside |
| `invite_to_server` | write | `confirm`, because it gives access to a person |
| `backup_server` | write | no |
| `install_playit` | write | `confirm`: it downloads and leaves ready a third-party executable |
| `remove_server` | destructive | `confirm` |

Excluded from the MCP and from `run_command`, with their reason in the catalog:

- `host eula`: the user has to read and accept it themselves.
- `playit link` and `playit unlink`: account and secret.
- `host console`: free commands.
- `host logs` of the playit agent: it can carry the linking URL.

There is also no argument to change `online-mode` or to pass a custom path to the playit agent (for the same reason `java-path` is excluded).

**Example: "turn on the server and invite Juan".** The agent calls `list_hosted_servers`, then `start_server { server, publish: true, confirm: true }` and then `invite_to_server { server, player: "Juan", confirm: true }`, which returns the address. If the EULA or the playit linking is missing, it receives `consent_required` or `playit_not_linked` with a message that says what the person has to do in Shard, and it passes that on. `skills/shard/SKILL.md` carries this flow.

## What is not done

- **Servers with `online-mode=false`.** They would let in people who did not buy the game.
- **Accepting an EULA for the user**, writing `eula=true` in advance or letting an agent accept it. The rule is explicit.
- **Packaging, mirroring or uploading** `server.jar`, BDS, the playit agent or e4mc. Each user downloads them from the official source to their machine. The Minecraft EULA forbids distributing Mojang's files, and playit's terms (3.4) forbid redistributing their service "bundled".
- **Own Shard relay.** D3 says there is no own server, and the relay of `docs/hosting.md` (H5) is another stage.
- **UPnP, opening ports on the router or touching the firewall.** The goal is precisely not to open ports. On Windows, `CheckNetIsolation LoopbackExempt` is not run either unless the user asks for it.
- **Free console through the MCP.**
- **BDS on Mac, in emulators or with LeviLamina or other plugin loaders.** The same as `docs/bedrock.md` leaves out for the client.
- **Forge, NeoForge and Quilt servers with mods** in v1. There are official installers, but it duplicates the work; it is left for later.
- **"The same mods" in Paper.** Paper loads plugins, not Fabric mods.
- **e4mc on the dedicated server.** Its author advises against it.
- **Paid playit plans or creating accounts for the user.** If a tunnel requires Premium, Shard says so and opens playit.gg.

## Risks

1. **Undocumented playit protocol.** The messages of `playitd --ipc stdio` and the REST API have no official documentation. Everything is isolated behind a `PlayitAgent` trait and the agent version is pinned. If playit changes something, only publishing breaks; the server keeps working on the machine.
2. **playit terms.** Clause 3.1 forbids going against their documentation and 3.4 forbids redistributing the service "bundled". Shard does not resell or package: each user uses their own account and the official binary. Even so, it is a good idea to ask playit before publishing the feature (decision C of "Decisions taken").
3. **e4mc is run by a single person**, with no SLA or privacy policy (`/privacy` gives 404). With e4mc 6.0 or newer on both sides the connection can be direct, and each player could see the other's IP address. The user is warned and it is opt-in per instance. If it goes down, plan B is the own server.
4. **The BDS download API** is the page's, not a documented one. If the format changes, a clear error and the option to import the zip.
5. **Corrupted worlds** from an abrupt close. Mitigated with orderly stop, a deadline, a copy before updating mods and the `save-on` guard.
6. **Exposed server.** With whitelist, `online-mode` and `server-ip=127.0.0.1` by default, what remains is an exploit in the server itself or in a mod. Shard does not fix that; it can show the version and warn about the ones Paper marks `UNSUPPORTED`.
7. **Bedrock on consoles.** Xbox, PlayStation and Switch do not let you add servers by address without tricks [VERIFICAR]. The card says so, so as not to promise too much.
8. **Bedrock on the same Windows machine.** The Store client may not be able to connect to a BDS on `127.0.0.1` without the loopback exemption [VERIFICAR with the current GDK client].
9. **Memory.** Game and server on the same machine. By default 2 GB for the server; warn if the machine has less than 8 GB.
10. **e4mc publishes on opening to LAN.** That is why the notice before installing it.
11. **Merge order.** The branch `todoterreno/mcp-paridad` changes the contract of `remove_content` and `restore_backup` and brings `catalog.rs`. The CLI and MCP parts of this plan go after that branch.

## PR plan

They go in order. Each one can be merged alone and leaves `main` working. None needs real accounts in CI: the fake servers and agent use the trick of `core/tests/lanzamiento_desacoplado.rs`, where the test binary with `harness = false` acts as the game according to its arguments.

**1. Docs: playing with friends and D10**
- Scope: this document in `docs/jugar-con-amigos.md` and decision D10 in `docs/decisiones.md` (third-party e4mc and playit, no own relay, EULA and secrets). It also fixes the mention of Flutter in D1.
- Tests: none.

**2. Core: e4mc in one click**
- Scope: `lan.rs` with `lan_setup`, which uses `install_content` with the slug `e4mc` and, on Vanilla, first the copy and the switch to Fabric moved to the core. Also `lan_link`, the `LanLink` event and `lan_off`.
- Tests: fake Modrinth with e4mc, `-modern` and Fabric API; it picks the right build for 1.21.4 and 26.1; repeating changes nothing; `--offline` fails with `offline`. Logs with the good line, with the same line in `[CHAT]`, with a domain that is not e4mc's and with the shutdown.
- No accounts: everything.

**3. UI: Amigos tab with e4mc**
- Scope: `InstanceTab.friends`, its states, the privacy dialog, «Copiar invitación» with `clipboard::copy_text` and the texts in `app_es.arb` and `app_en.arb`.
- Tests: controller with fake events (`GameLog` with the e4mc line, `GameExited`) and a screenshot of each state.
- No accounts: everything.

**4. CLI and MCP: e4mc**
- Scope: `shard lan …`, the tools `lan_setup` and `lan_link`, their rows in the catalog and the section in `SKILL.md`.
- Tests: `cli_launch_json.rs` and `mcp.rs` with a prepared log.
- It depends on `mcp-paridad` being in `main`. If not, only the dedicated tools and the rows are left for later.

**5. Core: base for own servers**
- Scope: `hosting/` with `server.json`, paths, consent, new errors and their table, the `__host-run` supervisor, control socket, orderly stop with a deadline and a record shared between processes.
- Tests: fake server that prints `Done`, answers `list` and exits on `stop`; another that ignores `stop` (short deadline in the test, then `kill_group`); starting without consent gives `consent_required`; restarting the "launcher" and finding the server through `.run.json`; recycled pid.
- No accounts: everything.

**6. Core: Java Vanilla and Fabric server**
- Scope: downloads from the table above, Java, mirrored mods with the `environment` filter, `server.properties`, new or copied world, players and world copy.
- Tests:
  - fake manifest, version JSON and Fabric meta; a bad sha1 gives `hash_mismatch`;
  - fake jars with `fabric.mod.json` `client`, `server`, `*` and no field;
  - fake server that answers Server List Ping (the test server of `servers.rs`) and prints the save line;
  - the `save-on` guard runs even if the copy fails.
- No accounts: everything. Before merging, a manual test with a real server to confirm the texts marked [VERIFICAR].

**7. Core: playit**
- Scope: `playit/` with the pinned and verified download, the `PlayitAgent` trait, linking, the key in the keyring, the agent under the supervisor, the tunnel and the address, and masking.
- Tests:
  - fake playit binary that prints a linking URL, "delivers" a key and announces an address;
  - `MemoryStore`; a changed hash gives `hash_mismatch` and it is not run;
  - the test key does not appear in `<datos>`, in the `--json` output or in `ServerLog`;
  - `--offline`.
- No accounts: everything automatic. Before starting, someone with a playit account tests the real agent in a VM and writes down the IPC messages.

**8. UI: own Java server**
- Scope: the block in «Amigos», the create dialog with the EULA checkbox, the card and its states, «Invitar», the playit dialog, «Tuyo» in Servidores and the notice when closing Shard.
- Tests: controller with a fake core; the «Crear» button disabled until the checkbox is ticked; screenshots.
- No accounts: everything.

**9. CLI and MCP: servers and playit**
- Scope: `shard host …` and `shard playit …`, the tools in the table and the catalog rows with their access, `confirm` or exclusion.
- Tests: the catalog test fails if a leaf is missing; `start_server` without `confirm` is rejected; `host eula` without an interactive terminal gives `consent_required`; no tool returns the key.
- No accounts: everything.

**10. Core: Bedrock Dedicated Server**
- Scope: official link after consent or importing the zip, extraction with `extract_zip_capped`, `server.properties`, `allowlist.json` by Gamertag, `list`, copy with `save hold/query/resume`, UDP tunnel and `unsupported_platform` on Mac.
- Tests: fake links API, also with a changed format (clear error); fake zip with a fake `bedrock_server` that answers `save query`; bad Content-MD5; Mac gives `unsupported_platform`.
- No accounts: everything. To confirm the texts, a manual test with the real BDS on Ubuntu.

**11. UI, CLI and MCP: Bedrock**
- Scope: the «Amigos» tab in Bedrock instances, with the Xbox note, Gamertag, address and port. `--kind bedrock` in the CLI and the MCP.
- Tests: like PRs 8 and 9.

**12. Paper (optional)**
- Scope: Fill v3 with `STABLE` builds and sha256, the User-Agent with the project URL, minimum Java, no mods and a warning if the version is `UNSUPPORTED`.
- Tests: fake Fill with ALPHA and STABLE builds (the highest STABLE wins); a version without STABLE is not offered.

## Sources

All consulted on 2026-12-19.

**e4mc**
- Code, MIT license and format of the log and the domain: https://github.com/vgskye/e4mc-minecraft-architectury (commit 1b58178), `QuiclimeSession.java`, `Config.java`, language files.
- Project, versions, hashes and dependencies on Modrinth: https://api.modrinth.com/v2/project/e4mc and https://api.modrinth.com/v2/project/e4mc/version
- Domain format: https://github.com/vgskye/e4mc-quiclime (`routing.rs`).
- Broker: https://broker.e4mc.link/getBestRelay
- Web and privacy: https://e4mc.link and https://e4mc.link/privacy (404).

**playit**
- Agent, BSD-2 license and `playitd --ipc stdio` mode: https://github.com/playit-cloud/playit-agent and its README.
- Release v2.1.1 and sha256 of the binaries: https://api.github.com/repos/playit-cloud/playit-agent/releases/latest
- Linking and endpoints: https://docs.rs/playit-api-client/0.1.2/src/playit_api_client/api.rs.html and `lib.rs` of the same package.
- Terms: https://playit.gg/terms
- Premium: https://playit.gg/premium
- Downloads: https://playit.gg/download

**Mojang and Microsoft**
- Manifest: https://piston-meta.mojang.com/mc/game/version_manifest_v2.json
- Download links: https://net-secondary.web.minecraft-services.net/api/v1.0/download/links
- BDS page: https://www.minecraft.net/en-us/download/server/bedrock
- EULA: https://www.minecraft.net/en-us/eula
- Privacy: https://go.microsoft.com/fwlink/?LinkId=521839
- `bedrock_server_how_to.html` inside the Linux 1.26.71.1 zip.

**Minecraft Wiki**
- https://minecraft.wiki/w/Tutorial:Setting_up_a_Java_Edition_server
- https://minecraft.wiki/w/Server.properties
- https://minecraft.wiki/w/Commands/save-all
- https://minecraft.wiki/w/Bedrock_Dedicated_Server

**Fabric and Paper**
- https://meta.fabricmc.net/
- https://maven.fabricmc.net/ (`.sha1` and `.sha256`)
- https://wiki.fabricmc.net/documentation:fabric_mod_json_spec
- https://fill.papermc.io/v3/projects/paper
- https://docs.papermc.io/misc/downloads-service/

**Shard repo** (`da7e2df`, read-only)
- `core/src/{servers,launch,sessions,java,net,download,backup,secrets,events,error}.rs`, `core/src/content/`
- `ui/slint/screens/{instance,servers}.slint`, `ui/src/change_version.rs`
- `docs/{decisiones,hosting,bedrock,cli-json}.md`
- `catalog.rs`, which is not yet in `main` (branch `todoterreno/mcp-paridad`).

## Verified and assumed

**Verified** (in the cited source, on 2026-12-19):
- e4mc and playit licenses, versions and hashes, Mojang, Fabric, Paper and BDS endpoints.
- The EULA checkbox on the BDS page.
- The commands `save hold/query/resume` and `save-off/save-all/save-on`.
- The Shard code cited.

**Assumed, marked [VERIFICAR]:**
- The IPC messages of `playitd`, the linking URL and whether the native binary reads the key from an environment variable.
- The limits of playit's free plan and whether UDP is free.
- The `server/json` endpoint of Fabric.
- The texts of `Done`, `Saved the game` and `Server started.`
- The format of `list`.
- The behavior on consoles and the Windows loopback.
- Whether Xbox lets friends join on each Bedrock engine.

What in the design comes from no source is also an assumption: the supervisor, `server-ip=127.0.0.1`, the whitelist turned on and the 60 s deadline.
