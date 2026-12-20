# Horizon parity with Shard

This compares what the official Horizon launcher (horizon-rust) offers with what Shard does
for Horizon instances, so that a Horizon player does not need the official launcher. Checked
on 2026-12-20 against Shard commit `76d0c34`; line numbers refer to that commit. Horizon-side
facts come from Horizon's docs (`docs/launcher-commands.md`, `docs/mod-browser.md`,
`docs/graphics.md`, `docs/shaders.md`, `docs/security.md`, `docs/agent-control.md`) and from
its mod registry index, read on 18 Dec 2026.

| Horizon feature | Shard today | Evidence | Note |
|---|---|---|---|
| List, install and update builds, signature check | Done | `core/src/horizon/mod.rs:173`, `core/src/horizon/release.rs`, `docs/horizon.md:12`, CLI `core/src/bin/shard.rs:694` | Checks `SHA256SUMS(.v2).sig`, then the SHA-256 of the file. |
| Import your own build (unsigned) | Done | `core/src/horizon/mod.rs:315`, `core/src/bin/shard.rs:2495` | Marked as imported and unsigned. The MCP does not run `horizon import` (`core/src/bin/shard/mcp.rs:1447`). |
| Remove builds, keep only the last N (`keep-versions`, default 2) | Not done | `HorizonCmd` has no remove or prune (`core/src/bin/shard.rs:694`) | Builds pile up, about 1 GB each once prepared. |
| Prepare from Shard's own Minecraft files | Done | `core/src/horizon/mod.rs:516`, `docs/horizon.md:16` | Uses Shard's jar and Java 25. |
| Launch with `--session-stdin`, Microsoft owner check | Done | `core/src/horizon/api.rs:255`, `core/src/launch.rs:521` | Microsoft accounts only. |
| Play straight into a server | Done | `core/src/horizon/api.rs:245`, `core/src/bin/shard.rs:925`, `core/src/launch.rs:533` | Passes `--quickPlayMultiplayer` only if the build lists it. |
| Play into a world, `--creative`, `--join`, extra `--arg` | Not done | `ClientArgs` has no such fields (`core/src/horizon/api.rs:208`) | Whether the build's `--launch-api` lists these options: not verified. |
| Play as a chosen account | Done | `core/src/bin/shard.rs:922`, `core/src/launch.rs:521` | Shard's own accounts; Horizon's `account` commands are not wrapped. |
| `--launch-api` `options` | Done | `core/src/horizon/api.rs:163-167` | `client_takes` and `prepare_takes`. |
| `--launch-api` `content` (mod and shader API lines) | Done | `core/src/horizon/api.rs:73-94`, saved in `builds/<tag>.json` (`docs/horizon.md:99`) | Builds without it count as `0.2`. Pack `format`, `modpack.format`, `index.schema` and `native_mod` are not used. |
| Registry client (`index.json`, schema 1, cache, filters) | Done | `core/src/content/horizon.rs:45,168,360,711,774` | A schema above 1 is an error. The cache is in memory, a few minutes. The index URL is a setting. |
| Install `.hmod` (hash, size, minisign, manifest check, `.part` file) | Done | `core/src/content/horizon.rs:581,603,657,867,891` | 64 MiB cap (`:51`); https from a GitHub release asset (`:437`). |
| Enable and disable through `horizon-mods.txt` | Done | `core/src/content/horizon.rs:466,476,539`, `docs/horizon.md:119` | The mod id comes from `horizon-mod.toml`. |
| Update mods from the registry | Done | `core/src/content/horizon.rs:1115`, `content updates --apply` | Horizon's opt-in automatic updates: not done. |
| Revocations hide revoked projects and files | Done | `core/src/content/horizon.rs:188,238,246` | A whole project or one SHA-256. |
| Revocations turn off revoked mods already installed | Not done | `docs/horizon.md:134` | Horizon turns the mod off, shows the reason and blocks enabling it again. |
| An update signed with a different key is rejected | Not done | `docs/horizon.md:134` | |
| Signed `dist/registry.json` envelope | Not done | `docs/horizon.md:134`; Horizon `docs/security.md` | Trust is https from GitHub, the SHA-256 and the author's signature. The envelope's public URL was not confirmed. |
| Only the `registries` capability is offered | Done | `core/src/content/horizon.rs:250` | Same rule as Horizon. |
| Shaders from the registry (`.hshader`, shader packs) | Done | `core/src/content/horizon.rs:11`, `core/src/horizon/graphics.rs:12,21` | The chosen shader is `pickedShaderPack`. Adding a local `.zip` or `.hshader`: `ui/src/inst_content.rs:260`. |
| Shader pack options (`shaderpacks/<pack>.txt`) | Not done | Horizon `docs/shaders.md` | No UI or CLI for them. |
| Resource packs from the registry | Done | `core/src/content/horizon.rs:12` | Go to `resourcepacks/`. |
| Datapacks per world (install, list, on/off) | Done | `core/src/content/horizon.rs:896,945`, `core/src/content/manage.rs:51,82` | Need `--world`. Editing `DataPacks` in `level.dat` the way `worlds datapack-*` does: not verified. |
| Browse the registry in the UI | Done | `ui/src/content.rs:42` (`HORIZON_KINDS`), `ui/src/inst_content.rs` | Mods, shaders, resource packs and datapacks. |
| Registry from the CLI | Done | `core/src/bin/shard.rs:1613,1641`, `docs/horizon.md:143` | `content search/versions/install/list/enable/disable/remove/updates`. |
| Horizon over MCP | Partial | `core/src/bin/shard/mcp.rs:161,848,871`, `core/src/bin/shard/catalog.rs:351-369` | Content search and install, create and launch, engines; `horizon builds/install/create/prepare/update` through `run_command`. No `horizon import`. |
| `.hpack` modpacks | Not done | `core/src/content/horizon.rs:236` refuses `modpack`; Horizon `docs/modpacks.md` | |
| Import `.mrpack`, CurseForge or Prism packs with a coverage report | Partial | `core/src/content/modpack.rs:1` | Shard imports Modrinth and CurseForge packs into Java instances; into Horizon: not verified. |
| Graphics presets, LOD, ray tracing (`horizon-graphics.txt`) | Partial | `core/src/horizon/graphics.rs:8` (only `pickedShaderPack`) | Horizon `docs/graphics.md`. No preset editor. |
| `horizon-extras.txt` (`noAi` and others) | Not done | not referenced in `core/src` or `ui/src` | Matters only if Shard ever bridges to the game's own MCP. |
| Native mods (`native-mod`, Rust toolchain, `--trust-native-code`) | Left out | `core/src/content/horizon.rs:232` | See below. |
| Java mod ports (port pack, `mods check`) | Not done | not in the code | Needs Horizon's `horizon-port-pack`. Not planned. |
| Dedicated `horizon-server` | Not done | not in the code | Horizon `docs/hosting.md`. |
| Instances: copy from other launchers, export, shortcut, group | Partial | Shard's own instances | Export and import exist in Shard; importing Horizon instances from other launchers: not verified. |
| Worlds, screenshots, server list, Java | Done | Shard's own features | Not specific to Horizon; not checked per Horizon instance. |
| Game control and its MCP (`horizon-ctl mcp`, control socket) | Not done | not in the code | Horizon `docs/agent-control.md`. |
| Bug report, share log, data (telemetry) | Left out | | See below. |

## Left out on purpose

- Native mods: they are compiled locally with a pinned Rust toolchain and run with the
  player's permissions, without a sandbox. Shard says so when it refuses one
  (`core/src/content/horizon.rs:232`).
- Horizon's telemetry (`bug-report`, `share-log`, `data *`). Shard keeps its own logs.
- Wrapping `horizon-launcher` or its MCP: Shard talks to the build directly
  (`docs/horizon.md:3`), with no second data folder, account or UI.
- Developer commands: benchmark, `developer-install`, `dist-reset`.

## Next, if wanted (what a player notices first)

1. Play into a world (`--world`, `--creative`) and extra game arguments, after checking which
   options the build lists in `--launch-api`.
2. Turn off installed mods that the registry revokes later, with the reason. Today a revoked
   mod stays on.
3. Remove old builds and keep only the last N.
4. A graphics editor in the instance settings: presets, LOD and ray tracing in
   `horizon-graphics.txt`.
5. `.hpack` modpacks as instances.
6. Reject an update signed with a different key than the installed version.
7. Shader pack options.
8. `horizon-server` as a server type.
9. Verify `dist/registry.json` once its public URL is confirmed.
10. An optional MCP bridge to `horizon-ctl` for running Horizon instances, honoring `noAi`.
