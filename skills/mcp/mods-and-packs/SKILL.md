---
name: mods-and-packs
description: Add, update, turn off or remove mods, resource packs, shaders and Bedrock add-ons in a Shard instance, or install a modpack, with Shard's MCP tools. Use when the user asks for content.
---

# Mods, packs and modpacks

1. Call `instance_details` with `instance`: it gives the edition, the game version, the loader
   and the installed content with each `file`.
2. Search with `search_content`: `query` plus `instance` filters by that instance's version and
   loader (Modrinth for Java, the official registry for Horizon, CurseForge for Bedrock).
   Prefer projects with many `downloads` and a recent `date_modified`.
3. Install with `install_content`: `instance`, `projects` (each a `slug` or `id` from the
   search) and `dry_run: true` first. Show the user the plan (`installed`, `skipped` and
   `warnings` for Java, where dependencies come on their own, and for Horizon, where
   `warnings` names the ones that are missing or disabled; `projects` and
   `warnings` for Bedrock), then call it again with `confirm: true`. Java and Horizon are
   backed up first. A datapack needs `world`, the folder of the world it goes into. For
   Bedrock, `world` turns the packs on in that world. If the `warnings` of a Java install say
   that a mod does not work with another one, the game may not open: tell the user, and offer
   `restore_backup`.
4. A file the user already has: `import_content` with `path` and `confirm: true`. It makes no
   backup.
5. A modpack: `install_modpack` with `source` (a .mrpack or CurseForge zip, by path or https
   URL) and `dry_run: true` first. It always creates a new instance and never touches the
   others. A modpack found with `search_content` cannot be installed by its slug: call
   `run_command` with `content versions` and its `project`, and pass the primary
   `files[].url` of the version you choose as `source`.

## Updates

`check_updates` lists them without changing anything. Warn the user about any `latest.release`
that is `beta` or `alpha`. `update_content` applies all of them: `dry_run: true` first, then
`confirm: true`. It backs up the instance before changing anything; `restore_backup` undoes it.
The libraries that a new version needs and were missing come with it (`dependencies`).
If `warnings` says that the loader is too old for a mod, tell the user: it does not move on its
own (`instance update-loader`, through `run_command`). If it says that a mod does not work with
the version of another one, or needs something that is no longer installed, the game may not open:
tell the user, and offer `restore_backup`.

## A new Minecraft version

`upgrade_instance` moves a Java instance to a newer Minecraft with its modpack and its mods, all or
nothing. Call it with `dry_run: true` and show the user the plan: `items` with `action: "turn_off"`
have no version for it. If there are any, or if `pack.state` is `not_yet`, recommend waiting. If the
user goes on anyway, set `turn_off_missing: true`: those mods stay, turned off, and the next upgrade
turns them on. Then call it with `confirm: true` and `plan`, the `id` of the plan they saw.
`upgrade_changed` means that something is different now: show the new plan. `restore_backup` undoes
it. `update_content` stays on the same Minecraft.

## Turning something off or removing it

- `set_content_enabled` with `file` and `enabled: false` turns an item off without deleting it.
  Prefer it when a mod gets in the way.
- `remove_content` deletes, only when the user asks for that, with `confirm: true`. Java and
  Horizon removals are backed up. Bedrock packs live in the engine's folder, which no backup
  covers, so removing one cannot be undone.

## Common errors

| `error` | What to do |
|---|---|
| `curseforge_key_missing` | Bedrock content and CurseForge modpacks need the user's CurseForge key. Only the user can save it, in Shard. |
| `hash_mismatch` | A download did not match its checksum. Nothing was installed. Retry later. |
| `instance_running` | Close the game first. |
| `offline`, `network` | No connection. |
