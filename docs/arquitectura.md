# Architecture (spec v1, 2026-10-11)

Basis: inventory of phase 1 and D1 (Rust + Flutter). This document fixes what is built and how. The decisions with alternatives are in `docs/decisiones.md` (D2–D7); the work order is in `docs/plan.md`.

## 1. Scope

**Replicated** (with our own code): the flow of Roxy 0.6.0 that works locally or against public APIs: Microsoft login, offline accounts, instances (create, edit, trash, import), installation of versions and loaders (Vanilla, Fabric, Quilt, Forge, NeoForge; OptiFine and LabyMod with low priority), managed Java, launch with console, crash detection and Doctor, backups, worlds and datapacks, Modrinth and CurseForge (with the user's own key), skins and capes, quick servers, Rich Presence, local settings, adaptive theme, tutorial and es/en i18n.

**Not replicated**: Roxy account, server-side token backup, ecosystem (wallet, store, inventory, achievements), battle pass, leaderboard, referrals, partner news, Google/Discord linking, telemetry.

**Later, in `server/`** (optional): friends and presence, LAN over the internet (relay), shared or synchronized instances, offline skins (Yggdrasil), updater releases.

**Improvements over the original**:
- No mandatory own account: the launcher starts and launches without a server.
- Real multiplatform: library and natives rules for linux/windows/osx and x86_64/aarch64; the original only knew linux x86_64.
- Downloads with retries and backoff, cache of the JSON files (manifest, version, loaders) and offline mode when everything is installed.
- Version JSON stored on disk in the standard layout `versions/<id>/<id>.json` (the original asked for it at every startup). The `inheritsFrom` merge is done on load.
- Java from Azul or, if it fails, from Amazon Corretto or Adoptium, verified with the SHA-256 that each one publishes.
- Resolution applied (`--width/--height`), which the original stored but did not use.
- Several games at once (optional by setting).
- Launcher metadata outside the `gameDir` and backups outside the instance.
- Server status with our own Server List Ping instead of `mcsrvstat`; local skin rendering instead of `visage`/`minotar`.

## 2. Repository structure

```
Cargo.toml              workspace: core, app/rust (and server/ when it exists)
core/                   crate `lcore` (library) + CLI binary `shard`
  src/lib.rs            public facade (`Core`) and re-exports
  src/bin/shard.rs      CLI (clap); feature `cli`, on by default
  tests/                integration (wiremock, fixtures)
  tests/fixtures/       real JSON from Mojang, Fabric, Forge, logs and crash reports
app/                    Flutter project
  rust/                 bridge crate `shard_bridge` (flutter_rust_bridge); only adapts types
  lib/                  Dart: UI and state
server/                 (milestone 5) home-server services
docs/  tools/
```

`lcore` is the provisional internal name of the crate; the visible name of the app is pending (D2).

Dependency rule: `core` knows nothing about Flutter or frb. `app/rust` depends on `core` and exposes a small API with flat types. The CLI and the app use the same facade, so everything the UI does can be tested and debugged from the terminal.

## 3. Core (`core/`)

### 3.1 Modules

| Module | Responsibility |
|---|---|
| `paths` | Data directories per OS (`directories`), layout of §4, safe paths (no `..`, zip-slip) |
| `settings` | Global `settings.json` (versioned, schema migrations) |
| `net` | Single HTTP client (reqwest + rustls), own User-Agent, timeouts, retries with exponential backoff and jitter, JSON cache with ETag/Last-Modified and TTL, offline mode |
| `download` | Download queue with a concurrency limit (12 by default, configurable), SHA-1/SHA-512 verification, `.part` write + rename, aggregated progress (files and bytes), cancellation |
| `auth` | `msa` (SISU login with `minecraft-auth`, device code), `xbox` (XErr messages), `mc` (profile, skins, capes), `offline` (UUID v3 `OfflinePlayer:<nombre>`), `yggdrasil` (Shard accounts); `accounts` stores the public accounts in JSON and the secrets in the keyring |
| `meta` | Mojang manifest, version JSON, `inheritsFrom` and merge, rules (`os`, `arch`, `features`), assets index |
| `loader` | `fabric`, `quilt` (JSON profile from meta), `forge`/`neoforge` (official installer `--installClient`, see D6) |
| `java` | Detection (override, managed, PATH, typical paths per OS), installation from Azul and, if it fails or lacks that version, from Amazon Corretto and then Adoptium (`java/sources.rs`), always with checksum, selection by major (a newer one is fine for vanilla; with a loader, the exact one) |
| `instance` | Model, CRUD, 30-day trash, version change, icon, playtime |
| `launch` | Launch plan (pending downloads), natives, classpath, argument substitution, quickPlay/`--server`, resolution, process, logs, crash, exit |
| `logs` | Strips ANSI, crash report path, tail of `latest.log`/crash report |
| `doctor` | Diagnostic signatures (table in 06 §7), `FixAction`, report |
| `content` | Modrinth (`api.modrinth.com/v2`), CurseForge (official API with the user's key), install, enable/disable, delete, provenance record, dependencies, updates |
| `content::modpack` | `.mrpack` and CurseForge zip: download and `overrides` in a hidden folder, placed as an instance when complete |
| `backup` | Instance zip, retention with pinned ones, restore, scheduler |
| `world` | `level.dat` (fastnbt + flate2), rename, edit, delete, datapacks |
| `import` | Roxy (D4), official `.minecraft`, Prism/MultiMC, ATLauncher, CurseForge, Modrinth App (its SQLite database is read by our own read-only reader, `sqlite.rs`) |
| `servers` | Editable local list of quick servers; Server List Ping (TCP, handshake + status) with TTL cache |
| `events` | Event bus (`tokio::sync::broadcast`) |

### 3.2 Facade

`Core` is a cloneable handle (internal `Arc`) created with `Core::open(Options)`; `Options` lets you set the data directory (tests, `--data-dir` in the CLI). Async methods grouped by area, for example:

```rust
core.accounts().begin_msa_login() -> DeviceCode
core.accounts().complete_msa_login(&DeviceCode, CancelToken) -> Account
core.instances().create(NewInstance) -> Instance
core.launch(&instance_id, LaunchOptions) -> GameHandle
core.content().search(Query) -> Page<Project>
core.subscribe() -> broadcast::Receiver<Event>
```

Long operations accept a `CancelToken` and publish progress on the bus with a `task_id`.

### 3.3 Events

```rust
enum Event {
    Progress { task_id, owner?, stage, done, total, unit },   // files or bytes; owner = instance, if known
    TaskFinished { task_id, result },
    GameLog { game_id, stream: LogStream, line: String },
    GameCrashed { game_id, instance_id, crash_report: Option<PathBuf>, signal: Option<i32> },  // signal: Unix only
    GameExited { game_id, instance_id, code, seconds_played },
    DoctorAlert { instance_id },
    LanLink { game_id, instance_id, domain } / LanLinkEnded { game_id, instance_id },  // e4mc (lan.rs)
    BedrockSignIn { game_id, instance_id, needed },  // BedrockOnLinux's `play` said whether Xbox Live is signed out
}
```

The CLI prints them (progress bar with `indicatif`, logs in the terminal). The app receives them through an frb `StreamSink`.

### 3.4 Errors

`thiserror` in `core` with one enum per area, unified in `lcore::Error`. Each variant carries a stable `kind` (string) so that the UI translates the message and Doctor can react. Examples: `JavaVersionRequired { major }`, `HashMismatch`, `Offline`, `XboxError { xerr }`, `NotEntitled`.

### 3.5 Concurrency and processes

- Multithreaded tokio runtime. Heavy CPU or disk work (zip, hashing of large files, extraction) goes to `spawn_blocking`.
- Each game is a `GameHandle` with its own id. Several are allowed if `settings.allow_multiple_games` is on.
- The game process is launched in its own process group so that it survives if the launcher is closed (D1: "the launcher can be closed during the game"). If the launcher closes, the game keeps running and the playtime is recovered at the next startup from the saved start mark.
- Exit detected by EOF of stdout/stderr plus `wait()`, without 15 s polling.

### 3.6 Secrets

- Microsoft refresh token: in the OS keyring (Secret Service, Credential Manager, Keychain), service `<app-id>.msa`, user = UUID of the Minecraft account.
- Minecraft access token: in memory. Optionally in the keyring with its expiry, so as not to redo the chain at every startup.
- CurseForge key: in the keyring, service `<app-id>.curseforge`.
- Windows takes 2560 bytes per entry, in UTF-16, and a Microsoft session is longer. There, a secret that does not fit is saved in parts (`<user>.a0`, `<user>.a1`… or `<user>.b0`…), and its own entry says which group is the good one and the SHA-256 of the whole secret. A save writes the other group and changes that entry at the end, so one that is cut leaves the previous session.
- If there is no keyring (e.g. a session without Secret Service): a clear error and an explicit option to save to a file with `0600` permissions, off by default.
- Tokens are never written to logs; the launch command that is logged masks `--accessToken`.

### 3.7 CLI

```
shard [--data-dir DIR] [--offline] [--json]
  account  login | list | use <id> | remove <id> | add-offline <nombre> | refresh
  version  list [--snapshots] | install <id>
  loader   versions <fabric|quilt|forge|neoforge> <mc>
  java     list | install <major>
  instance list | create <nombre> --mc <v> [--loader L --loader-version V] | show | edit | delete | restore | purge
  launch   <instancia> [--server host:port] [--account id]
  content  search <q> [--type mod|resourcepack|shader|datapack] [--instance id]
           | install <inst> <proyecto>... [--dry-run] | list | enable | disable | remove
           | updates <inst> [--apply [--dry-run]]
  modpack  install <archivo|url> [--dry-run]
  logs     <instancia> [--tail N] [--crash]
  skill    install [claude|codex|<ruta>] | show
  mcp      (MCP server over stdio)
  backup   create | list | restore | delete | pin
  world    list | show | rename
  doctor   <instancia> [--fix <id>]
  import   roxy [--dry-run] | dot-minecraft <ruta> | prism <ruta>
  servers  list | add | ping <host>
```

`--json` prints results as JSON for tests, scripts and agents. The
contract (shape of errors, warnings, `--dry-run` and exit codes) is in
[`cli-json.md`](cli-json.md).

### 3.8 Tests

- **Unit** in each module: OS and architecture rules, version merging, argument substitution, slugs, Doctor signatures, backup retention, safe paths.
- **HTTP integration** with `wiremock`: full login chain (pending device code, `slow_down`, success, XErr 2148916233, 403 for an unapproved app), refresh with rotation, downloads with a wrong hash and retries, cache with 304.
- **Disk** with `tempfile`: create, edit, delete and import instances; Roxy import over a fake tree that imitates the real one (no tokens).
- **Real network** marked `#[ignore]` (run with `cargo test -- --ignored`): install vanilla and Fabric in a temporary directory, install Java.
- **Manual smoke test** with the CLI: launch an offline instance and one with a Microsoft account.
- `cargo clippy -D warnings` and `cargo fmt --check` before every commit.

## 4. Data on disk

Root `<data>`: `~/.local/share/<app-id>` (Linux), `%APPDATA%\<app-id>` (Windows), `~/Library/Application Support/<app-id>` (macOS). Configurable with `--data-dir` or the `SHARD_DATA_DIR` variable.

```
<data>/
  settings.json            global settings (language, theme, close, default memory and JVM, rpc…)
  accounts.json            accounts: uuid, name, type (msa|offline), cached skin, active account. No tokens
  servers.json             quick servers
  update-installed.json    last version the updater left in each AppImage, with its path and date: it does not go down in version between processes
  .import.lock             locked while an import from another launcher runs
  locks/                   empty files that order the work of several Shard processes (`core/src/file_lock.rs`)
  cache/http/              JSON responses with cache metadata
  cache/java-probe.json    version of each Java already probed, with the fingerprint of its files and the processor
  versions/<id>/<id>.json  version JSON as is (Mojang, loader profiles, installers)
  versions/<id>/<id>.jar   client
  libraries/               Maven layout (compatible with Roxy's and Mojang's)
  assets/{indexes,objects,skins}/
  natives/<version-id>/
  java/<major>/            managed JREs
  installers/              installer cache
  instances/<id>/
    instance.json          own metadata (schema §4.1)
    content.json           provenance of mods, resourcepacks, shaders (equivalent to .modrinth_sources.json)
    icon.png
    logs/                  logs of each game (rotated)
    game/                  --gameDir: mods, config, saves, options.txt…
  backups/<instance-id>/   zips and backups.json
  trash/<instance-id>/     deleted instances (30 days)
  logs/                    launcher-crash.log: why Shard closed on its own (128 KiB at most)
```

### 4.1 `instance.json`

```json
{
  "schema": 1,
  "id": "fabulously-optimized",
  "name": "Principal",
  "game": { "mc": "26.2", "loader": "fabric", "loader_version": "0.19.3" },
  "created_at": 1785816370,
  "last_played": 1787450000,
  "playtime_seconds": 0,
  "java": { "path": null, "memory_mb": 12288, "jvm_args": ["-XX:+UseG1GC", "..."] },
  "window": { "width": null, "height": null, "fullscreen": false },
  "backups": { "auto": true, "interval_hours": 72, "max_count": 3 },
  "dev_console": false,
  "imported_from": { "kind": "roxy", "original_id": "fabulously-optimized-1785816370", "folder": "<account>/instances/fabulously-optimized-1785816370" }
}
```

Differences from the original: stable id without epoch (with a suffix if it collides), `jvm_args` as a list, grouped fields, `schema` for migrations, trash outside the JSON (`trash/` folder).

## 5. App (`app/`)

- Stable Flutter (version pinned with fvm in `app/.fvmrc`), Dart 3.
- Stable `flutter_rust_bridge` 2.x (the latest stable seen is 2.12.0; 2.13/2.14 are in beta). The exact version is pinned in milestone 4.
- State: Riverpod. Routes: go_router. i18n: `gen-l10n` with es and en ARB (own texts, not copied from the original).
- Screens: startup, accounts (add MS with device code and offline), Home (play, account and version selector, quick servers), Instancias (list, detail with tabs for mods, worlds, screenshots, backups, settings, console), Explorar (search in Modrinth and CurseForge), Skins, Ajustes, Doctor (modal), console in a separate window or panel.
- Own design: dark theme with an accent derived from the background (palette extracted locally), configurable blur and darkening, resizable 1280×800 base, own window decorations (`window_manager`). The original's assets are not used.
- Tray, autostart, single instance and notifications with Flutter desktop plugins (`tray_manager`, `launch_at_startup`, `local_notifier` or equivalents, to be validated in milestone 4).

## 6. Packaging and updates

- Linux: AppImage and Flatpak; plus a local `PKGBUILD` for our own machine.
- Windows: installer (Inno Setup or MSIX). macOS: unsigned `.dmg`.
- Updates: check against our own releases (home-server or private repo) with our own minisign signature, or delegate to Flatpak. It does not block startup.
- CI: later; for now, `cargo test` and `flutter build linux` locally.

## 7. Unknowns that affect the spec

- Approval of the Azure app by Mojang: timeline and whether they grant it to personal projects (see `docs/guia-azure.md`). Without approval, `login_with_xbox` returns 403 and there are only offline accounts.
- Forge/NeoForge: whether the official installer with `--installClient` works without a GUI on all OSes and old versions (the original only used it on Linux). Alternative: run the processors like Prism or Modrinth App.
- Flutter desktop plugins for tray and autostart on Wayland: validate in milestone 4.
