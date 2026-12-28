# Bedrock instances

Shard opens Minecraft Bedrock with an external **engine**: the Microsoft Store
game on Windows, [BedrockOnLinux](https://github.com/Wyze3306/BedrockOnLinux)
on Linux, [Blockintosh](https://blockintosh.multision.dev) on macOS and, with the
Android license, [mcpelauncher](https://mcpelauncher.readthedocs.io) on Linux
and macOS. It is the same "bridge" model as [Horizon](horizon.md): Shard does not
include or redistribute anything.

## What Shard never does

- It does not store Xbox or Google accounts: each engine does its own login.
- It does not download the game or modify it. It does not enable the engines' DLL
  injection, LeviLamina or BetterRTX, and on Windows it does not sideload or touch the exe.
- On the Android path it does not download the APK or apply compatibility modules: it only opens
  the app the user already installed.

## The instance

It is one more `LoaderKind` (`loader: "bedrock"`):

| Field | Value |
| --- | --- |
| `game.loader_version` | the engine: `windows_store`, `bedrock_on_linux`, `blockintosh` or `mcpelauncher` |
| `game.mc` | `latest` (whichever the engine has; the newest release if BedrockOnLinux has none), `preview` or a build if the engine lets you choose |

It has no Java, `game/` or mods: worlds live where the engine stores them. In the
UI there are no Worlds, Screenshots, Backups or Doctor, and no memory, JVM or window
in Settings; there is a line with the worlds folder and a button to open it. The
Content tab is the Bedrock one (see [Content](#content)).

## Two ways to open

- **Own process** (BedrockOnLinux): Shard sees the PID, the log and the exit
  code, and counts play time, as with Java.
- **Handoff** (Store, Blockintosh, mcpelauncher): Shard opens the game and stops
  following it. For the UI and the CLI it is a game that starts and ends right away
  (code 0, 0 s); `last_played` is recorded, not play time.

## Stopping the game

- **BedrockOnLinux**: only the Shard process that opened the game can stop it: the app, or the
  MCP server that launched it. `play` does not carry the instance's folder in its command
  line, so any other process (`shard instance stop`, another MCP session, the app after a
  restart) does not see the game and does nothing (`stopped: false`).
  - Shard runs `bedrock-on-linux instances close default` (3.0.0 and later), which closes the
    game's window and stops what is left after 15 s. **With a world open, the last things done
    in it can be lost**: in a test with a real game (Bedrock 26.65), a block placed a few seconds
    before stopping was gone. After leaving the world first, the block was still there. The app
    says so before stopping.
  - It can only ask an X11 window (BoL's default, also under XWayland): with BoL's own gamescope
    or `BOL_INPUT=wayland` the game does not even get the request.
  - If BoL cannot do it (an older version, or the game is not open yet), Shard sends SIGTERM to
    `play`. As a **Flatpak** it is always SIGTERM, because a second `flatpak run` does not see
    the game: what was not saved is lost, so leave the world first there too.
  - Shard never kills it: BoL would keep its GPU crash marker and refuse to play after a
    reboot. If `play` is still there after 45 s, it fails with `instance_running`.
- **Microsoft Store, Blockintosh, mcpelauncher**: Shard does not follow the game, so it
  cannot stop it (`stopped: false`).

## Engines

| | Windows Store | BedrockOnLinux | Blockintosh | mcpelauncher |
| --- | --- | --- | --- | --- |
| System | Windows | Linux | macOS | Linux, macOS |
| Choose version | No | Yes | In its app | In its app |
| Account | The Windows or Xbox one | Its Microsoft login | Its Microsoft login | Its Google Play login |
| Tested with | — | 3.0.2 | 0.7.1 | 1.8.8 |

If the detected version of an engine is from a different major series than the tested one, Shard
warns (`version_warning`) and lets you try anyway.

An instance of an engine that does not work on this system (the data folder came from another one)
stays in the list, but opening it fails with `invalid_input`; the app says to create a new one.

## Windows: Microsoft Store

- **Detect**: a single PowerShell call, `Get-AppxPackage -Name
  Microsoft.MinecraftUWP,Microsoft.MinecraftWindowsBeta`, which gives the name, the version
  and the `InstallLocation` of each package. Minecraft and Preview are two packages and two
  Store listings, and an instance uses its own: `preview` opens Preview and the others open
  Minecraft. If its channel is missing, opening fails with `invalid_input` and the listing of that channel
  (the app says that it is not installed, as when any other engine is missing):

  | Channel | Package | Listing |
  |---|---|---|
  | Minecraft | `Microsoft.MinecraftUWP` | `ms-windows-store://pdp/?productid=9NBLGGH2JHXJ` |
  | Preview | `Microsoft.MinecraftWindowsBeta` | `ms-windows-store://pdp/?productid=9P5X4QVLC2XR` |

  A package registered with an empty `InstallLocation`, or one that does not exist (broken
  install, or on a removed drive), counts as not installed: `engines status` warns
  that it must be reinstalled from the Store (field `version_warning`).
- **Where the game lives**: in `C:\XboxGames\<juego>\Content` (the folder can be
  moved to another drive), not in `WindowsApps`. The exe is encrypted: Shard does not touch it.
- **Version**: the package's, exactly as Windows gives it, without interpreting it (the GDK
  format is not verified). In `detected`, `version` is Minecraft's and
  `preview_version` (only if Preview is installed) is Preview's; if only
  Preview is installed, `version` is `null` and the window, which only creates
  instances of the normal Minecraft, offers to install that one.
- **Open** (handoff): `ShellExecuteW("minecraft:")` (`minecraft-preview:` in a
  `preview` instance). If Windows does not accept it, it tries
  `shell:AppsFolder\Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game`.
- **Worlds**: `%APPDATA%\Minecraft Bedrock` (Preview: `Minecraft Bedrock Preview`),
  with one folder per account in `Users\`.
- **Version**: the Store's. Choosing another needs sideloading and developer mode: it is not done.
- **Not verified on a real Windows** (still to be tested): the AppId `Game`, that
  `minecraft-preview:` opens Preview (with both installed the protocol association
  may be ambiguous), the `Version` format, that `InstallLocation` comes out
  empty on a broken install and the two Store product ids.

## Linux: BedrockOnLinux

Tested with 3.0.2 (`--version`, `versions`, `doctor` on a real machine, without
signing in or opening the game).

- **Detect**, in order: `bedrock-on-linux` in the `PATH`, the Flatpak
  `io.github.wyze3306.BedrockOnLinux` (`flatpak info`) and the AppImage that Shard
  installs in `bedrock/engines/bol/BedrockOnLinux.AppImage`. The version comes from
  `--version` (`BedrockOnLinux 3.0.2`). An AppImage that is empty or cannot be run, as a
  cut install could leave it, counts as not installed.
- **Install** (`shard bedrock install bedrock_on_linux` or «Instalar» (Install)): it downloads the
  AppImage of the latest stable GitHub release and checks it against
  `BedrockOnLinux-<v>-SHA256SUMS`. That file is not signed: the trust is that of
  GitHub's HTTPS, like anyone's first download. After that the AppImage
  updates itself.
- **Versions**: `versions --beta`, only the `release` and `preview` editions. It has
  no JSON output: the text is read (header `Nombre  (--mc <id>)` and one build per
  line, with `installed` if it already is).
- **Launch** (own process): `bedrock-on-linux play`, with stdout and stderr to Shard's
  log. With `preview` or a build, `setup --mc <release|preview>
  [--version <build>]` first, which leaves it selected (it may download it: it needs the account linked
  in BoL). With `latest`, `setup --mc release` first only if `versions --installed` has no
  build `in use`, as in a BoL just installed: `play` never downloads the first one. In a Flatpak, `flatpak run io.github.wyze3306.BedrockOnLinux …`.
  Shard starts every engine without `APPIMAGE`, `APPDIR`, `ARGV0` and `OWD`: BoL would take
  the `APPIMAGE` of Shard for its own and point its shortcuts at it.
- **Profile**: BoL's Default, with its account and its worlds. One profile per
  instance (`--profile`) requires creating it and signing in again: left for later.
- **Xbox Live**: BoL 3.0.2 signs everyone out once ("Signed out by this update…"), and
  `play` then opens the game offline, with worlds but without Realms, servers, friends or
  Marketplace. Shard reads `play`'s first line about the account: a sign-out line (`Not
  signed in`, `No Microsoft account is linked`, `Signed out by this update`, `The
  Microsoft account an earlier version`, `Sign in with: … login`) or the start line
  (`Starting Minecraft …`). The first one decides and
  is saved as the file `bedrock/bol-xbox-signed-out` (it exists = signed out); the UI and
  `shard launch` get `Event::BedrockSignIn`. Only launches that Shard follows count (the
  app and `shard launch` without `--detach`; not `--detach` or the MCP's
  `launch_instance`). A `setup` that fails because no account is signed in (`Sign in with: …
  store-login`) saves the same file, in every launch: `play` does not run then, and the
  first `login` also links the account that downloads the game. BoL can lose only that one.
- **Sign in** («Iniciar sesión en Xbox» (Sign in to Xbox) on the instance, or `shard bedrock
  login`): it runs `bedrock-on-linux login`, which opens BoL's own Microsoft window, and
  waits until it ends. If it answers that an account was already linked and the file is there, it
  runs `store-login` too, which links the account of the download. Exit 0 removes the file. Shard never sees the account or its tokens.
  BoL before 3.0 signs in with a device code that Shard cannot show: it is refused with
  `invalid_input`. If BoL is no longer detected, the file is removed too (`invalid_input`;
  a later `play` sets it again). Any other exit is `auth_unexpected` with BoL's last
  `error` message, all its paragraphs; the app treats "The Microsoft sign-in window was
  closed…" as a cancel, not a failure. A launch from Home, the list or the tray that
  comes out signed out gets a toast that points to the instance's page.
- **Worlds**: `<datos>/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock`
  (`~/.local/share/bedrock-on-linux`, or `~/.var/app/<id>/data/bedrock-on-linux` in Flatpak).
  If the person moved it in BoL's Settings > Advanced > Storage, `<datos>` is the folder written
  in `~/.config/bedrock-on-linux/install_location` (Flatpak:
  `~/.var/app/<id>/config/bedrock-on-linux/install_location`).
  Preview, or a build of its channel according to `versions`, uses `Minecraft Bedrock Preview`
  next to it. With `latest` it is the folder of the build `in use` according to `versions
  --installed`, the one `play` opens: after playing a Preview instance, that of Preview.
- **Never** calls `inject`, `betterrtx` or LeviLamina.
- If Shard runs as a Flatpak it does not see the system's BoL (it would need `flatpak-spawn --host`).

## macOS: Blockintosh

- **Detect**: `Blockintosh.app` in `/Applications` or `~/Applications`, or by its
  bundle id `dev.bedrockonmacos.launcher` with `mdfind`. The version is
  `CFBundleShortVersionString` of the `Info.plist` (with `plutil`).
- **Install** (`shard bedrock install blockintosh` or «Instalar»): it reads the Sparkle
  feed (`updates/appcast.xml`; `appcast-intel.xml` on Intel), downloads the zip of the
  newest version that this macOS can open (`sparkle:minimumSystemVersion`; if there is none, it
  says which macOS is needed and downloads nothing) and checks its Ed25519 signature
  (`sparkle:edSignature`) with the key in `sparkle-public-key.txt`, which ships inside Shard.
  The signature covers the whole file, so the zip (~900 MB) is held in memory while it is
  checked. Then it opens it with `ditto` in `/Applications` (or `~/Applications`) and Sparkle updates it.
  It extracts to `.Blockintosh.app.part` there and renames the app at the end: a failed
  install leaves nothing.
- **Launch** (handoff): `open -b dev.bedrockonmacos.launcher`. Blockintosh chooses the
  version and the account; it has no CLI or URL scheme, and its `launcher_service.py` is
  internal, so it is not used.
- **Worlds and content**: Blockintosh stores them per profile; Shard does not know where.

## Android: mcpelauncher (Linux) and mcpelauncher-swift (macOS)

Shard only detects and opens what the user already installed. It does not download the APK, does not
apply mcpelauncher's compatibility modules, does not touch the PairIP protection
and does not call `mcpelauncher-client` directly. It always shows the notice that it runs
behind the game (Realms and new servers may not accept it).

- **Detect on Linux**: the Flatpak `io.mrarm.mcpelauncher` (with its version, through
  `flatpak info`), `mcpelauncher-ui-qt` in the `PATH` or an AppImage with permission to run in `~/Applications` or
  `~/.local/bin`: the official one (`Minecraft_Bedrock_Launcher-….AppImage`) or another with
  "mcpelauncher" in the name. The UI has no
  `--version`, so outside the Flatpak it is seen without a version.
- **Detect on macOS**: `Minecraft Bedrock Launcher.app` (mcpelauncher-swift) in
  `/Applications` or `~/Applications`. It numbers separately (0.x), so it is not compared
  with Linux's 1.8.8.
- **Launch** (handoff): `flatpak run io.mrarm.mcpelauncher`, the program or the
  AppImage without waiting for it to close; on macOS, `open -a`.
- **Worlds** (Linux): `~/.local/share/mcpelauncher/games/com.mojang/minecraftWorlds`
  (Flatpak: `~/.var/app/io.mrarm.mcpelauncher/data/mcpelauncher/games/com.mojang/…`).
  Not verified with the game installed.
- **Install**: «Cómo instalar» (How to install) opens the mcpelauncher guide (on macOS, the one for
  mcpelauncher-swift).

## Content

Shard installs into the instance what is already on disk (`.mcpack`, `.mcaddon`,
`.mcworld`, `.mctemplate`, or a `.zip` that contains one of those) or what it downloads from
CurseForge (see below), with the same installation. With the game open it fails: Shard knows
this in BedrockOnLinux (own process; a game opened from any of its instances counts, because
they share the prefix, also if another Shard opened it, like the window or `shard launch`); with the handoff engines it cannot know, so **close the game first**.

### From CurseForge

- CurseForge needs **your** API key (`shard settings set-curseforge-key`, the same one as
  for Java). Without it, searching and installing give `curseforge_key_missing`.
- Bedrock is another game in the API (`gameId` 78022; Java is 432). Shard offers three classes:
  add-ons (4984), textures (6929) and maps or worlds (6913). Scripts and skins are not offered, for
  now. The search does not filter by version or by loader.
- The versions of a project are its available files (`isAvailable`) with extension
  `.mcpack`, `.mcaddon`, `.mcworld`, `.mctemplate` or `.zip`, newest first. A
  project that is not Bedrock gives `invalid_input`.
- Installing downloads the file to a temporary folder in `<datos>/cache/` (checking the
  SHA-1 that the API gives), installs it like a local file and deletes the folder, also if
  something fails. Before downloading anything it checks all the requested projects.
- If the API gives no `downloadUrl`, the author does not allow downloading from other apps: Shard does not build the
  CDN URL by hand (as it does for Java). It gives `invalid_input` with the project page:
  download it there and import it with `shard content import`.
- Nothing from the API is stored on disk (CurseForge terms of use, 3.1(e)).
- MCPEDL has no API: download the file from its site and import it with `shard content import`.

### In the UI

- Browse searches the edition of the target instance; with no target, some chips (Java,
  Bedrock, Horizon) choose the edition and Shard remembers the last one (`content_edition` in
  `ui.json`). In Bedrock: CurseForge, add-ons, textures and worlds, with no version or
  loader filter. Without a key, an empty state says where to put it. The sheet lets you activate the pack
  in a world (optional) and, if the author does not allow downloading a file, it says so with a button to
  their page.
- The instance's Content tab lists packs, worlds and templates
  (`bedrock_list_content`), with their type and the worlds where each pack is active. A menu
  per row enables or disables the pack in each world; «Quitar» (Remove) asks for confirmation and warns
  that no copy remains (worlds are deleted from the game, and Marketplace content is not touched);
  «Importar archivo» (Import file) installs a local file (the notice says if part of it failed)
  and «Añadir» (Add) opens Browse in Bedrock.
- With Blockintosh, and with mcpelauncher on macOS (`EngineId::installs_content`), the tab
  explains that content is imported from the engine's app.
- If the engine has no data folder yet (an instance that was never opened;
  `Core::bedrock_data_folder_missing`), the tab asks to open the game once, and
  importing or installing say so in their notice instead of the generic error. The notice also asks
  to sign in to the game if a world has no account to go to.

Each engine stores content in two `com.mojang` folders:

| Engine | Packs (`behavior_packs/`, `resource_packs/`, `skin_packs/`) | Worlds and templates (`minecraftWorlds/`, `world_templates/`) |
| --- | --- | --- |
| Microsoft Store | `%APPDATA%\Minecraft Bedrock\Users\Shared\games\com.mojang` | `…\Users\<id>\games\com.mojang` |
| BedrockOnLinux | the same, inside the Wine prefix (see above) | the same |
| mcpelauncher (Linux) | `<datos>/mcpelauncher/games/com.mojang` | the same |
| Blockintosh, mcpelauncher on macOS | not supported | not supported |

- `<id>` is the account whose `minecraftpe/options.txt` was touched most recently. If
  there is none, or the engine's data folder does not exist, Shard asks to open the
  game once and sign in.
- Blockintosh stores content per profile, each with its own Wine prefix, and Shard
  does not know which one the instance uses (`scripts/launcher_profiles.py` of
  `multision/BedrockOnMacOS`). On macOS it does not write to mcpelauncher either. In both cases
  the command gives `invalid_input` and says to import from the engine's app.
- Each folder with `level.dat` and `db/` (at the root or inside other folders; a file can have
  several) is a world, and a template if the file is `.mctemplate` or its manifest is
  `world_template`. The packs inside it stay in it. Next to it there can be other files and
  folders, like a readme or screenshots. Outside of the worlds, each `manifest.json`, in a folder
  or in a `.mcpack`, is a pack: `resources` goes to `resource_packs`;
  `data`, `script` and `client_data` to `behavior_packs`; `skin_pack` to `skin_packs`. A
  `.mcaddon` can contain `.mcpack` files (up to two levels). Comments (`//`, `/* */`), a
  comma after the last item and line breaks inside a text are accepted in `manifest.json`.
- A pack is installed in `<nombre>_<8 primeros del uuid>`. If there is already one with the same
  uuid, a higher version replaces it (`1.4.2` is higher than `1.4.2-beta.1`) and the same or
  lower one touches nothing («ya instalado», already installed). A world gets a new 12-character id.
- The zip is extracted to a temporary folder next to the destination and renamed at the end.
  Paths with `..`, symbolic links and files of more than
  50 000 entries or 4 GiB uncompressed are rejected (counting nested ones).
- Marketplace packs (with an encrypted `contents.json`, or without a readable manifest) are not
  installed or deleted: they are listed as `marketplace`. A `contents.json` in plain
  JSON, like the one in Mojang packs, does not count. A template without `manifest.json`
  is rejected.
- When a pack is replaced by a higher version, the worlds where it was already active move to
  the new version, whichever account they belong to: the accounts share the packs.
- `--world <mundo>` (folder or exact name from `levelname.txt`) leaves the packs
  active in that world, with their dependencies installed: it adds or updates its
  entry in `world_behavior_packs.json` or `world_resource_packs.json` and keeps the
  others. If that file exists and is not a list, it gives an error and does not touch it.
  Shard does not touch the experiments in `level.dat`: if the pack asks for one, it is activated from the
  game.
- Removing deletes the pack (or the template) and its entry in the worlds of every account.
  Worlds are not deleted from Shard: the game already has its button.

## CLI and MCP

```
shard bedrock engines [--json]
shard bedrock versions <motor> [--json]
shard bedrock install <motor> [--json]
shard bedrock login [--json]
shard engines status --edition bedrock [--json]
shard engines install <motor> [--json]
shard instance create <nombre> --edition bedrock [--engine <motor>] [--build <build>]
shard instance list --edition bedrock
shard launch <instancia>
shard launch --edition bedrock
shard content search <texto> --edition bedrock [--type addon|texture|world] [--sort …] [--limit N] [--offset N]
shard content versions <proyecto> --edition bedrock
shard content install <instancia> <proyecto>… [--version <fileId>] [--world <mundo>] [--dry-run]
shard content import <instancia> <archivo> [--world <mundo>]
shard content list <instancia>
shard content enable|disable <instancia> <id> --world <mundo>
shard content remove <instancia> <id>
```

Without `--engine` the system's engine is used (`bedrock::default_engine`): Windows,
Microsoft Store; Linux, BedrockOnLinux; macOS, Blockintosh. The Android path
(mcpelauncher) has to be asked for. `--bedrock <motor>` still works as an alias for
`--edition bedrock --engine <motor>`. `launch --edition bedrock` opens the most recently
played Bedrock instance.

`engines status` and `install` give the same as `bedrock engines|install`, with Horizon's
engines in the same list. The MCP has `engines_status` (with `engine`, the versions
that engine lets you choose), `install_engine`, `create_instance`
(`edition: "bedrock"`, `engine`, `build`; `bedrock` still works),
`list_instances` with `edition` and `launch_instance` (its `account` and `account_type` are
`invalid_input` here). For content, `instance_details` (its
`content`), `import_content`, `remove_content` (with `confirm: true`) and `set_content_enabled`
(with `world`) also work for Java and Horizon. The rest of the Bedrock CLI (`bedrock
versions`, `content list`…) goes through `find_command` and `run_command`.
`bedrock login` is not on the MCP (signing in to an account is the user's): `engines_status`
only says, with `sign_in_needed`, that BedrockOnLinux played signed out of Xbox Live or had no
account to download the game.
`content search` and `versions` with `--instance` of a Bedrock instance use Bedrock without
`--edition`; `content install` with a Bedrock instance uses CurseForge. In the MCP,
`search_content` accepts `edition` (with a Bedrock `instance` it infers it) and
`install_content` with a Bedrock instance installs from CurseForge (with `world`).
JSON contract in [cli-json.md](cli-json.md#bedrock).

## Screenshots

`cargo test -p shard-ui --test bedrock` leaves in `target/bedrock-capturas/` the
«Nueva instancia → Bedrock» (New instance → Bedrock) dialog with each state of the engine selector and the
detail of an instance.
