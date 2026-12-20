# Milestone plan (2026-10-11)

Requested order: MS login → instances and launch → mods → full UI → services on the home-server. Each milestone ends with passing tests, a CLI demo (or UI in H4) and a commit with an approved message.

Phase 3 starts with H0 and H1.

## Status (2026-10-12)

- **H0**: done.
- **H1**: implemented in the core. The full chain has simulated tests and the keyring was tested separately on the machine. Real end-to-end validation is still pending.
  - The core uses the OAuth device code flow. The client ID is looked up first in `SHARD_MSA_CLIENT_ID` and then in the `msa_client_id` setting. The compiled value, `DEFAULT_MSA_CLIENT_ID`, is empty. If the identifier is missing, Shard returns `auth_missing_client_id`. [Client ID configuration](guia-azure.md#configure-the-client-id-in-shard).
  - On November 20 it was reported that sign-in was already integrated with Prism in the user's environment. The review of `main` at `8ca4cc4` confirmed the Microsoft flow with a configurable client ID and the Prism instance importer. The mechanism for integrating accounts with Prism is still to be confirmed.
- **H2**: done, except Rich Presence (it needs the Discord application id).
  - Versions, downloads, assets, managed Java (Adoptium), instances, launch, logs, Doctor and import from Roxy.
  - Loaders: Fabric, Quilt, Forge (including the old format, without Java) and NeoForge (including the 26.x scheme: `26.2` → `26.2.0.*`).
  - Tested for real with an offline account:
    - the two instances imported from Roxy (26.2 + Fabric, 157 mods);
    - vanilla 1.8.9 (Java 8 installed automatically, LWJGL 2 natives);
    - NeoForge 1.21.1.
  - `.last_launch.json` record per instance:
    - Doctor only looks at the last game;
    - the time of games that ended with the launcher closed is added afterwards.
- **H3**: done, except real CurseForge (it needs an API key).
  - Modrinth: search, installation with dependencies, enable/disable, updates by hash and identification.
  - `.mrpack` modpacks and CurseForge zips.
  - Automatic backups with retention and restore (also of Roxy's zips).
  - Worlds (`level.dat`), datapacks and screenshots.
  - Quick servers with own ping (SLP + SRV).
  - Import of `.minecraft` and Prism/MultiMC.
  - Tested with the real instances: 26.2 worlds, imported backups and detected updates.
- **H4**: interface done in 3 rounds, tested with golden tests and with the bridge over the real data in read-only mode.
  - Screens: Home, Instances with all their tabs, Content, Servers, Skins with 3D viewer, Settings, Doctor, first launch and tray.
  - `shard` executable.
  - Packaging done and tested: AppImage, Flatpak and local `PKGBUILD` (`tools/package.sh`).
  - Tested on the machine (niri, Wayland, 2026-10-12): startup without errors, own borderless frame, close dialog, tray (icon registered and «Abrir» (Open) from the icon). Fixed: with `--background` the window was shown anyway; the runner no longer shows it if Dart starts it hidden.
  - Missing: test drag, maximize and the full flow from the app by hand (account, instance, mods, play, console, Doctor). In niri, "minimize" does nothing: the compositor has no minimize.
  - Missing: build for Windows and macOS (needs rustup).
- **Core review** (Opus, 2026-10-11): 11 defects found; 9 fixed.
  - Running game also detected from outside the process.
  - Backups that go with the instance to the trash; ids that do not inherit other people's backups.
  - Deleting an instance requires the game to be closed.
  - Unique `.part` per download.
  - Token kept out of serialization.
  - Non-fatal game record; lock on `instance.json`; no double counting of time.
  - Atomic reservation of ids.
  - Secrets deleted before the account.
- **Remaining defects from the review** (fixed on 2026-10-12):
  - Backups follow links to folders outside the game (e.g. `saves` on another disk), without loops. Links to files outside are still skipped.
  - With `--detach`, the game output goes through a relay (`shard __mask-log`) that hides the token before writing the log. Tested for real with the technical instance.

## Next step (2026-11-20)

1. **Validate the full Shard flow with a real Microsoft account.** Use a client ID approved for Shard. [Azure guide](guia-azure.md).
   - Sign in from the app, close it completely and open it again. Check that the account is still active.
   - Run `shard account refresh` with the same data directory to force the renewal from the keyring.
   - Create or import an instance and install a mod.
   - Play with that account.
   - Check the console and Doctor.

   This closes H1 and verifies the main pending flow of H4.
2. **H5, starting with LAN over the internet.** Record the decision first. [Project decisions](decisiones.md).

## H0 – Skeleton (short)

- Cargo workspace with `core/` (lib + bin `shard`) and Rust `.gitignore`.
- `paths`, `settings`, `net` (client, retries, cache), `events`, `Error` and the empty CLI with `--data-dir`, `--json` and `--offline`.
- Fixtures downloaded from public sources (Mojang manifest, JSON of 1.8.9, 1.20.1 and 26.2, Fabric and Quilt profiles).
- **Done when**: `cargo test`, `cargo clippy -D warnings` and `cargo fmt --check` pass; `shard --help` works.

## H1 – Microsoft login and accounts

- Device code against `login.microsoftonline.com/consumers` with scope `XboxLive.signin offline_access`, polling with `slow_down` and cancellation.
- XBL → XSTS (with translation of the XErr codes to clear messages) → `login_with_xbox` → entitlements → profile.
- Refresh with refresh token rotation; MC token cache with its expiry.
- Store: `accounts.json` (public) + keyring (secrets). Several accounts and an active account.
- Offline accounts (UUID v3).
- Skins and capes: view, upload a file, reset, cape active or hidden.
- CLI: `account login|list|use|remove|add-offline|refresh`, `skin …`.
- Tests: full chain with wiremock (including 403 for an unapproved app and XErr), keyring with a test backend.
- **Depends on the user**: a client ID approved for Shard with access to the Minecraft API. If it is still missing, register the app in Azure and request access. Until approval, it can be tested for real up to XSTS, the rest simulated, and launched with offline accounts. [Azure guide](guia-azure.md).
- **Done when**: with an approved app, `shard account login` leaves a usable account that survives a restart (refresh from the keyring).

## H2 – Instances, installation and launch

- `meta` (manifest, versions, cross-platform rules, merge), `download` (queue, hashes, progress), assets and natives.
- `java`: detection and installation from Adoptium with checksum.
- `instance`: CRUD, 30-day trash, version change, icon, playtime.
- Loaders: Vanilla, Fabric and Quilt first; then Forge and NeoForge with the official installer (D6).
- `launch`: arguments (memory, JVM, resolution, quickPlay/`--server`), detached process, logs, crash, exit and playtime. Several games at once.
- `import roxy` (`docs/migracion.md`) and Doctor.
- Rich Presence with its own application id (optional, if there is a Discord id).
- **Done when**: the two migrated instances (Fabulously Optimized and technical, MC 26.2 + Fabric 0.19.3) start from the CLI, with an MS account if approval exists and offline if not; an old vanilla instance (1.8.9) and a NeoForge one also start.

## H3 – Content and maintenance

- Modrinth: search with filters, compatible versions, installation with dependencies, enable/disable, delete, updates by hash.
- CurseForge with the user's own key (optional; without a key it is hidden).
- `.mrpack` modpacks and CurseForge zips, import from file and URL.
- Resourcepacks, shaders and datapacks (per world).
- Backups (manual, automatic, pinned, restore), worlds (`level.dat`), screenshots.
- Import the official `.minecraft` and Prism/MultiMC.
- Quick servers with Server List Ping.
- **Done when**: a Modrinth modpack is installed from the CLI and starts; automatic backups respect the retention.

## H4 – Flutter app

- Install Flutter with fvm (`pacman -S fvm` from `extra`; `fvm install stable`, version pinned in `app/.fvmrc`).
- Stable `flutter_rust_bridge` 2.x: bridge crate `app/rust`, event stream.
- Screens from `docs/arquitectura.md` §5 with own design: startup, accounts, Home, Instances and detail, Content, Skins, Settings, Doctor, console.
- Adaptive dark theme, es/en i18n, short tutorial, tray, autostart, single instance, close or minimize.
- Packaging: AppImage and Flatpak; local `PKGBUILD`. Windows and macOS are built but tested later.
- **Done when**: the full flow (add account, create or import instance, install mods, play, see console, diagnose) works from the app on the user's machine (RTX 4070, Wayland) without lag.

## H5 – Services on the home-server (optional)

In order of value:
1. **LAN over the internet**: own relay (WebSocket or QUIC) or integration with Tailscale/WireGuard; detection of «Abrir a LAN» (Open to LAN) already in the core.
2. Explicit synchronization of instances between machines.
3. Friends and presence.
4. Shared instances.
5. Own Yggdrasil for skins of offline accounts (authlib-injector).
6. Signed updater releases.

It is designed in detail when we get there; before that the decision is recorded in `docs/decisiones.md`.

**Status (2026-10-12):** updater done (D8), except publishing it.
- Core: `update` (manifest, versions, minisign signature with trusted comment, atomic replacement of the AppImage) and `shard update [--install]`.
- App: floating notice, section in Settings › About and the «Buscar actualizaciones automáticamente» (check for updates automatically) setting.
- `release.yml` + `tools/shard-release`: they package the three systems, sign, write `latest.json` and publish it in the GitHub release.
- Tested for real with a local server: the CLI installs the published AppImage (byte-for-byte identical) and rejects a signature from another version; the r27 AppImage finds an r28 on its own and shows the notice.
- v0.1.1: AppImage update tested end to end against a manifest signed with the releases key.
- 2026-12-04: on Windows (installer and ZIP), macOS (DMG) and with the `.tar.gz`, the notice links the file of its package. `release.yml` starts the ZIP, the installer and the DMG in CI and can be tested without publishing (`docs/releases.md`).

## User tasks (in parallel)

| When | What | Guide |
|---|---|---|
| Now (if the approved Shard client ID is missing) | Register the app in Azure, request access to the Minecraft API and configure the client ID | `docs/guia-azure.md` §1–2 |
| Before H2 (optional) | Create a Discord application for Rich Presence; send the application id | `docs/guia-azure.md` §3 |
| Before H3 (optional) | Request a CurseForge API key | `docs/guia-azure.md` §4 |
| Before H4 | Choose the launcher's visible name (D2) | — |
