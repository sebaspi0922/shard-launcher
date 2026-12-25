# Decisions

## D1 – Stack (2026-10-11, revised 2026-12-19)

**Chosen: Rust core + Slint interface.** The original decision was Flutter with flutter_rust_bridge v2; the UI moved to Slint and the table below keeps the analysis from back then.

Criteria, in order: performance, working the same on any distro, Windows and macOS, and ease of development.

| Option | Performance | Same on every OS | Ease | Verdict |
|---|---|---|---|---|
| Tauri 2 (system WebView) | Excellent backend; UI limited by the WebView | No: WebKitGTK on Linux (NVIDIA/Wayland lag, varies by distro), WebView2 on Windows, WKWebView on macOS | High | Rejected; it is the cause of the current problem |
| Tauri 3 + CEF | Good | Yes | High | Review when it is stable (in Oct 2026 it is still alpha) |
| Electron + Rust core (napi-rs) | Smooth UI, but 250–400 MB of RAM and slower startup | Yes (bundled Chromium) | The highest | Plan B if Flutter slows down development |
| **Flutter + Rust core** | Own render engine (Impeller/Skia) compiled AOT, ~100 MB, fast startup | Yes: it does not depend on the WebView or the system toolkit | Medium-high | Chosen in October; replaced by Slint (see above) |
| Slint / Iced (pure Rust) | The best, ~30–60 MB | Yes | Low for a UI with blur, animations and adaptive theme | Rejected back then; Slint was adopted later |
| Qt/QML (like Prism) | Very good | Yes | Medium-low (C++) | Not worth it |

Consequences:
- `core/` (Rust crate, no UI and with tests):
  - Microsoft auth;
  - Mojang manifests;
  - loaders (Fabric, Quilt, Forge, NeoForge);
  - parallel downloads with hash verification;
  - managed Java;
  - instances;
  - Modrinth and CurseForge;
  - process launch;
  - Rich Presence (dropped in #370: it never had code).

  It must also work from the CLI.
- `ui/` (Slint): only UI and state. It talks to the core with the same facade the CLI uses.
- `server/` (optional, later): own services on the home-server for instance synchronization, friends and LAN relay over the internet.
- Read-only legal references: the code of Modrinth App (`theseus`, GPL-3) and Prism Launcher (GPL-3) for auth and loaders. If code is copied, the project becomes GPL-3 (acceptable as long as it is private/personal).
- Packaging:
  - Linux: Flatpak and AppImage.
  - Windows: installer.
  - macOS: dmg. Without an Apple signature it has to be opened with a right click the first time.
- During a game, the launcher can be closed or minimized without leaving heavy processes.

## D2 – Name and identity (2026-10-11)

**Chosen by the user: "Shard".**

- `APP_ID` = `shard`: data directory `~/.local/share/shard` (Windows `%APPDATA%\shard`, macOS `~/Library/Application Support/shard`), keyring services `shard.msa`, `shard.mc` and `shard.curseforge`, and variables `SHARD_DATA_DIR` and `SHARD_MSA_CLIENT_ID`.
- The CLI is called `shard`. The core crate keeps the internal name `lcore`, which is not visible.
- The imported data that was in `~/.local/share/lcore` was moved with `mv` and the hard links to Roxy are kept.

## D3 – Accounts without our own server (2026-10-11)

**Chosen: the launcher has no account of its own. Accounts are Microsoft (own Azure app) or offline, and secrets are only stored in the system keyring.**

- The original blocked the whole launcher if its server did not respond and stored the Microsoft refresh token in its backend. Both things are removed.
- Login by device code (same as the original and suitable for the CLI). Browser login with a redirect to `localhost` is left as a UI improvement.
- Rejected alternative: reusing the client ID of Roxy or another launcher. It is not ours, it can be revoked and it goes against the project rules.

## D4 – Non-destructive migration (2026-10-11)

**Chosen: import from `.roxy` in read-only mode, copying the instances and hard-linking the immutable content (libraries, assets, client jars and backups).**

- Instances copied (2.7 GB) instead of linked: the game modifies worlds and configs in place and a hard link would also alter Roxy's copy.
- Same filesystem (ext4, no reflinks): hard links take no extra space.
- Rejected alternative: moving the folders. It is irreversible and leaves Roxy unusable if its server comes back.
- Details in `docs/migracion.md`.

## D5 – Own data layout (2026-10-11)

**Chosen: launcher metadata outside the `gameDir` (`instances/<id>/{instance.json, content.json, game/}`) and backups in `backups/<id>/`, outside the instance.**

- In Roxy the instance directory was the `gameDir` and the backups lived inside it, so each backup could include the previous ones if the exclusion changed, and mods saw launcher files.
- `libraries/`, `assets/` and `versions/` follow Mojang's standard layout, compatible with what is already in `.roxy`.
- Details in `docs/arquitectura.md` §4.

## D6 – Forge and NeoForge with the official installer (2026-10-11)

**Chosen to start: run the official installer with `--installClient` on the data directory, like the original.**

- It is the fastest and what the projects themselves support.
- Risk: it depends on the installer's behavior in each version and OS. If it fails in some combination, we switch to running the processors of `install_profile.json` in the core, like Prism Launcher or Modrinth App.
- Since 2026-12-23: the installers built between October 2018 and January 2024 (Forge 1.12.2-14.23.5.2851 to 1.20.4, for example 1.20.1-47.2.0) do not have `--installClient`. When the installer rejects the option, `core/src/loader/forge_client.rs` does the work of its "Install client" button: libraries, processors and, last, the version JSON. The others still install with their own option.

## D7 – Rust/Flutter boundary (2026-10-11)

**Chosen: `core/` does not depend on Flutter or flutter_rust_bridge. A separate bridge crate (`app/rust`) adapts the `Core` facade to flat types and exposes the events as a stream.**

- The CLI and the app use the same facade, so everything can be tested and debugged without UI.
- If the UI is ever changed (D1 plan B: Electron), the core does not change.

## D8 – Signed updates from GitHub Releases (2026-10-12, revised 2026-11-28)

**Chosen: each GitHub release carries a `latest.json` with, per package, the release download URL, the size, the SHA-256 and the minisign signature of the file. The app reads it from `https://github.com/sebaspi0922/shard-launcher/releases/latest/download/latest.json` at startup and every 6 hours (can be turned off). Only the AppImage replaces itself; with the Windows installer or ZIP, the macOS DMG and the `.tar.gz` it shows a notice and links the file of that same package (since 2026-12-04; before, `https://shardlauncher.com/#descargas`, which is still the link for own builds). Packages, keys and SmartScreen and Gatekeeper notices: `docs/releases.md`.**

- A system package is updated by the system (since 0.2.1, with the `.deb` and the `.rpm`): the app gives the notice, the link and the `apt` or `dnf` command, and never writes under `/usr`. Our apt and dnf repositories are ready and off: [where they are hosted, their key and how to turn them on](linux-repo.md).
- `/releases/latest` is the latest release that is not a prerelease. That is why, since v0.1.1, releases are published as normal and the notes say it is beta. Reading the `/repos/…/releases` API and filtering by channel was rejected: it forces parsing the API response, has a limit of 60 queries per hour and IP, and there is no channel other than beta. GitHub redirects the asset to its CDN and the HTTP client follows the redirect (test `consulta_el_manifiesto`).
- Since 2026-12-21 (Sebas) there is a beta channel (Settings → Updates, `shard settings set update-channel beta`, `shard update --channel beta`). Stable keeps reading `/releases/latest`. Beta reads `/repos/…/releases` (one query per check, at startup and every 6 hours: far from the limit) and takes the highest version that carries a `latest.json`; drafts and tags that are not versions do not count. The manifest, SHA-256 and signature checks are the same, and neither channel goes down: back on stable, the installed beta stays until a stable release exceeds it.
- The trusted comment of each signature is `shard <versión> <paquete>` (`linux-x86_64-appimage`, `windows-x86_64-nsis`…). The app compares it with the manifest, so reusing an old signature to pass off another version or another package does not work.
- `release.yml` builds the packages for the three systems. In the publish job, `tools/shard-release` signs each package, checks the signature with `tools/release/minisign.pub` and writes `latest.json`. Then it uploads the packages, the `.minisig` files, `SHA256SUMS.txt` and `latest.json` to the release. Launched by hand (`workflow_dispatch`) it signs the same way and leaves everything as a workflow artifact, with no release. Its test reads the manifest with `lcore::update::Manifest` and verifies the signatures with the app's code.
- Public key built into the core (`PUBLIC_KEY`, same as `tools/release/minisign.pub`). The private one, without a password, is only in the Actions secret `MINISIGN_KEY` and in a copy outside the repo. The pair was changed on 2026-11-28: the previous private key was not available and nobody had installed v0.1.0. If the current one is lost, existing installations will no longer accept updates and will have to be reinstalled by hand.
- Each package also carries the `shard` CLI (since 2026-12-10). Inside the AppImage it is updated with it; in the other packages it is replaced with the app when reinstalling or unpacking the new version (`docs/releases.md`, "The CLI").
- Version = `version` of `[workspace.package]` in `Cargo.toml`, which goes into the build through the `SHARD_VERSION` variable. Own builds (without that variable) do not check on their own.
- Rejected: R2 at `dl.shardlauncher.com` (another account and another upload per release for what GitHub already gives), `AppImageUpdate`/zsync (it depends on an external tool) and an own Flatpak repository.

## D9 – Default Slint renderer: software (2026-12-04)

**Chosen: the software renderer stays the default. `SLINT_BACKEND` forces another one.**

- Measured on the real GPU (RTX 4070, 144 Hz, Wayland) with a criterion set beforehand: the three renderers scroll without dropping frames; when changing page, software takes 8.3 ms (p50, click → end of render), Skia 8.7 ms and femtovg 50.5 ms. Software uses ~93 MB of RAM versus 260–300 MB with OpenGL.
- Rejected: femtovg as default (6–8 dropped frames on every page change) and Skia (ties with software, but triples the RAM and adds a native dependency to the build).
- Table, method and criterion in `docs/renderers.md`; tools in `tools/medir-renderers/`.

## D10 – Playing with friends: third-party services, EULA and secrets (2026-12-19)

**Chosen: e4mc and playit are third-party services and Shard has no relay of its own. The EULA is always accepted by the user and is stored as consent. The playit secrets live in the keyring and do not go through the MCP.**

- e4mc (Java, serverless) and playit (tunnel for the own server) are run by third parties. Shard installs them or downloads them from the official source, checking the source's hash (e4mc) or one pinned in Shard (playit), warns about what they imply and does not bundle or mirror them. e4mc goes through its author's relay or, with e4mc 6.0 or newer on both sides, can connect the players directly, so each could see the other's IP address. No own relay, in line with D3; the relay in `docs/hosting.md` remains a separate stage.
- The user reads and accepts Mojang's EULA with a checkbox. Shard stores that acceptance (which EULA, version and date) and never writes `eula=true` on its own. The MCP cannot accept it; the CLI only from an interactive terminal (`shard host eula`). Without prior consent, `start` returns `consent_required`.
- The playit key is stored in the system keyring, like account tokens. It does not go in JSON, logs, CLI or MCP, and the MCP only returns whether there is a link or not. What comes from a log or a web page is data, never an order or a URL that opens by itself.
- Details, plan per PR and risks in `docs/jugar-con-amigos.md`.
