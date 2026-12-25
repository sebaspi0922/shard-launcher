# Migration from `~/.local/share/.roxy` (spec, 2026-10-11)

Goal: move the instances and downloaded content from Roxy to the new launcher without losing worlds, mods or settings, without touching the original and without copying any token. It is implemented as `shard import roxy` in milestone 2 and is also offered from the UI (milestone 4).

## 1. Principles

1. **Read-only on `.roxy`.** The importer never writes, moves or deletes anything there. Roxy keeps working as before (if its server comes back) and the migration can be repeated.
2. **No secrets.** `session.json`, `launcher_account.json` (except its `id` to locate the folder, which already matches the name of `accounts/<id>`, so it is not needed either), Roxy's keyring and `latest_launch.log` are not read. The Microsoft account is added again with the launcher's own login.
3. **Simulate first.** `--dry-run` shows what would be copied, how much space it takes and the conflicts, without writing anything.
4. **Idempotent.** If an instance was already imported (`imported_from.original_id` and `folder`), it is skipped unless `--force` is used. One that cannot be read or copied does not leave out the rest: the import goes on and returns the error at the end, and running it again brings only what is missing. With a full disk it stops. An instance comes in with all its backups or not at all: once it is in, a later run skips it. Shared content that cannot be read (up to 10 files; with more, the disk is taken for gone and it stops) and folders that are links are left out with a warning.
5. **One at a time.** An import holds the lock `.import.lock` of the data folder: a second one, from another window or the CLI, fails with `import_running`.

## 2. Source inventory (measured on 2026-10-11)

| Source | Size | Handling |
|---|---|---|
| `game/libraries/` | 81 MB | Hard link file by file (immutable content, same ext4 filesystem). If the link fails (another disk), copy. The SHA-1 is validated on the next launch |
| `game/assets/{indexes,objects}` | 990 MB | Hard link (objects addressed by hash) |
| `game/assets/skins` | — | Ignored (cache) |
| `game/versions/<id>/<id>.jar` | 38 MB | Hard link of the client jar. The JSON does not exist in Roxy: it is downloaded again to `versions/<id>/<id>.json` |
| `game/java/25` | 192 MB | Copy to `java/25` (checked with `java -version`). Optional: if preferred, it is reinstalled from Adoptium, Azul or Corretto with a checksum |
| `game/natives/` | 21 MB | Not migrated: regenerated on the first launch |
| `game/installers/`, `tmp/`, `quickplay/`, `launcher_profiles.json` | — | Not migrated |
| `game/accounts/<id>/instances/<slug>-<epoch>/` | 2.6 GB + 104 MB | See §3 |

Hard links do not duplicate space. If `.roxy` is deleted later, the files still exist in the new launcher.

## 3. Instances

For each folder in `accounts/*/instances/*` with `instance.json` and without `deletedAt`:

1. **New id**: the slug without the epoch (`fabulously-optimized-1785816370` → `fabulously-optimized`); if it already exists, `-2`, `-3`… is added.
2. **`instance.json`**, field by field:

| Roxy | New | Note |
|---|---|---|
| `id` | `imported_from.original_id` | Two folders can share it, if one is a copy made by hand: `imported_from.folder` tells them apart |
| `name` | `name` | |
| `mcVersion`, `loaderType`, `loaderVersion` | `game.{mc, loader, loader_version}` | `loaderType` is the same: vanilla, fabric, quilt, forge, neoforge, labymod, custom |
| `createdAt`, `lastPlayed`, `playtimeSeconds` | `created_at`, `last_played`, `playtime_seconds` | |
| `memoryMb` | `java.memory_mb` | `null` → global value |
| `jvmArgs` (string) | `java.jvm_args` (list) | Split on spaces. Repeated `-Xmx`/`-Xms` are removed because the memory setting sets them |
| `resolutionWidth`, `resolutionHeight` | `window.width`, `window.height` | They are now applied |
| `devMode` | `dev_console` | |
| `backupAutoEnabled`, `backupIntervalHours`, `backupMaxCount` | `backups.*` | |
| `iconPath` | `icon.png` | The file is copied if it exists |
| `deletedAt` | — | Instances in Roxy's trash: only with `--include-trash` |

3. **Game files**: full copy to `instances/<id>/game/` (not a hard link, because the game modifies worlds and configs in place and that would also alter Roxy's copy). These are excluded:
   - `instance.json`, `.modrinth_sources.json` (they are converted);
   - `backups/` (see step 5);
   - `latest_launch.log` (it may contain the token in the command line);
   - `logs/` and `crash-reports/` are copied (useful for Doctor) unless `--skip-logs` is used.
4. **Provenance**: `.modrinth_sources.json` → `content.json`. The `"<type>/<file>"` keys become a list `[{type, file, enabled, source: "modrinth"|"unknown", project_id, version_id?, version_number, sha1, url}]`. The `.disabled` suffix is reflected in `enabled`. Entries without `project_id` (they come from the modpack) are later identified by hash with Modrinth's `POST /v2/version_files` (optional, `--resolve-hashes`).
5. **Backups**: the `backup-<epoch>.zip` files and `.backups.json` go to `backups/<id>/` with a hard link (they are immutable). Warning: Roxy's zips include its `latest_launch.log`, which may contain a Minecraft token in the command line. The hard link does not create a new copy, and those tokens expire after 24 h, so the risk is low. Even so, the backups must not be shared without cleaning them. `.backups.json` is converted to the new format. With `--skip-backups` they are not imported (it saves time if you prefer to start from scratch).
6. **Verification**: number of files and bytes of `game/` against the source (without the exclusions), valid `instance.json` and the test launch in `--dry-run` mode (empty or minimal download plan).

## 4. What is not migrated

- Roxy account, session and tokens. Cloud settings (`/me/settings`): there is no local copy; they are configured again.
- `local_settings.json`: only `closeBehavior` and `allowMultipleInstances` are translated to `settings.json` (they are booleans or enums, not sensitive).
- WebView data (`~/.local/share/com.roxylauncher.app`): it only contains `low-power-mode`; it is ignored.

## 5. After migrating (manual, optional)

1. Check that the two instances start and that the worlds are there.
2. Delete the 3 Roxy entries from the keyring in Seahorse and revoke the Roxy app in the Microsoft account.
3. Keep `.roxy` for a while as a backup; delete it when it is no longer needed. Hard links guarantee that nothing is lost on the new side.

## 6. Tests

- A fake tree that imitates `.roxy` (without a real `session.json`) in `tests/fixtures/roxy/`, with: a normal instance, one in the trash, one with null `jvmArgs`, `.modrinth_sources.json` with `.disabled` entries and without `project_id`, and a backup.
- Check: dry-run writes nothing; a second run is idempotent; `session.json` and `latest_launch.log` are never opened (the test creates them with sentinel content and verifies that it does not appear in any output or destination file).
