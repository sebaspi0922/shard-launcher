# Horizon instances

[Horizon](https://github.com/horizon-rust/horizon) is a Minecraft Java 26.3 client
written in Rust (LGPL-3.0-or-later). Shard launches it as a separate program with
its *Launch API* (experimental, 0.1 line): it does not include or redistribute it,
and it does not use `horizon-launcher`.

## What Shard does

| Step | How |
| --- | --- |
| Build | `horizon install` downloads `horizon-<platform>` from the GitHub releases and checks the signature of `SHA256SUMS` (Ed25519 over `horizon release <version>\n` + `SHA256SUMS`) with the key in `crates/horizon-release-sign/release-keys.txt`, and then the SHA-256 of the file. A normal release signs its tag in `SHA256SUMS.sig`. The nightly (moving tag `nightly`) is installed as the version in its title (`Nightly 2026-12-13 · 7ec3f5b` → `nightly-2026-12-13-7ec3f5b`) and only with `SHA256SUMS.v2.sig`, signed for that exact version; its `SHA256SUMS.sig` signs the channel, and any old nightly has it. `horizon import` accepts a local folder or file, without a signature. |
| Compatibility | `horizon-client --launch-api` and `horizon-prepare --launch-api` before using the build. Only the 0.1 line, and only options that the build lists. |
| Prepare | `horizon-prepare --prepare --minecraft-dir <Shard data> --server-jar … --java-home … --output horizon/prepared/<tag> --complete --progress json`, with the 26.3 files and Shard's Java 25. Those files are checked by their SHA-1 first, as `horizon-prepare` does, and a damaged one is downloaded again. Mojang republishes the JSON of a version (the asset index changes and sometimes libraries, like `lwjgl-freetype` in 26.3; the jars do not) and a build only accepts the ones pinned by its `research-lock.json`: if Shard's is not one of those, the one the build pins is downloaded from piston-meta, by its SHA-1, with the libraries it asks for and that are missing, and it is passed with `--version-json`, as horizon-launcher does. Before each start, `--check`. |
| Launch | `horizon-client --resources … --game-dir <inst>/game --home <inst>/game … --session-stdin`. The session JSON (`name`, `uuid`, `access_token`, `user_type: "msa"`) is written to standard input and closed; Shard's log hides the token. |
| Exit | Code 0, 1, 2, 101 or 75. `Horizon: crash report saved to <path>` counts as a crash report. |

## Account

Microsoft accounts only (`microsoft_required` with offline or Shard). This is the
condition that Horizon asks of external launchers: start only for whoever owns
Minecraft: Java Edition, and download the server jar only for that person. Shard
already checks that the account has the game when signing in.

## Disk

```
horizon/builds/<tag>/        the whole build (horizon-client, horizon-prepare, research-lock.json, exporters/)
horizon/builds/<tag>.json    origin (release or import), sha256 and the answer of --launch-api
horizon/prepared/<tag>/      resources written by horizon-prepare (~1 GB with the sounds)
horizon/server/<mc>.jar      server jar for the first preparation
horizon/versions/<mc>/<sha1>.json  version JSON pinned by the build, if Shard's is a different one
instances/<id>/game/         saves, options.txt, resourcepacks/, shaderpacks/, horizon-mods/, horizon-mods.txt, logs/
```

`horizon update` does not delete the previous build: GitHub only has today's
nightly and it is useful to be able to go back, with `shard instance set <inst>
loader-version <tag>`. The instance takes the Minecraft version of that build. The
worlds that a newer Minecraft opened are not converted back: the backup that `horizon
update` makes has them as they were.

## Origin of the builds

By default `https://api.github.com/repos/horizon-rust/horizon/releases`. The
`horizon_releases_url` setting in `settings.json` changes it if the origin
moves; the signature is still checked with Horizon's key. The releases
`launcher@…`, `sdk-…` and `mod-index-…` do not carry the build file and are
not chosen. Tested on 17 Dec 2026 with the nightly of 13 Dec (`7ec3f5b`): it installs,
creates the instance, and `prepare`/`launch` ask for the Microsoft account.

## CLI and MCP

```
shard horizon install [latest|<tag>] [--dry-run]
shard engines status --edition horizon
shard engines install horizon [--build latest|<tag>] [--dry-run]
shard instance create <nombre> --edition horizon [--build latest|<tag>] [--dry-run]
shard instance list --edition horizon
shard launch --edition horizon
```

`instance create --edition horizon` does the same as `shard horizon create` (which
still exists) and gives the same output. `launch --edition horizon` opens the
most recently played Horizon instance. In the MCP, `create_instance` with
`edition: "horizon"` (and `build`) downloads the build if it is missing and creates the instance;
`launch_instance` opens it, with the selected account or, for that game only, with the saved
Microsoft one that `account` and `account_type` name. `engines status` and `engines install
horizon` repeat `horizon builds` and `install` next to the Bedrock engines (MCP: `engines_status`,
`install_engine`). The rest of the commands are in [cli-json.md](cli-json.md#horizon).

## Mods

Shard installs mods, shaders, resource packs and datapacks from Horizon's official
registry ([horizon-rust/horizon-mods](https://github.com/horizon-rust/horizon-mods)),
without the Horizon launcher. It reads its `index.json`
(`https://horizon-rust.github.io/horizon-mods/index.json`, schema 1; the
`horizon_mods_index_url` setting in `settings.json` changes it) and keeps it for a few minutes
in memory, not on disk. A schema greater than 1 is an error: Shard does not read it
halfway. Code in `core/src/content/horizon.rs`.

| registry `kind` | Installed in `instances/<id>/game/` |
| --- | --- |
| `mod` (content or wasm `.hmod`) | `horizon-mods/<id>.hmod`, active with `mod.<id>:true` in `horizon-mods.txt` |
| `shader` (`.hshader`) and `shaderpack` (zip with `shaders/`) | `shaderpacks/` (activated by choosing it, like local ones) |
| `resourcepack` | `resourcepacks/` |
| `datapack` | `saves/<world>/datapacks/` (with `--world`) |

Not offered: `native-mod` (it is compiled against the build and runs with the
player's permissions, without a sandbox), `modpack` (`.hpack`), the types Shard does not know,
anything the index marks as `revoked` (the whole project or one file), and
versions with `capabilities` other than `registries`, like the official launcher.

**Compatibility.** The version has to be for the instance's Minecraft
(`game`, today `26.3`) and, for mods and `.hshader`, for a line of the content API
that the build loads: Shard saves `content` from `horizon-client --launch-api` in
`horizon/builds/<tag>.json`. A build installed before this was saved, or one that does not
declare it, is taken as loading only `0.2`: it is the only one the registry
publishes today, and the careful choice is not to offer another one blindly. Without an instance
(`content search --source horizon`) that same line is used.

**On install**, each file:

1. It is only downloaded over https from an asset of a GitHub release
   (`https://github.com/<owner>/<repo>/releases/download/<tag>/<file>`, the only
   thing the registry publishes; the redirects to `*.githubusercontent.com`
   are already allowed by the core's network layer). With a custom index, also from its
   own server. A custom index and its files go over https; over http
   only on loopback (`localhost`, `127.0.0.1`, `::1`): without TLS, the SHA-256 of the
   index protects nothing.
2. It is downloaded to a hidden temporary file next to the destination, with the size and the SHA-256 from the
   index (the registry does not go over 64 MiB per file).
3. If the project has a `key`, the minisign signature (`signature`) has to be valid with
   that key and use prehash (the one from `minisign` since 0.8; the old one is
   rejected, as in the official launcher). If it has no `key`, a signed
   version is not offered (there is nothing to check it with) and an unsigned one is installed, warning
   that only the hash was checked.
4. A `.hmod` has to carry a `horizon-mod.toml` with the same `id`, `version`
   and `api` as the index.
5. Only then is it moved into place and registered in `content.json` with
   `"source": "horizon"`. If anything fails, nothing is left behind: not the file, nor the
   line, nor the entry.

**Dependencies.** Shard does not install the mods that a mod needs: if a required one is not
in `horizon-mods/` or is turned off, the install or the update warns and names it, because
Horizon leaves out of the game a mod without the ones it needs. The version of the one that
is there is not checked.

**Enable and disable.** A `.hmod` is not renamed: enabling it writes
`mod.<id>:true` in `horizon-mods.txt` and disabling it removes that line (Horizon
leaves every mod without it turned off). The `<id>` is, as in Horizon, the one in its
`horizon-mod.toml` (if it cannot be read, the name without `.hmod`, if it is a valid
id). The other lines (other mods, keys, limits) are left as they are.
Removing it deletes the file and its line (the line stays if another file in
`horizon-mods/` has the same id). `content list` shows the `.hmod` files in
`horizon-mods/` as mods, including the ones Shard did not install (with
`source: "unknown"`); the extension is case-sensitive, as in Horizon.

**Update.** `content updates` offers, for what is installed from the registry, the
newest version that the instance can load (never one older than the
installed one) and `--apply` installs it with the same checks, after the usual
backup. The name of a registry shader carries the version: if the one being
updated was the selected one, the selection moves to the new file.

**Pending.** Revocations are not applied to what is already installed (the official
launcher turns the mod off and explains the reason), a version signed with a
different key than the previous one is not rejected, and the signed envelope `dist/registry.json`
of the official launcher is not verified: trust is https from GitHub plus the SHA-256 and the
author's signature.

```
shard content search <texto> --source horizon [--type mod|shader|resourcepack|datapack]
shard content search <texto> --instance <inst Horizon>     # the default registry
shard content versions <proyecto> --source horizon [--instance <inst>]
shard content install <inst Horizon> <proyecto>... [--version V] [--world W] [--dry-run]
shard content list|enable|disable|remove|updates <inst Horizon> ...
```

In the MCP, `search_content` accepts `source: "modrinth" | "horizon"` and with a
Horizon instance it searches the default registry; `install_content` with a
Horizon instance installs from the registry. JSON format in
[cli-json.md](cli-json.md#horizon-mod-registry).

## UI (Slint)

- **«Nueva instancia»**: «Horizon» is one of the cards of «¿Qué Minecraft quieres
  jugar?». Instead of the list of Minecraft versions it explains what Horizon is, and
  the «Build» field offers «La más reciente» (it downloads it) or the installed builds.
  The parity scenes with Flutter do not show it (`CreateActions::horizon`), because
  the Flutter app has no Horizon.
- **«Contenido»** of a Horizon instance: `.hshader` files count as shaders;
  the switch of a shader chooses the active shader (`pickedShaderPack` in
  `horizon-graphics.txt`; Horizon loads only one) and a note explains it in the
  «Shaders» filter. «Añadir archivo» copies local `.zip` and `.hshader` files (Horizon
  shaders are not on Modrinth). The type comes from the filter or, in
  «Todo», from the extension.
- In «Explorar», a Horizon instance as destination (or the «Horizon» chip) searches the
  Horizon registry: mods, shaders, resource packs and datapacks, without a version
  or loader filter. «Añadir» in «Contenido» opens «Explorar» this way. `.hmod` files do not count
  as «origen desconocido» (they are not on Modrinth or CurseForge). In «Ajustes» the
  memory and the JVM arguments do not appear.
- The «Más opciones» menu does not offer «Cambiar versión»: the build brings the Minecraft
  version, and that dialog only has Java loaders. When there is a newer build, the menu offers
  «Actualizar loader a nightly …», which does what `horizon update` does, with a backup first.
  It only offers a build from a later day than the installed one, and the release list it looks
  at can be 30 minutes old.
- In the core: `content().add_file`, `horizon_shader` / `set_horizon_shader`.
  `shard content enable <inst> shader/<archivo>` does the same in the CLI.
- Screenshots: `cargo test -p shard-ui --test horizon` leaves them in
  `target/horizon-capturas/`.
