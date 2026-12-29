# CLI in `--json` mode

Contract for the output of `shard … --json`, for scripts and agents. What is
not listed here (the shape of each result) is the serialization of the core
types and can gain new fields; fields are not removed or renamed without
notice.

## Output

- **stdout** carries a single JSON document: the result or the error.
- **stderr** carries the download progress (only without `--json`) and the
  `tracing` log (`-v`, `RUST_LOG`). You do not need to parse it, with two
  exceptions. One: `account login` writes the code to enter there, on one line
  (`{"verification_uri": "…", "user_code": "…"}`), as soon as it has it,
  because stdout is not written until the login ends. The other is the task
  notices (`notice`, see "Task notices").
- The result is an object or a list, depending on the command.
- Each instance returned by `instance list|show|create` and `horizon create`
  carries `"edition": "java" | "bedrock" | "horizon"` (derived from
  `game.loader`; it is not in `instance.json`). `instance list --edition <e>`
  filters by it.

### `launch`

`launch` without `--detach` waits for the game to close and returns
`{"code", "seconds_played"}`. If the CLI stops waiting because of Ctrl+C, it
returns the game's record (the same as `--detach`: `game_id`, `instance_id`,
`pid`, `started_at`) and exits with 0; the game stays open.

`launch [<inst>] --edition java|bedrock|horizon`: without an instance it opens
the most recently played one of that edition (`last_played`; if none was
played, the most recently created). With none, `instance_not_found` (3) with
«No <edition> instances. Create one with `shard instance create <name>
--edition <edition>`.»; for Java the command also carries the version:
`shard instance create <name> --edition java --mc <version>`. With an instance
and an edition that is not its own, `invalid_input`. With a Bedrock instance,
`--server` and `--account` are `invalid_input` too: neither reaches the game.

With BedrockOnLinux, when the game's first lines say it starts signed out of
Xbox Live, `launch` in text mode adds one line to stderr: `note:
BedrockOnLinux is signed out of Xbox Live, … Sign in with: shard bedrock
login`. With `--json` nothing changes; `engines status` carries the state
(`sign_in_needed`).

## Errors

```json
{"error": "ambiguous_instance", "exit_code": 4,
 "message": "'mi pack' is ambiguous: it could be mi-pack-2, mi-pack; use the id",
 "detail": "'mi pack' is ambiguous: it could be mi-pack-2, mi-pack; use the id",
 "candidates": ["mi-pack-2", "mi-pack"]}
```

```json
{"error": "network", "cause": "no_ca_certs", "exit_code": 5,
 "message": "could not load the system certificates, so HTTPS is unavailable: install the ca-certificates package (or point SSL_CERT_FILE at a certificate file)",
 "detail": "builder error: unexpected error: No CA certificates were loaded from the system"}
```

- `error` is stable (`lcore::Error::kind`); decide with it, not with
  `message`.
- `message` and `detail` are in English (a machine reads them; the UI
  translates by `error` and `cause`). Their wording changes without notice.
- `cause` refines `error` when the reason is recognized (table below); if it
  is not recognized, it does not appear. It is also stable.
- `detail` is the full technical string (with what the network library said,
  in English). It is useful for reports, not for decisions. In text mode it
  appears with `-v` as a line `detail: …` after `error: …`.
- `candidates` only appears in `ambiguous_instance`.
- `existing` only appears in `instance_id_case_conflict`: the name that is
  already in `instances/` (almost always a folder, with or without an
  instance) and differs only in letter case from the id that was going to be
  created.
- `backup` appears if the command made a backup and failed afterwards
  (`content updates --apply`, `doctor --fix` of `install_dependency` or
  `update_mod`): it is what `shard backup restore` needs.
- `warnings` appears if there were warnings before the error.
- Usage errors in the arguments are printed by `clap` as text, not as JSON
  (code 2).

### Causes

| `error` | `cause` | What happened |
|---|---|---|
| `network` | `no_ca_certs` | no system root certificate was loaded: there is no HTTPS (on Linux, `ca-certificates` is missing) |
| `network` | `tls_cert_time` | the server certificate is expired or not yet valid: usually the system clock |
| `network` | `tls_cert_untrusted` | the server certificate is not trusted (a proxy or antivirus that inspects HTTPS) |
| `network` | `tls` | another failure of the secure connection |
| `network` | `dns` | the server was not found |
| `network` | `timeout` | the server took too long |
| `network` | `connect` | the connection failed (refused, network or host unreachable) |
| `network` | `interrupted` | the response was cut off halfway, or the Forge/NeoForge installer lost the connection |
| `http_status` | `server_error` | 5xx |
| `http_status` | `rate_limited` | 429, or 403 from GitHub's API |
| `http_status` | `forbidden` | 401, or 403 from any other server |
| `http_status` | `not_found` | 404 or 410 |
| `io` | `disk_full` | no space left on the disk |
| `io` | `quota` | the user's disk quota ran out |
| `io` | `file_too_large` | the file is too large for the file system (FAT32…) |
| `io` | `permission_denied` | no permission to read or write the path |
| `io` | `read_only` | the path is on a read-only disk |
| `io` | `not_found` | the file or folder does not exist |
| `invalid_input` | `already_exists` | the offline account, content file or datapack that is added, updated, enabled or disabled would take the name of another one |

TLS and certificate errors are not retried: repeating does not fix them.

## Exit codes

| Code | Class | `error` |
|---|---|---|
| 0 | ok | — |
| 1 | internal or disk failure | `io`, `json`, `update_rejected`, `horizon_prepare_failed` |
| 2 | usage or invalid input | `invalid_input`, `invalid_path`, `invite_damaged`, `invite_not_e4mc`, `clap` errors |
| 3 | does not exist | `instance_not_found`, `account_not_found`, `version_not_found`, `server_not_found` |
| 4 | ambiguous | `ambiguous_instance` |
| 5 | network or download | `network`, `http_status`, `offline`, `hash_mismatch`, `java_download_failed`, `signature_invalid`, `invite_unreachable` |
| 6 | account or credentials | `auth` errors (also `microsoft_required`), `curseforge_key_missing`, `secrets` |
| 7 | requirement or state | `java_required`, `game_already_running`, `instance_running`, `horizon_incompatible`, `instance_id_case_conflict`, `import_running`, `upgrade_changed`, `lan_unsupported`, `invite_world_closed`, `invite_unknown_version`, `consent_required`, `server_running`, `server_not_running` |

### `--offline`

With `--offline` the core opens no connection. What would need the network
fails with `error: "offline"` and code 5, without `cause` and with the URL in
`message` (`offline` is not `network`: there was no network failure, the
caller asked not to use it). What does not need it keeps working. When what is
not done is running a program and not a request (`horizon-prepare
--prepare`), `message` names that program instead of a URL.

It covers Shard, not the game it launches: Minecraft, its mods, `--server` and
authlib-injector can still open connections.

With Microsoft accounts, the network errors of the login and of the token
refresh (SISU) used to come out as `network` and now come out as `offline`;
calls to the Minecraft services are no longer made with `--offline`. The exit
code is the same (5): a script that looks at `exit_code` does not notice the
change, but one that decides by `error` or by `cause` has to accept
`offline`.

- `account login`: `offline`.
- `bedrock login`: `offline`; BedrockOnLinux is not run.
- `account refresh`, `account profile`, `skin set-url|upload|reset` and
  `cape use|hide` with a Microsoft account: `offline`, whether or not the
  token has expired.
- `launch` with a Microsoft account: it goes on if the saved session has a
  valid Minecraft token and the profile; `offline` if the token expired (after
  about 24 h) or something of that is missing, because renewing it needs the
  network.
- `launch` of a Forge or NeoForge instance whose loader is not installed:
  `offline`. The official installer is not run, because it downloads
  libraries on its own.
- `horizon prepare <inst>` with the build up to date: it succeeds, without an
  account. If it is not up to date, the account is checked before the network:
  without a Microsoft account it gives `microsoft_required` (6), also with
  `--dry-run`. With one, `--dry-run` succeeds and, without `--dry-run`, it is
  `offline`: `horizon-prepare --prepare` is not run. Before that, the
  Minecraft version is installed and the build's Java is looked up: if that
  Java is missing, the error is `java_required` (7) and not `offline`.
- `launch` of a Horizon instance whose build is not prepared: `offline`, for
  the same reason (the launch prepares it before starting), or `java_required`
  (7) if the build's Java is missing. With the build up to date it goes on.
  `horizon-prepare --check` and `--launch-api` do run with `--offline`: they
  count as local modes of the build.

Without accounts involved, `java install` and `update` always give `offline`.
`version install`, `content install|updates|identify`, `modpack install` and
`horizon install|create` give `offline` when they have to download something:
a version or a loader that is not installed, mods to look up or identify, a
modpack by URL or with files to download, a Horizon build that is not
installed (or `latest`, which queries the releases). If there is nothing to
download (the version is already on disk, an instance without mods, a local
`.mrpack` without files, a build already installed with its tag) they
succeed. `version list`, `loader versions` and `content search|versions` read
a cache on disk and, without a network, use the copy even if it is old: they
give `offline` only if there is no copy (with `--source horizon` there is no
copy on disk: without a network, `offline`). `content search --source
curseforge` (or `--edition bedrock`) without a saved key does not reach the
network: it fails earlier with `curseforge_key_missing` or `secrets` (6).
`servers ping` with `--offline` is `invalid_input` (2).

In the AppImage (`Shard.AppImage --cli …` or the `shard` link), if the
system's glibc is older than the one the binaries need, the AppRun does not
start the CLI: it says so on stderr, writes no JSON and exits with 127, like
the loader.

An instance is looked up by exact id, by name (case-insensitive) or by id
prefix. If the name or the prefix matches several, it is `ambiguous_instance`
(4): repeat with one of the `candidates`.
One whose `instance.json` cannot be read counts too: another instance is never
taken for it.

An instance's id is the name of its folder in `instances/`. Creating or
importing one whose id differs only in letter case from a folder that already
exists (`survival` and `Survival`) fails with `instance_id_case_conflict` (7):
on Windows and macOS they would be the same folder. When importing
`.minecraft` (also with `--dry-run`) nothing is imported; from Roxy, Prism,
ATLauncher, CurseForge or Modrinth App, only that one is left out. If two like that are already on disk (copied by hand),
`instance list` lists them and warns in `warnings`.

An instance whose `instance.json` cannot be read (cut by a full disk, edited by
hand) is not in `instance list`; `warnings` says which file and why.

## Warnings

What does not prevent finishing (a version that could not be checked, a file
without a hash, a log that does not exist) goes in `warnings`, a list of
strings:

- If the result is an object, the warnings are added to its `warnings` field
  (next to those it already carries, as in `content install` or `modpack
  install`). If the CLI has no warnings, the field stays as the core gives it.
- If the result is a list (`instance list`, `content list`…), the list does
  not change shape and the warnings go to stderr as a line
  `{"warnings": [...]}`.

A `settings.json` with invalid JSON does not stop the commands: they work with
the default settings and `warnings` says so. Shard does not write over that
file, so `settings set` fails with `json` (1) until the person fixes or deletes
it. The tools of `shard mcp` say it in a block of their own,
`{"warnings": [...]}`; if the file is damaged while the server is open, it keeps
the settings it had.

`import roxy|prism|atlauncher|curseforge|modrinth-app` brings what it can and then fails with the first error if
something did not come in. With `--json`, the `warnings` of the error say what
was left out and why, and which instances did come in (`imported: …`).
`backup run-scheduler` does the same when a backup fails: the `warnings` say how
each instance went. They also name an instance that cannot be read, and if the
folder of the instances cannot be read, the command fails.
Only one import at a time works in a data folder: the second one fails with
`import_running` (7).

`import prism`, `import atlauncher` and `import curseforge` do not follow a link in the folder of the
instances, and do not take a folder there whose name is not valid text or looks
like one of the launcher's own (`.tmp`, `_LAUNCHER_TEMP`). When an instance is
behind one of those, or the link is broken, that instance is not imported and
`warnings` says so, also with `--dry-run`.

`import curseforge` and `import modrinth-app` answer with the same document as
`import prism`: `instances` (`source_dir`, `folder`, `name`, `new_id`, `game`, `files`,
`bytes`, `skipped_reason`, `skipped_notice`), `imported`, `copied_files` and `warnings`.
Without a path they look for the app on this machine, also in the folder the person moved
the instances to. These are the kinds only they use:

| Kind | Meaning | Where |
|---|---|---|
| `instance_not_finished` | The app had not finished installing it. | `skipped_notice` |
| `instance_quarantined` | Modrinth App blocked it for being unsafe. | `skipped_notice` |
| `instance_folder_missing` | Modrinth App lists it, but its folder is gone. | `skipped_notice` |
| `curseforge_no_instance_json` | A folder with no `minecraftinstance.json`. | `warnings` |
| `modrinth_app_unlisted` | A folder with worlds or mods that Modrinth App does not list. | `warnings` |
| `launch_commands_left_out` | It has environment variables or launch commands, which are not brought. | `warnings` |

A damaged `app.db`, or one from a version Shard does not know, fails with `io` (1) and
nothing is imported. The accounts in that database are not read. `import curseforge` does
not need the CurseForge key.

The warnings of importing (`import roxy|dot-minecraft|prism|atlauncher|curseforge|modrinth-app`) and of
installing a modpack (`modpack install`, also with `--dry-run`) also carry a
stable kind, so an interface can show them in its own language. Next to
`warnings` (which stays the list of strings, in English) comes
`warning_details`, with one object per warning and in the same order:

```json
"warnings": ["shaderpacks does not exist; skipped"],
"warning_details": [
  {"kind": "section_missing", "params": {"section": "shaderpacks"},
   "message": "shaderpacks does not exist; skipped"}
]
```

`kind` and the names of `params` are stable; `message` is the text from
`warnings`. `warning_details` lists only the core's warnings: those the CLI
itself adds (`out.warn`) appear only in `warnings`, so that list can be
longer. In the Roxy plan, each skipped instance carries `skipped_notice`
(`kind`, `params`, `message`) next to `skipped_reason`; in `world list`, a
world whose `level.dat` cannot be read carries `error_notice` next to
`error`.

## Progress events

The core's events (the ones the CLI draws as progress on stderr and the ones
the interfaces receive) are serialized as objects with `type` in `snake_case`.
For example, `progress`:

```json
{"type": "progress", "task_id": 7, "owner": "survival-amigos", "stage": "assets",
 "done": 1834, "total": 3920, "unit": "files"}
```

- `owner` is the id of the instance the task belongs to, to split the
  progress when two launches or two backups run at once. Today the ones from
  preparing a launch (`libraries`, `assets` and `java`) and from backups
  (`backup` and `restore`) carry it; not those of Horizon or of other tasks
  such as content. It is optional: if the task is not tied to an instance or
  it is not known, the field is not present. A reader that does not know it
  ignores it: the rest of the object does not change.
- `unit` is `files`, `bytes` or `permille` (0 to 1000).

## Task notices

A download that could not be verified (today, a library whose Maven answers
404 to its `.sha1` and whose version JSON has no hash either) does not prevent
finishing, but the CLI always says so, with `--json` or without it, on
**stderr**, as it happens:

- Without `--json`, a line of text: `warning: <url>: Maven does not publish its SHA-1; could not verify`.
- With `--json`, the core event on one line (stdout still carries only the
  result):

```json
{"type":"notice","task_id":4,"stage":"libraries","kind":"unverified_download","target":"https://maven.ejemplo/org/q/lib/1/lib-1.jar"}
```

- `type` is always `notice`; `task_id` and `stage` are those of the download
  task that caused it (the same as in its progress events); `kind` says what
  it warns about (today only `unverified_download`: it was downloaded without
  checking) and `target` is the URL downloaded. `kind` can gain new values.
- It is one JSON line per notice, in the order they happen, mixed with the
  lines of the `tracing` log (which are not JSON): whoever reads them must
  ignore the ones that do not start with `{`.

The Forge/NeoForge installer is different: since it runs with Java, its
`.sha1` is mandatory. If Maven gives 404 to its `.sha1` but the jar exists,
the command fails with `invalid_input` (exit 2) and the installer is never
run; if the jar does not exist either, the version does not exist
(`version_not_found`, exit 3). Any other answer to the `.sha1` (403, 5xx) or a
network failure gives the usual network error (`http_status` or `network`,
exit 5).

## `--dry-run`

Commands that change content accept `--dry-run`: they do the same resolution
and validation, and return what they would do with `"dry_run": true`, without
downloading or writing anything (except API caches and, in `modpack install`
with a URL, the pack itself).

### `content install <inst> <project>... [--dry-run]`

Several projects in one command: all or nothing. What is already installed is
skipped (`skipped`), so repeating the command changes nothing. `--version`
only works with one project. A required dependency that could not be installed
(no version for this Minecraft, no longer on the site), or that is there but
disabled, does not stop the rest: `warnings` says so. A disabled one stays that
way: `content enable` turns it on. Neither does one that is there but is for
another Minecraft or loader, or is not the version that the new mod asks for: it
stays too, and `warnings` says it. The same goes for the loader, if a mod asks for
a newer build than the one the instance has: it does not move on its own
(`instance update-loader` moves it). And if one of the new mods and another one do
not accept each other's version, `warnings` says which: they stay, and the game may
not open. `--dry-run` does not look at these last three.

A datapack needs `--world`. A Modrinth project can be both a mod and a datapack:
with `--world` its datapack is installed (skipped if the mod is there), and
without it, the mod. With `--version`, what that version is. A datapack is always
the `.zip` of its version: one that only has a `.jar` is passed over, also by the
updates, and is an error with `--version`. A datapack that is
only in another world is not skipped: it is installed in the one asked for. On
CurseForge the mod and the datapack are two projects that can share a slug, and
`--world` chooses the datapack too.

```json
{
  "instance_id": "mi-pack",
  "dry_run": true,
  "installed": [
    {"kind": "mod", "project_id": "AANobbMI", "project_name": "Sodium",
     "version_id": "SMxNOGZ6", "version_number": "mc1.21.1-0.8.13-fabric",
     "file": "sodium-fabric-0.8.13+mc1.21.1.jar",
     "dependency": false, "already_present": false}
  ],
  "skipped": [
    {"project_id": "P7dR8mSH", "project_name": "Fabric API",
     "reason": "already installed; to change version use the updates"}
  ],
  "warnings": []
}
```

### `content updates <inst> --apply [--dry-run]`

Without `--apply` it returns the list of updates (`[UpdateAvailable]`). With
`--apply` it first makes a backup of the instance (label «antes de actualizar
contenido», "before updating content") and then applies all of them; if there
is nothing to update there is no backup. If the backup cannot be made (for
example, with the game open), nothing changes. If the game is opened later, it
stops before the next one with `instance_running` (7). With `--dry-run` it only lists.
The required dependencies that a new version needs and are missing are
installed before it, unless the file is disabled, a resource pack or a shader
(those work without the mods that their page lists); `dependencies` lists them
(with the shape of `installed` above) and `warnings` says which could not be
installed, are disabled or do not fit, if a new version asks for a newer loader
than the instance has, and which mods no longer accept the version of another
one, or need something that it no longer has (it is not undone). `--dry-run`
does not look for any of this.
A file is not in the list if its new version is already next to it and only one
of the two is enabled: the other one is a copy kept to go back. Neither is a
disabled file if the update of an enabled one is the same file.
If a shader or resource pack in use changes its file name, the game's settings
(`config/iris.properties`, `config/oculus.properties`, `optionsshaders.txt`,
`options.txt`) follow it. So do the options of a shader, in use or not
(`shaderpacks/<file>.txt`), unless the new name already has its own; if they
cannot be renamed, `warnings` says so and they stay where they were.

```json
{
  "instance_id": "mi-pack",
  "dry_run": false,
  "backup": {"id": "backup-1796386251", "created_at": 1796386252,
             "size_bytes": 3821726, "pinned": false,
             "label": "antes de actualizar contenido", "automatic": false},
  "updates": [{"kind": "mod", "file": "sodium-fabric-0.8.13+mc1.21.1.jar", "...": "..."}],
  "applied": [
    {"kind": "mod", "file": "sodium-fabric-0.8.14-beta.3+mc1.21.1.jar",
     "from_version": "mc1.21.1-0.8.13-fabric",
     "to_version": "mc1.21.1-0.8.14-beta.3-fabric"}
  ],
  "dependencies": [],
  "warnings": []
}
```

To go back: `shard backup restore <inst> <backup.id>`. If an update fails after
the backup, the error JSON carries it in `backup`.

It stops the same way if the game opens halfway (`instance_running`: the updates
that are left are not applied) or if a file is removed or turned on or off during
its download (`invalid_input`: it stays as it was left).

A resource pack that is chosen in the game stays chosen.

### `content enable|disable <inst> <file>`

It renames the file (`<f>` and `<f>.disabled`) and returns the content, with
no more fields. It makes no backup and does not require the game to be closed:
it is a reversible rename with no data loss, and it is the most frequent
action; a full backup (with worlds, several GB) for each change would fill the
disk. It is the exception to "backup before touching `mods/`": updating and
the doctor's fixes do make one. To undo, use the opposite command.

### `modpack install <file|url> [--name N] [--dry-run]`

The files that a CurseForge pack marks with `"required": false` (its author had them
turned off) are downloaded and installed turned off, as `<file>.disabled`:
`content enable` turns them on.

With `--dry-run` it reads and validates the pack (and, on CurseForge, resolves
its files) without creating the instance:

```json
{
  "dry_run": true,
  "format": "modrinth",
  "name": "Fabulously Optimized",
  "game": {"mc": "1.21.1", "loader": "fabric", "loader_version": "0.19.3"},
  "files_total": 50,
  "files": ["mods/BetterGrassify-1.8.6+fabric.1.21.1.jar", "..."],
  "warnings": []
}
```

The pack that a `--dry-run` downloads from a URL is kept for the next command
with the same URL, for 24 hours. If its server says which version it sent
(`ETag` or `Last-Modified`), Shard first asks whether it is still the current one
and, if not, downloads the new one.

The instance is listed only when it is complete; an install that is cut leaves
none.

## Other commands meant for agents

### `logs <inst> [--tail N] [--crash]`

The end of `latest.log` (200 lines by default; `--tail 0` = all, up to
4 MiB) or, with `--crash`, the most recent crash report. A missing file is not
an error: `path` is `null` and there is a warning. `latest.log` is Shard's copy
of what the game writes, or the game's own if the game went on after Shard
closed; `path` says which. The session tokens the game writes to its log
(Minecraft 1.7 prints `Session ID is token:…`; also `--accessToken …`,
`accessToken: …` and Microsoft JWTs) come out as `***`.

```json
{
  "instance_id": "mi-pack",
  "source": "latest",
  "path": "/home/…/instances/mi-pack/game/logs/latest.log",
  "lines": ["[12:00:01] [main/INFO]: …"],
  "truncated": true
}
```

### `instance create <name> [--edition java|bedrock|horizon] ...`

`--edition` is `java` if not given. Each edition takes its own flags and
rejects those of the others with `invalid_input`:

- `java`: `--mc` (required), `--loader`, `--loader-version`. `--loader bedrock` or
  `--loader horizon` together with `--edition java` gives `invalid_input` and points to `--edition`.
- `bedrock`: `--engine <engine>` and `--build`. Without `--engine`, the
  system's engine: Windows `windows_store`, Linux `bedrock_on_linux`, macOS
  `blockintosh`. `--bedrock <engine>` is the alias of `--edition bedrock
  --engine <engine>`.
- `horizon`: `--build latest` (or a tag; `latest` by default) and `--dry-run`.
  Same as `horizon create`, with the same output.

For Java, it checks the version against Mojang's manifest (cached): if it does
not exist, `version_not_found` (3). Without a network or a cache it creates
the instance anyway with a warning. With `--offline` and the manifest from the
cache, a version later than the last one it knows is also created with a
warning (the manifest may be old).

The loader has to be compatible with the Minecraft version, otherwise
`invalid_input` comes out and nothing is saved: vanilla takes no
`--loader-version` and a NeoForge build belongs to its Minecraft (`21.1.x` is
for 1.21.1). Forge is checked against the list of versions: the cached one
and, if the version is not there or there is no list, with a network it asks
for it before rejecting (without a network, or if the list does not arrive,
nothing is rejected). With
`instance set mc` to another version on Fabric, Quilt, Forge or NeoForge the
loader version is dropped (it becomes "the latest", as with the app's version
change; `instance set loader` also drops it). Pin one again with `instance set
loader-version`. Like `instance create`, it checks that the version exists
(`version_not_found`). A relative path in `instance set java-path` is taken from
the current folder. If the path is inside a `java/<version>/` folder, as Shard's
own Java is, and it is no longer there, `launch` finds or downloads that
version. If that version is older than the one the Minecraft asks for, `launch`
uses the one the Minecraft asks for, and the saved path does not change. The app's
version change to a Minecraft that asks for an older Java forgets such a path;
`instance set mc` keeps it. `instance set
loader horizon` is rejected (the build fixes the version): use `horizon
create`. On a Horizon instance, `instance set loader-version <tag>` puts it on
another installed build and on the Minecraft of that build; if that Minecraft is
another one, it makes a backup first, and with the game open it fails with
`instance_running` (7). On a Bedrock instance `instance set loader` is always
`invalid_input`.

`game.loader_version` as `null` means "the latest" only until the first
launch: Fabric, Quilt, Forge and NeoForge store there the version that launch
resolved and use it from then on (an older `instance.json`, without the field,
is pinned the same way the next time it is launched). If the Forge file that
says which build is the stable one does not arrive, that launch uses and stores
the newest build. A new stable version
does not arrive on its own: it arrives with `instance update-loader`.

### `instance update-loader <inst> [--dry-run]`

Moves the instance's loader to its latest stable for the same Minecraft
version. Like a version change, it first checks that it is compatible
(`invalid_input` if not) and makes a backup before saving (`backup`, only if
something changes); with the game open it fails with `instance_running` (7)
without touching anything. If the version or loader of the instance changes
while the backup is made, that change stays and it fails with `invalid_input`.
If it is already on it, or on a newer one chosen by hand, `updated` is
`false`. `from` is `null` if the instance had not been launched yet. If the
Forge file that says which build is the stable one does not arrive, it gives that
error (`offline`, `network`…) and changes nothing. Vanilla,
Horizon (use `horizon update`) and imported versions taken as they are give
`invalid_input`.

```json
{"instance_id": "mi-pack", "dry_run": false, "from": "0.16.10", "to": "0.17.0",
 "updated": true, "backup": {"id": "…", "label": "antes de actualizar el loader desde 0.16.10", "...": "..."}}
```

### `instance upgrade <inst> [--mc V] [--dry-run] [--turn-off-missing] [--plan <id>]`

Moves an instance with Fabric, Quilt, Forge or NeoForge to a newer Minecraft together
with its modpack, its mods, its resource packs and its shaders. By default it goes to the
newest stable Minecraft that its loader has; an older one than the current gives
`invalid_input`. If the instance is already there, it brings what was left behind: a
newer version of the pack, or of a mod that an earlier upgrade turned off.

`--dry-run` returns the plan and does not change the instance. It downloads the new mods
to a cache, to read what each one asks for.

```json
{"id": "5d0c…", "instance_id": "mi-pack",
 "from": {"mc": "1.21.4", "loader": "fabric", "loader_version": "0.16.10"},
 "to": {"mc": "1.21.8", "loader": "fabric", "loader_version": "0.17.2"},
 "pack": {"name": "Fabulously Optimized", "source": "modrinth", "from_version": "7.1.2",
          "to_version": "10.0.0", "state": "ready", "detected": false, "newest_mc": null},
 "items": [
   {"kind": "mod", "file": "one.jar", "name": "One", "from_pack": false, "action": "turn_off",
    "enabled": false, "from_version": "1.0", "to_version": null, "new_file": null,
    "reason": {"kind": "no_version"}},
   {"kind": "mod", "file": "sodium.jar", "name": "Sodium", "from_pack": true, "action": "update",
    "enabled": true, "from_version": "0.6.9", "to_version": "0.7.0", "new_file": "sodium-0.7.0.jar",
    "reason": null}],
 "settings": {"updated": 3, "added": 1, "removed": 0, "kept": ["config/sodium-options.json"]},
 "warnings": [], "warning_details": []}
```

- `pack` is `null` if the instance is not known to come from a modpack; then everything in
  it counts as the person's (`from_pack: false`). Shard writes down the pack when it installs
  it. For an older instance it looks for one with a similar name on Modrinth, and accepts it only if
  most of its files are the installed ones (`detected: true`).
- `pack.state`: `ready` (it has a version for the new Minecraft), `current` (the installed one
  is already the one), `not_yet` (it has none: its mods are updated one by one; `newest_mc` is the
  newest Minecraft that it does have) or `unknown` (its page was not found; like `not_yet`).
- `action`: `update`, `add`, `remove`, `keep` or `turn_off`. `turn_off` is a mod that has no
  version, or that would not let the game open; it comes first and `reason` says why: `no_version`,
  `only_beta`, `other_minecraft` (`asks`), `undeclared_minecraft`, `other_loader`,
  `loader_too_old`, `needs` (`name`) or `clash` (`name`). `add` and `remove` carry
  `dependency_of` (`name`), `in_pack` (`name`) or `not_in_pack`. What the person turned off stays
  off, and what they removed from the pack does not come back. Resource packs and shaders without a
  version stay as they are. Datapacks are not touched.
- `settings` counts the other files of the pack. The ones that the person changed stay
  (`kept`, if the pack changed them too). Worlds, screenshots, `options.txt` and
  `servers.dat` are never removed.

Without `--dry-run` it makes the plan and applies it. If something has `turn_off`, it gives
`invalid_input` and changes nothing, unless `--turn-off-missing` goes on without them: they stay
in `mods/`, turned off, and the next upgrade turns them on when they have a version. With `--plan` it
only applies the plan with that `id`; if it would be another one now, it gives
`upgrade_changed` (7).

Everything is downloaded and its hash checked first; then comes the backup, and only then do the files
change place, all or none. If anything fails, or if Shard is closed halfway, the instance stays as it
was (what was left halfway is put back the next time). With the game open it gives
`instance_running` (7). It returns the plan plus `backup`; `backup restore` undoes it. With nothing to
do it returns only the plan. If `mods/` or `game/` is a link to another folder it gives
`invalid_input`.

### `instance stop <inst>`

Closes the running game of the instance, including one opened by another Shard
process (the app, `launch --detach`, another CLI). It asks the game to save and
close (SIGTERM to its process group; on Windows it closes its window) and waits,
so it can take a minute. If the game is still open after 60 s it is force-closed
and what it had not saved is lost; `.last_launch.json` then keeps `froze: true` in
`ending`, and the doctor says that the game was not responding
(`closed_while_frozen`). The game is marked as closed by Shard
(`stop_requested` in `.last_launch.json`) so that whoever watches it does not
report it as a failure and it gets no second SIGTERM. It only closes a process that
is the game of that instance (its command line carries the game folder; the pid
could have been reused). With no game that Shard can see it does nothing: `stopped`
is `false`, with a warning. That is always the case with Bedrock in the CLI: only
the Shard process that opened a BedrockOnLinux game (the app, an MCP server) can
stop it, and the other engines give no pid. See
[bedrock.md](bedrock.md#stopping-the-game). If the game is still open at the end it
fails with `instance_running` (7), and while a bisection is testing the instance with
`invalid_input` (2): cancel the bisection where it runs.

```json
{"instance_id": "mi-pack", "stopped": true, "pid": 12345}
```

### `instance duplicate <inst> [--name N]`

Copies the instance into a new one with its own id: `game/` (worlds, mods,
config), `content.json`, the record of its modpack (`upgrade.json`) and the settings. It does not copy its backups, the
record of its game, Doctor's undo, a half-done bisection or symbolic links (as
when importing), and the play time starts from zero. The default name is
«<name> (copia)» (in the code it is Spanish, "<name> (copy)"); the id comes from the name as on create (`-2`,
`-3`… if taken), so it never overwrites another instance. With the game open, or
that of another instance that plays these worlds by a link,
`instance_running` (7); a backup or a restore of the instance that is under way is
waited for. On Bedrock only the record is copied: the packs and
worlds are in the engine's folder, which they share. It returns the new
instance, like `instance show`.

### `world delete <inst> <world> --yes`

Deletes the world for good: it does not go through the trash. With the game open,
`instance_running` (7); a backup or a restore of the instance that is under way is waited for,
so no backup is left with half of the world.

### `lan setup|status|link|off <inst>`, `lan join <code>`

Play with friends over e4mc (`docs/jugar-con-amigos.md`): e4mc publishes a world opened
to LAN through a relay, and friends join with the domain it prints in the log. If the
friend also has the mod (6.0 or newer on both sides), the connection can be direct and
each player could see the other's IP address.

- `lan setup <inst> [--switch-to-fabric] [--dry-run]` installs or re-enables e4mc with
  the build for the instance's loader (Fabric, Quilt, Forge or NeoForge) and Minecraft
  version, plus Fabric API where e4mc needs it and it is missing or off, and removes an
  e4mc build that no longer fits. On a ready instance it changes nothing
  (`changed: false`). An e4mc that did not come from Modrinth, such as one added by hand,
  is disabled, not deleted, so that the game does not load two. A Vanilla instance fails
  with `invalid_input` unless `--switch-to-fabric`, which moves it to Fabric after a
  backup. No build for that loader and version: `lan_unsupported` (7). It needs Modrinth:
  offline, `offline`. If the new files cannot be installed, the old ones stay.
- `lan status <inst>`: whether e4mc is in `mods/` (`installed`) and would work
  (`enabled`). `compatible` says whether Modrinth lists the active build for the
  instance's loader and Minecraft version; with `false`, `enabled` is `false` too. It is
  `null` when it is not known: offline, a build Modrinth does not have, or e4mc not active.
  With `true`, `enabled` is `false` when Fabric API, which e4mc needs, is missing, off or
  for another version; `lan setup` fixes it. Of an e4mc added by hand, `enabled` is what its
  jar says: `false` if it is for another loader or Minecraft version, or lacks a mod it needs.
- `lan link <inst> [--wait S]` reads the domain from the log of the running game. With
  the game closed, before the world is opened to LAN or after e4mc stops publishing,
  `domain` is `null`. `--wait` keeps checking for up to S seconds while the game runs.
  `invite` is what the friend passes to `lan join` or pastes in Shard: the domain and, only
  if the world has mods that add blocks or items, the loader and the ids of those mods
  (`quiet-otter.cl.e4mc.link neoforge create`, at most 12 and then how many more, `+3`). It is `null` whenever `domain` is.
- `lan off <inst>` disables every copy of e4mc in `mods/` (`.disabled`) without deleting it
  and returns the same as `lan status`. An open game keeps e4mc and its link until it is
  closed.
- `lan join <code> [--prepare] [--anyway] [--dry-run]` joins the world of a friend's code. It
  asks the world for its version, chooses the instance that fits and opens the game there,
  detached. Without an instance for that world it opens nothing, unless `--prepare`, which
  creates one with that version and loader. With mods missing or without a Microsoft account
  (the world checks with Mojang that the player bought the game) it opens nothing either,
  unless `--anyway`. No mod is ever installed. Only e4mc addresses are accepted.

  Returns `{address, mc, loader, instance, missing_mods, unnamed_mods, account, dry_run,
  ready, game}`: `instance` is `{id, name}` or `null`, `unnamed_mods` is how many mods more
  are missing, at least (the code names 12 at most), `ready` is whether nothing is missing, and `game` is
  what `launch` returns, or `null` if it was not opened.

  Errors: `invite_damaged` and `invite_not_e4mc` (2), `invite_unreachable` (5),
  `invite_world_closed` and `invite_unknown_version` (7).

```json
{"instance_id": "mi-pack", "dry_run": false, "changed": true, "switched_to_fabric": false,
 "reenabled": false, "install": {"...": "..."},
 "status": {"instance_id": "mi-pack", "installed": true, "enabled": true,
            "compatible": true, "file": "e4mc-fabric-6.2.3.jar", "version": "6.2.3"}}
{"instance_id": "mi-pack", "running": true, "domain": "lobo-gris.cl.e4mc.link"}
```

### `host create|list|status|eula|start|stop|invite|logs|update-mods|remove`

Your own Java server for friends (`docs/jugar-con-amigos.md`), made from an instance.
It runs under its own supervisor and keeps running after Shard closes.

**Experimental.** These commands, their JSON and the files under `hosting/` can change
between versions without notice.

- `host create <inst> [--game same|vanilla] [--world W] [--name N] [--dry-run]`: `same`
  is Fabric with the instance's mods (those with `"environment": "client"` and e4mc are
  left out) or Vanilla for a Vanilla instance; other loaders only get `vanilla`. `--world`
  copies `saves/W`; without it the server makes a new world. Returns `{server, mods:
  {copied, left_out}, world}`; with `--dry-run`, the plan.
- `host eula <server>` only works in an interactive terminal: the person reads the link
  and types `yes`. Without it, `start` fails with `consent_required` (7) before
  downloading anything.
- `host start <server>` downloads `server.jar` (and Fabric's libraries) checked by sha1,
  and Java, writes Shard's keys in `server.properties` (`online-mode=true`, the
  allowlist on, `server-ip=127.0.0.1`, the port) and returns the state as soon as the
  process is open; `host status` says `ready`. A taken port moves to the next free one.
  Once downloaded, it starts without the network.
- `host status <server>`: if the server closed by itself, `state` is `stopped` and
  `ended_at` says when, with its `exit_code` if it had one; `host logs` shows why. Both are
  `null` while it is on and after `host stop`.
- `host stop <server>` sends `stop` and closes it by force after 60 s (`forced`).
- `host invite <server> <player>` adds the player to the allowlist of the running server
  (`server_not_running` when off); `added` is `false` if they were already there.
  `address` is `null`: for now only this computer can reach the server (127.0.0.1). Until
  `host status` says `ready` it fails with `io` and adds nobody.
- `host update-mods <server>` copies the instance's mods again and gives the server the
  instance's version of Fabric Loader, which the next start downloads. It fails with
  `invalid_input`, and changes nothing, if the instance is now on another Minecraft version
  or loader than the server.
- `host remove <server>` moves the folder to `hosting/.trash/`.

```json
{"server_id": "con-amigos", "state": "running", "ready": true, "pid": 4242,
 "started_at": 1766250000, "supervised": true, "ended_at": null, "exit_code": null,
 "players": {"online": 1, "max": 20, "names": ["Ana"]}}
```

### `doctor <inst> --identify`

Identifies by hash the instance's mods, resource packs and shaders: SHA-1
against Modrinth (`POST /version_files`, a single batch query) and, only if a
CurseForge key is saved, the CurseForge fingerprint of what Modrinth does not
know. The answers are stored in `cache/doctor-identity.json`: what was
identified once is not asked again, and what is unknown is asked again after 7
days. Without a network (or with `--offline`) it answers with the cache and
what Shard recorded when installing (`content.json`); if something could not
be queried, it returns `"offline": true`.

```json
{
  "files": [
    {"kind": "mod", "file": "sodium-fabric-0.8.13+mc1.21.1.jar", "enabled": true,
     "sha1": "1f2e…", "cached": false,
     "origin": {"source": "modrinth", "project_id": "AANobbMI",
                "project_name": "Sodium", "version_id": "SMxNOGZ6",
                "version_number": "mc1.21.1-0.8.13-fabric",
                "mc_versions": ["1.21.1"], "loaders": ["fabric"]}},
    {"kind": "mod", "file": "casero.jar", "enabled": false, "sha1": "9a…",
     "cached": false, "origin": null}
  ],
  "offline": false,
  "warnings": []
}
```

`mc_versions` is what the platform declares and it is not always reliable (a
mod can declare only 26.1 and load fine on 26.3); the doctor does not use it
on its own to blame a mod.

### `install_dependency` and `update_mod` fixes

`shard doctor <inst>` reads the metadata of each jar in `mods/`
(`fabric.mod.json`, `quilt.mod.json`, `META-INF/mods.toml`,
`META-INF/neoforge.mods.toml`, with their nested jars) and compares it with
the instance's Minecraft version and loader before launching: missing
dependencies, versions that do not fit, `breaks`/`incompatible`, duplicates,
mods for another loader and damaged jars. Forge before 1.13 does not read
`mods.toml`, so there it only counts in a jar whose `@Mod` classes are all for
Forge 1.13 or later. A jar that Forge (since 1.15) or NeoForge (up to 1.21.8)
starts as a transformation service, and a mod that only needs a newer loader,
count as installed for the others. If a mod is there several times, nested or
not, a `breaks` only counts if it rejects the copy that the loader takes, and in
Fabric what the one in `mods/` needs does not count if a nested one can be
loaded instead. Two kinds of fix use the network:

- `{"type": "install_dependency", "mod_id": "fabric-screen-api-v1"}`: looks up
  on Modrinth the project with that id (with aliases: the Fabric API modules
  go to `fabric-api`) and the version whose jar carries that id in the range
  the mods ask for.
- `{"type": "update_mod", "mod_id": "sodium", "file_name": "sodium-….jar"}`:
  tries the project's versions for the instance (releases first, from newest
  to oldest), downloads each candidate to `cache/doctor-candidates/` and reads
  its `breaks`/`depends` (the Modrinth API does not give them). The first one
  that adds no serious problems is valid; if it only clashes with mods that pin
  it with `=`, those mods are also changed together with it. It can pick a
  version older than the installed one.

`--fix` with these two kinds looks up the version first (without a network it
fails without making a backup). With them and with `disable_mod`,
`delete_instance_file`, `select_resource_pack` and `set_shader_pack` (those
that touch `mods/`, `config/` or `options.txt`) it makes a backup («antes del
doctor», "before the doctor") right before the first change, and the message
gives its id for `shard backup restore`. A fix that is invalid, or was already
applied, makes no backup. With the game open it fails without touching
anything. If it fails after the backup, the error carries `backup`.

If the last game opened a world and closed well with the same mods, Minecraft
and loader, what the loader checks by itself (missing dependencies, versions
and `breaks`) is not reported, and the duplicates of Forge go down to `info`.
A game that `instance stop` had to force did not close well. Neither did one that
the player says had frozen, which only the app asks («¿Se congeló?», "Did it
freeze?", after Stop).

### Evidence

Each diagnosis can carry `evidence`: the line of the crash report, the
`hs_err` or `latest.log` that backs it (`line` counts from 1 within what was
read; in `latest.log` it is the 400 KiB tail).

```json
"evidence": {"source": "latest.log", "line": 4,
             "text": "- Mod 'Sodium' (sodium) 0.9.4-beta.2+mc26.3 is incompatible with version 1.12.0 or earlier of mod 'Iris' (iris), yet a conflicting version is present: 1.11.7+mc26.3!"}
```

Pack fixes: `{"type": "select_resource_pack", "file": "…zip"}` adds the pack to
`resourcePacks` in `options.txt`; `{"type": "set_shader_pack", "file":
"…zip"}` changes `shaderPack=` in `config/iris.properties`,
`config/oculus.properties` or `optionsshaders.txt`.

### `doctor <inst> --bisect [--timeout S]`

Looks for the mod that prevents starting: it launches the game with all the
mods, with none and then with halves, and in each test waits for the log to
say it reached the menu (`Sound engine started`) or for it to close, with `S`
seconds at most (240 by default). The Forge/NeoForge load error screen counts
as a failure. If a test does not reach the menu in time, the bisection stops
with an error (`invalid_input`) instead of blaming a mod: raise `--timeout`.
It also does not start if an active mod has a `.disabled` copy as well. The
mods another one needs (`depends`) are always enabled with it. If each half
starts on its own, it looks for the pair that clashes.

First it saves a snapshot in `instances/<id>/.doctor-bisect/` (which mods were
active, `options*.txt` and `config/`) and restores it when done, also if
something fails. If the process dies halfway, `shard doctor`, playing or the
next bisection restore it first. While the process that saved it is still
alive (its pid is in `state.json`), nobody else touches it: playing or another
bisection of that instance give an error (`invalid_input`). If the snapshot is
more than an hour old, only the mods are re-enabled: `options*.txt` and
`config/` are left as they are, because they may have user changes, unless a
restore was cut while it put `config/` back: that one is finished. It only
renames `.jar` ↔ `.jar.disabled`; it deletes nothing and opens no worlds. That
snapshot is not a backup of the instance: the bisection does not yet make one
before touching `mods/`, `config/` and `options*.txt`.

```json
{"outcome": {"result": "culprits", "files": ["malo.jar"]},
 "steps": [{"enabled": 3, "disabled": [], "started": false},
           {"enabled": 0, "disabled": ["a.jar", "b.jar", "malo.jar"], "started": true}],
 "diagnosis": {"kind": "bisect_culprit", "fix": {"type": "disable_mod", "file_name": "malo.jar"}, "...": "..."}}
```

`result` can be `culprits`, `not_reproduced` (it starts with all the mods),
`fails_without_mods` (it is not a mod problem) or `inconclusive` (with
`suspects`).

### `doctor <inst> --auto [--dry-run]` and `doctor <inst> --undo`

"Identify and fix" in one command: it identifies the content by hash (with a
network), diagnoses and turns each diagnosis that has a fix into an action.
`install_dependency` and `update_mod` arrive resolved to an exact Modrinth
version (`changes`); if that is not possible (no network, no compatible
version), the action carries `error` and is not applied. Two fixes on the same
file are not merged: the one from the more serious diagnosis wins.

With `--dry-run` it only returns the plan. Without it, it makes a backup
(«Doctor: identificar y arreglar», "Doctor: identify and fix"), applies the
actions and records the backup in `instances/<id>/doctor-undo.json`. `--undo`
puts back from that backup only what the Doctor can change: `mods/`,
`config/`, `options.txt`, `servers.dat`, `optionsof.txt`,
`optionsshaders.txt`, `instance.json` (the Java settings) and the `mod`
records of `content.json`, as they were before the fix. Worlds, screenshots
and the rest of `game/` are not touched, even if the backup has them, and the
other records of `content.json` (packs, shaders, datapacks, the modpack) stay
as they are now, like their files. The Minecraft version and loader stay as
they are; if they changed since the fix, `--undo` fails with `invalid_input`
and changes nothing (the backup's mods are for the other version: restore the
whole backup to go back to it). Before restoring, it saves the current state in another
backup («antes de restaurar …», "before restoring …"; its id is in `notes`).
Its report (`backup_id`, `mode`, `files`, `content_restored`, `notes`…) carries
`"mode": "mods_and_settings"`.

```json
{"instance_id": "mi-pack", "dry_run": true, "offline": false,
 "report": {"healthy": false, "diagnoses": ["..."]},
 "actions": [
   {"diagnosis_id": "missing_dependency", "kind": "missing_dependency",
    "title": "Falta una dependencia de un mod",
    "fix": {"type": "install_dependency", "mod_id": "fabric-screen-api-v1"},
    "description": "instalar fabric-api-0.140.0+26.3.jar (0.140.0+26.3)",
    "changes": [{"replaces": null, "project_id": "P7dR8mSH", "version_id": "…",
                 "version_number": "0.140.0+26.3", "file": "fabric-api-0.140.0+26.3.jar"}],
    "error": null}],
 "backup": null, "results": []}
```

## Bedrock

Minecraft Bedrock with an external engine. Details in [bedrock.md](bedrock.md).

### `bedrock engines`

Always the four engines, in this order. `available` says whether it works on
this system; `detected` is `null` if it is not installed. `install.kind` is
`verified` (`shard bedrock install`), `store` (Microsoft Store listing, `uri`)
or `page` (instructions, `url`). `launch` is `process` (Shard follows the
process) or `handoff` (Shard opens it and stops following it).

```json
[{"id": "bedrock_on_linux", "name": "BedrockOnLinux", "available": true,
  "detected": {"path": "/usr/bin/bedrock-on-linux", "version": "3.0.2", "via": "path"},
  "install": {"kind": "verified", "url": "https://github.com/…"}, "chooses_version": true,
  "launch": "process", "warning": null, "version_warning": null}]
```

`via` is `path`, `flatpak`, `app_image`, `app` or `store`. `version_warning`
appears if the detected version is from a different major series than the
tested one (it can be launched anyway) or, on the Store, if a package is
registered but its files are missing. On the Store, `detected.version` is the
Minecraft one and `detected.preview_version` (only if installed) the Preview
one. `version_warning_notice` (in `bedrock engines` and `engines status`) is
that same warning as `{kind, params, message}`, to show it in another
language.

`sign_in_needed` is only on `bedrock_on_linux`, and only when it is
detected: `true` if the last launch that Shard followed (the app, or `shard
launch` without `--detach`) said Xbox Live is signed out, or if the last launch
could not download the game because no account is signed in (that `launch` fails
with `invalid_input`); `false` otherwise.
`false` does not prove a session: launches with `--detach` or from `shard
mcp` are not followed. In text mode the engine gets the line
`` Xbox Live signed out: run `shard bedrock login` ``. `bedrock login`, or a
later launch signed in, sets it back to `false`.

### `bedrock login`

Signs BedrockOnLinux in to Xbox Live (Realms, servers, friends,
Marketplace): it runs `bedrock-on-linux login` (or the Flatpak or the
AppImage, the one `bedrock engines` detects), which opens its own Microsoft
window, and waits until the user finishes or closes it. There is no timeout.
If that account was already linked and the last launch had no account to
download the game, it runs `bedrock-on-linux store-login` too.
Shard never sees the account or its tokens: they stay with BedrockOnLinux.

```json
{"engine": "bedrock_on_linux", "already_linked": false}
```

`already_linked` is `true` if BedrockOnLinux already had an account and did
not open the window. In text mode BedrockOnLinux's own lines go to stderr as
they arrive; with `--json` they only go to the log.

| Case | `error` | Code |
|---|---|---|
| BedrockOnLinux is not installed (how to install it in `message`; `sign_in_needed` goes back to `false`), or it is older than 3.0 (it signs in with a device code that Shard cannot show) | `invalid_input` | 2 |
| Not on Linux (`message`: `BedrockOnLinux does not work on this system`, no install hint) | `invalid_input` | 2 |
| Ctrl+C (the Microsoft window may stay open) | `invalid_input` | 2 |
| Run with `--offline` | `offline` | 5 |
| The window was closed, Microsoft refused, or it ended with another code. `message` has BedrockOnLinux's last error with all its paragraphs (`… sign-in did not finish: <reason>`), or only the exit code if it printed nothing (`… sign-in did not finish (exit code N)`) | `auth_unexpected` | 6 |
| It could not be run | `io` | 1 |

Not on the MCP server: signing in to an account is the user's
(`find_command` gives it as `excluded`).

### `bedrock versions <engine>`

`[{"id": "1.21.130.4", "channel": "release", "installed": true}]`. Empty if
the engine does not let you choose (Store, Blockintosh, mcpelauncher). Unknown
engine: `invalid_input`. If BedrockOnLinux had no connection: `network`, cause
`interrupted` (5).

### `instance create <name> --edition bedrock [--engine <engine>] [--build B]`

(`--bedrock <engine>` still works.) Without `--mc` or `--loader`. It saves
`game.loader: "bedrock"`, `game.loader_version` = the engine and `game.mc` =
`latest` (whatever the engine has; if BedrockOnLinux has no game yet, `launch`
downloads the newest release), `preview` or the build. Only an engine
that lets you choose accepts a build (`invalid_input` otherwise). It does not
check that the engine is installed: `launch` does that, and it gives
`invalid_input` with how to install it. If BedrockOnLinux loses the
connection while it downloads the game, `launch` gives `network`, cause
`interrupted` (5). With a handoff engine, `launch` emits
`GameStarted` and `GameExited` (code 0, 0 s) one after the other and `launch
--print` gives `invalid_input` (there is no command).

### Commands that do not work on Bedrock

`backup create`, `backup auto` (except `--disable`), `world *` and `doctor` give
`invalid_input` with a Bedrock instance: they only look at the instance's `game/`
folder, and Bedrock keeps its worlds and packs in the engine's folder. The worlds
are in `content list`.

### `content import|list|enable|disable|remove` on Bedrock

With a Bedrock instance (`game.loader: "bedrock"`), `content` uses the Bedrock
installation ([bedrock.md](bedrock.md#content)); with Java and Horizon nothing
changes, except that now `content import <inst> <file>` copies a `.zip` or
`.hshader` (the «Add file» command); `.ZIP` is saved as `.zip`, the only one
Java Minecraft sees. `--world` with an instance that is not
Bedrock gives `invalid_input`. With the game open, `import`, `enable`,
`disable` and `remove` give `instance_running` (code 7) if Shard can tell.

`content list <inst>`: a list with packs, worlds and templates.

```json
[{"type": "behavior_pack", "file": "behavior_packs/Lógica_11111111", "name": "Lógica",
  "version": "1.0.0", "uuid": "11111111-1111-4111-8111-111111111111",
  "marketplace": false, "worlds": ["minecraftWorlds/Ab12Cd34Ef56"]},
 {"type": "world", "file": "minecraftWorlds/Ab12Cd34Ef56", "name": "Survival",
  "version": null, "uuid": null, "marketplace": false,
  "packs": ["11111111-1111-4111-8111-111111111111"]}]
```

`type` is `behavior_pack`, `resource_pack`, `skin_pack`, `world` or
`world_template`. `file` is the stable id for `enable`, `disable` and
`remove`. Packs carry `worlds` (ids of the worlds where they are active) and
worlds carry `packs` (active uuids). `marketplace: true` is an encrypted pack,
or one without a readable manifest: Shard does not touch it. With no account
in the engine, the packs come out and the worlds do not.

`content import <inst> <file> [--world <mundo>]`:

```json
{"installed": [{"kind": "behavior_pack", "uuid": "11111111-1111-4111-8111-111111111111",
                "name": "Lógica", "version": "1.0.0", "folder": "Lógica_11111111",
                "file": "behavior_packs/Lógica_11111111"}],
 "skipped": [{"name": "Texturas", "reason": "Already installed (version 1.2.3)."}],
 "activated": ["behavior_packs/Lógica_11111111"],
 "world": "minecraftWorlds/Ab12Cd34Ef56"}
```

`skipped` says what was not installed and why (already installed, Marketplace,
broken manifest). If nothing was installed and everything failed, or the file
has nothing recognizable, it gives `invalid_input`. Without `--world`,
`activated` is empty and `world` is `null`.

`content enable|disable <inst> <id> --world <mundo>` returns the list item
already updated; without `--world`, `invalid_input`. Enabling also enables the
installed dependencies; disabling removes only that pack. `content remove
<inst> <id>` returns what was deleted; with a world or a Marketplace pack it
gives `invalid_input`.

## Horizon

Instances of the [Horizon](https://github.com/horizon-rust/horizon) client
(Rust, Minecraft 26.3) through its Launch API. Details in
[horizon.md](horizon.md). `version_not_found` (3) if the build is not installed
or no release fits. A build with an empty `horizon-client` or `horizon-prepare` (a
power cut) counts as not installed. One whose programs do not run on this
computer (the data folder came from another system, or lost the execute
permission on the way) is still listed, but `install`, `import` and `create`
put it in place again.

### `horizon install [latest|<tag>] [--dry-run]`

Downloads the platform's build, checks `SHA256SUMS` against its Ed25519
signature (Horizon's key is included in Shard) and the archive's SHA-256,
unpacks it and asks it for `--launch-api`. With `--dry-run` it resolves the
release and checks the signature, without downloading the archive. `tag` is
the version it is installed as: the nightly's comes from its title
(`nightly-<fecha>-<commit>`), even though on GitHub it is called `nightly`;
you can also ask for it that way. If another Shard is installing the same
version, it waits for it to end and answers `already_installed: true`.

```json
{"tag": "nightly-2026-12-13-7ec3f5b", "dry_run": true, "already_installed": false,
 "url": "https://github.com/…/download/nightly/horizon-linux-x86_64.tar.gz",
 "sha256": "5f1c…", "size": 98123456, "build": null}
```

### `horizon import <folder|.tar.gz|.zip> [--tag T] [--dry-run]`

A local build (for example `~/.local/share/horizon-launcher/versions/<tag>`).
It does not copy `.local/`. It comes out with the warning that its signature
is not verified and `"source": "import"`.

### `horizon builds`

```json
[{"tag": "nightly-2026-11-13-9f42064", "source": "import", "sha256": null,
  "installed_at": 1796386251, "dir": "/…/horizon/builds/nightly-2026-11-13-9f42064",
  "info": {"launch_api": "0.1.1", "horizon": "0.1.0", "minecraft": "26.3", "java_major": 25,
           "client_options": ["--resources", "…"], "prepare_options": ["--prepare", "…"]}}]
```

### `horizon create <name> [--build latest|<tag>] [--dry-run]`

Installs the build if it is missing and creates the instance (`loader:
"horizon"`, `loader_version` = tag, `mc` = the build's). `instance create
--edition horizon [--build B] [--dry-run]` does the same and gives the same
output; `instance create --loader horizon` without an installed build gives
`version_not_found`.

```json
{"dry_run": false, "instance": {"id": "rust-ms", "game": {"mc": "26.3", "loader": "horizon",
 "loader_version": "nightly-2026-11-13-9f42064"}, "...": "..."}, "build": {"tag": "…", "...": "..."}}
```

### `horizon prepare <inst> [--account A] [--dry-run]`

`horizon-prepare --check`; if it is not up to date, it ensures Minecraft and
the Java of the `--launch-api`, downloads the server jar and runs
`horizon-prepare --prepare --complete --progress json`. It asks for a
Microsoft account (`microsoft_required`, 6) unless it is already up to date.
`messages` are the last lines of the preparation.

```json
{"tag": "…", "output": "/…/horizon/prepared/…", "up_to_date": false, "dry_run": false,
 "messages": ["…asset index Horizon does not know yet… Using it…"]}
```

### `horizon update <inst> [--dry-run]`

Moves the instance to the latest release; the previous build stays on disk. The new
build can be for another Minecraft (`mc_from`, `mc_to`), so it makes a backup before
changing anything (`backup`, only if something changes); with the game open it fails
with `instance_running` (7) and the instance stays as it was. `mc_to` is `null` when it
is not known yet: with `--dry-run` and a build that is not downloaded.

```json
{"instance_id": "rust-ms", "dry_run": false, "from": "nightly-2026-11-13-9f42064",
 "to": "nightly-2026-12-13-7ec3f5b", "mc_from": "26.3", "mc_to": "26.4", "updated": true,
 "backup": {"id": "…", "label": "antes de actualizar Horizon desde nightly-2026-11-13-9f42064", "...": "..."}}
```

### Horizon mod registry

`content search|versions|install` accept `--source horizon` (besides
`modrinth` and `curseforge`); with `--instance` of a Horizon instance (or, in
`install`, with a Horizon instance) it is the default source. What is offered,
where each type goes and what is checked, in [horizon.md](horizon.md#mods).
`content list|enable|disable|remove|updates` work the same with the `.hmod`
files.

- `content search`: the same page as with Modrinth; `source: "horizon"`, `id`
  and `slug` are the registry id, `follows` are its GitHub stars. With a
  Horizon instance, only what its build loads comes out.
- `content versions`: `id` and `version_number` are the version number,
  `loaders` is `["horizon"]` and each file carries `sha256` (and `sha1:
  null`).
- `content install`: the same `InstallOutcome`; a mod's `file` is `<id>.hmod`
  (in `horizon-mods/`), without dependencies. `warnings` says which projects
  their author does not sign and names each required mod that is not installed
  or is disabled.
- `content list`: the `.hmod` files are `kind: "mod"`, `source: "horizon"` if
  Shard installed them, and `enabled` is what `horizon-mods.txt` says.

Errors: `invalid_input` (2) for a project that is not in the registry, that is
not offered (native mod, modpack, revoked, another API or extra capabilities),
an instance that is not Horizon, a `horizon-mod.toml` that does not match the
index or an index with a schema greater than 1; `version_not_found` (3) for a
`--version` the registry does not have; `hash_mismatch` if the file is not the
one in the index and `signature_invalid` if its signature is not valid. In no
case is anything left installed.

```json
{"instance_id": "rust-ms", "dry_run": false,
 "installed": [{"kind": "mod", "project_id": "additional_lights",
   "project_name": "Additional Lights", "version_id": "3.1.4", "version_number": "3.1.4",
   "file": "additional_lights.hmod", "dependency": false, "already_present": false}],
 "skipped": [],
 "warnings": ["additional_lights: its author does not sign it; only the registry's SHA-256 was checked"]}
```

### `launch <inst> --print` with Horizon

`program` is `horizon-client` (`java` carries the same for compatibility) and
`session_stdin: true`: the session goes through standard input and never
appears in `args`.

## Engines

One list for the Bedrock engines and the Horizon builds. It is the command an
agent uses to know what is left to install before opening an instance.

### `engines status [--edition bedrock|horizon]`

Each element carries `edition` and the same fields as `bedrock engines`.
Horizon is a single element: `id: "horizon"`, `available: true`, `detected`
with the newest installed build (`version` is its tag, `path` its folder;
`null` if there is none), `install` `{"kind": "verified", "url": <releases>}`,
`chooses_version: true`, `launch: "process"` and the extra field `builds` with
the installed tags, from newest to oldest. `--edition java` gives
`invalid_input`: Java does not use engines.

```json
[{"edition": "horizon", "id": "horizon", "name": "Horizon", "available": true,
  "detected": {"path": "/…/horizon/builds/v0.2.0", "version": "v0.2.0", "via": null},
  "install": {"kind": "verified", "url": "https://github.com/…/releases"},
  "chooses_version": true, "launch": "process", "warning": null,
  "version_warning": null, "builds": ["v0.2.0"]}]
```

### `engines install <engine> [--build <tag>] [--dry-run]`

`bedrock_on_linux` and `blockintosh` do what `bedrock install` does;
`horizon`, what `horizon install [latest|<tag>]` does (`--build`,
`--dry-run`). `--build` and `--dry-run` only work with `horizon`. An unknown
engine, or one that Shard does not install (Store, mcpelauncher), gives
`invalid_input` with where to get it. `bedrock engines|install` and `horizon
builds|install` stay the same.

### `content search|versions|install` on Bedrock (CurseForge)

With `--edition bedrock`, or with `--instance` of a Bedrock instance (`content
install` with a Bedrock instance), the content comes from CurseForge with the
user's key ([bedrock.md](bedrock.md#from-curseforge)). Without a key:
`curseforge_key_missing` before the network. `--mc`, `--loader` and `--source
modrinth` give `invalid_input`, as does a Java `--type` (`mod`…) on Bedrock or
a Bedrock one (`addon`, `texture`, `world`) on Java, and an `--edition` that
does not match the one of `--instance`. `--edition horizon` also gives it
without `--source horizon` or a Horizon `--instance`.

`content search <texto> --edition bedrock [--type addon|texture|world]` (`addon`
by default): the same page as on Java, with `kind: null` and two more fields
per project.

```json
{"items": [{"source": "curseforge", "id": "123456", "slug": "armas", "kind": null,
            "title": "Armas", "description": "…", "author": "Ana", "icon_url": null,
            "downloads": 1200, "follows": 0, "categories": [], "date_modified": null,
            "type": "addon",
            "website_url": "https://www.curseforge.com/minecraft-bedrock/addons/armas"}],
 "offset": 0, "limit": 20, "total": 1}
```

`type` is `addon`, `texture`, `world` or `null` (a class that Shard does not
offer).

`content versions <project> --edition bedrock`: the usual list of versions,
only with available files that are Bedrock ones (`.mcpack`, `.mcaddon`,
`.mcworld`, `.mctemplate`, `.zip`). If the author does not allow downloading
from other apps, the file comes out with `url: ""` and `fallback_url: true`. A
project that is not for Bedrock gives `invalid_input`.

`content install <inst> <project>… [--version <fileId>] [--world <mundo>] [--dry-run]`:

```json
{"instance_id": "bedrock", "dry_run": false,
 "projects": [{"project_id": "123456", "project_name": "Armas", "version_id": "5550001",
               "version_number": "Armas 1.2", "filename": "armas.mcpack",
               "sha1": "…",
               "installed": [{"kind": "behavior_pack", "uuid": "11111111-…", "name": "Armas",
                              "version": "1.2.0", "folder": "Armas_11111111",
                              "file": "behavior_packs/Armas_11111111"}],
               "skipped": [], "activated": ["behavior_packs/Armas_11111111"],
               "world": "minecraftWorlds/Ab12Cd34Ef56"}],
 "warnings": []}
```

Each project carries what `content import` does (`installed`, `skipped`,
`activated`, `world`). All of them are checked before downloading anything: if
one fails, none is downloaded. With `--dry-run` those lists are empty and
nothing is downloaded. `warnings` warns about files without a SHA-1 in the
API. If the author does not allow downloading from other apps,
`invalid_input` with the project page (download it and import it with
`content import`); a SHA-1 that does not match gives `hash_mismatch` and
installs nothing. With the game open, `instance_running` if Shard can tell.

## `shard mcp`

[MCP](https://modelcontextprotocol.io) server over stdio with coarse tools on
top of the core for the frequent tasks, `find_command` and `run_command` for
the rest of the CLI, and the skill as the resource `shard://skill/SKILL.md`.
It uses `--data-dir` and `--offline` like the rest of the CLI. Typical client
configuration:

```json
{"mcpServers": {"shard": {"command": "shard", "args": ["mcp"]}}}
```

It also serves three short skills through the MCP Skills extension
(`io.modelcontextprotocol/skills`, SEP-2640): `create-and-launch`, `crash-doctor` and
`mods-and-packs`, each one `skill://<name>/SKILL.md` from `skills/mcp/`, read with
`resources/read`. Claude Code (generally available since 2.1.353) shows them as
`<server>:<name>`: `shard:crash-doctor` with the configuration above. Clients without the
extension get the same guidance from the tools and `shard://skill/SKILL.md`.

| Tool | What it does | Annotations |
|---|---|---|
| `list_instances` | instances, each with its `edition`; with `edition`, only those of that edition | read-only |
| `instance_details` | settings, content and backups of an instance. On Bedrock, `content` is the engine's packs, worlds and templates (what `content list` gives); if they cannot be read, `content` is empty and the error is in `content_error`. The same with `backups` and `backups_error` | read-only |
| `diagnose` | doctor + the crash report of the last run, if any + end of `latest.log` (`log_lines`, 150 by default, up to 2000); if a bisection was left half-done, it undoes it first. On Bedrock, which the doctor does not check, `doctor` is `null` | destructive |
| `search_content` | searches Modrinth by version and loader (or those of an instance); `source: "horizon"` searches the Horizon mod registry, the default source with a Horizon instance; with `edition: "bedrock"` or a Bedrock instance, add-ons, textures or worlds on CurseForge | read-only, network |
| `check_updates` | available updates | read-only, network |
| `create_instance` | creates an empty instance (validates the version). `edition` (`java`, `bedrock`, `horizon`), `engine` (Bedrock) and `build` (Bedrock, Horizon); `bedrock` still works as an alias of `edition: "bedrock"` with that engine, but no longer appears in the schema. With `horizon` it downloads the build if missing and adds `build` to the result | writes, not destructive |
| `launch_instance` | opens the game (`instance` or `edition`: the most recently played one); it does not wait for it to close and returns the record of `launch --detach`; if a bisection was left half-done, it undoes it first. With `account` (a name) or `account_type` (`microsoft`, `offline`, `shard`), it plays this time with [another saved account](#launch_instance-with-another-account) | destructive |
| `engines_status` | Bedrock engines and Horizon builds, with their `edition`; with `edition`, only those of that edition; with `engine` (a Bedrock engine), the versions it lets you choose (what `bedrock_engines` used to give) | read-only, network with `engine` |
| `install_engine` | downloads and verifies an engine (`engine`, `build`, `dry_run`) | writes, not destructive, network |
| `install_modpack` | installs a modpack into a **new** instance (`dry_run`) | writes, not destructive |
| `install_content` | installs projects and dependencies (`dry_run`); on a Horizon instance, from the Horizon registry; a datapack needs `world` (its folder in `saves/`) and nothing else takes it; with a Bedrock instance, CurseForge projects (`world` enables them in that world); without `dry_run` it asks for `confirm: true` | backup first (not on Bedrock), destructive |
| `update_content` | applies all the updates (`dry_run`); without `dry_run` it asks for `confirm: true` | backup first, destructive |
| `upgrade_instance` | moves an instance to a newer Minecraft with its modpack and its mods, like `instance upgrade`; with `dry_run`, the plan; without it, it asks for `confirm: true` and for the `plan` (its `id`) that the user saw, and for `turn_off_missing` if mods have no version | backup first, destructive, network |
| `import_content` | installs a local file (`world` enables the packs in a Bedrock world); asks for `confirm: true` | writes; destructive because on Bedrock it replaces a pack with the same uuid |
| `set_content_enabled` | enables or disables a file (Bedrock: a pack in the `world` world) | backup first if something changes (not on Bedrock), destructive |
| `remove_content` | deletes a content file (on Bedrock, packs and templates); asks for `confirm: true` | backup first (not on Bedrock), destructive |
| `apply_fix` | applies the fix of a diagnosis; asks for `confirm: true` | backup first if it touches files, destructive |
| `create_backup` | manual backup of an instance (optional `label`), like `backup create`; `invalid_input` on Bedrock | writes, not destructive |
| `restore_backup` | goes back to a backup; asks for `confirm: true` | saves the current state first, destructive |
| `read_logs` | end of `latest.log` of the running game or the last one (`lines`, 200 by default, up to 2000) or, with `crash`, of the most recent crash report; the same as `logs` (session tokens as `***`), without following the file | read-only |
| `stop_instance` | closes the running game of an instance, whoever opened it (BedrockOnLinux: only if this server did; the other Bedrock engines: never); the same as `instance stop`; it can take 65 s (almost two minutes with BedrockOnLinux) and goes on even if the client times out; asks for `confirm: true` | destructive |
| `lan_setup` | leaves an instance ready to play with friends (e4mc), like `lan setup`; with `switch_to_fabric`, and without `dry_run`, it asks for `confirm: true` | backup first if it moves the instance to Fabric, destructive, network |
| `lan_link` | the e4mc link of the running game, like `lan link`; `wait_seconds` (up to 120) keeps checking while the game runs | read-only |
| `find_command` | searches the catalog of CLI commands that `run_command` runs (by text with `query` or a whole group with `group`; with neither, the groups) and returns each one's schema | read-only |
| `run_command` | runs a command from the catalog in the process and returns its `--json` JSON; destructive ones ask for `confirm: true` | worst-case annotations: destructive, not idempotent, network |

`confirm` is new in `remove_content`, `restore_backup`, `import_content`,
`apply_fix` and, except with `dry_run: true`, `install_content`,
`update_content` and `upgrade_instance` (a contract change): without `confirm: true` they give
`invalid_input` and touch nothing. The ones that delete, replace or install
something ask for it; the same operation through `run_command` asks for it
just the same (a test compares each tool with its catalog command).
`destructiveHint` is broader: it is also carried by the ones that change an
instance in a reversible way (`set_content_enabled`, `diagnose`,
`launch_instance`), which do not ask for `confirm`. What has no tool of its own
goes through `find_command` + `run_command`.

### `launch_instance` with another account

`account` and `account_type`, one or both, choose a saved account for that game only: the
selected one (`active`) does not change, whether the game opens or not. They are for when the
user names or describes the account in their request; without them it plays with the selected
one.

- `account` is a name, never an id or the start of one. Upper and lower case only count when
  several accounts have that name. An empty one is `invalid_input`.
- It fails before opening or downloading anything if no account matches (`account_not_found`) or
  several do (`invalid_input`). The message lists the saved accounts, only with their name and
  type.
- With a Bedrock instance they are `invalid_input`, like `launch --account`. Horizon only takes
  Microsoft accounts (`microsoft_required`).

If the session of the account, selected or asked for, is missing or no longer works
(`auth_refresh_token_missing`, `auth_session_expired`), `message` says where the user signs in
again: the agent cannot do it.

### `find_command` and `run_command`

The catalog comes from the CLI's clap tree: each leaf subcommand is a command,
with clap's help as its description. Which ones are read-only, write or
destructive, the example and what is left out are declared in
`core/src/bin/shard/catalog.rs` (`TABLE`, with `ARG_RULES` for the argument
values that change what is asked); a test walks the tree and fails if a
command appears that is undecided or marked as pending that already exists,
and another stores the arguments of each command and fails if a new one
appears that is undecided.

1. `find_command` without arguments gives `{groups: [{group, description, commands}]}`.
   With `query` (all its words in the path or the description) or `group`, it gives
   `{commands, total}` and for each command: `command` (the path, e.g. `instance set`),
   `description`, `status` (`available`, `use_tool`, `excluded`, `pending`),
   `access` (`read`, `write`, `destructive`), `confirm_required` (with
   `confirm_reason` if the command is not destructive and still asks for it), `tool` (a
   dedicated tool that does the same and is preferable), `args` (JSON schema with
   type, `enum`, `default` and description of each argument), `example` and, if any,
   `excluded_args`, `confirm_when` (argument values that also ask for
   `confirm`, with `reason`) and `excluded_values` (values that are not accepted, with
   `reason`; they do not appear in the `enum` either). The excluded ones carry `reason`.
2. `run_command` with `command` (the path), `args` (an object with the arguments by
   their schema name: strings, numbers, `true`/`false` for flags and lists for
   repeatable ones) and `confirm`. It builds the argv (`shard --json <path> --opcion=valor
   -- <positionals>`, no shell) and runs the same function as the CLI in the
   server's process. It returns the `--json` document; the warnings of a result
   that is a list go in a second block `{"warnings": [...]}`, and an
   error, with the body above (plus `backup` if one was made).
3. Before running anything it gives `invalid_input` if the command is not in the
   catalog (or is made up), if an argument is not in its schema or has an excluded
   value, if `confirm: true` is missing where it is asked for or if clap does not
   accept the values. With `dry_run: true`, `confirm` is never asked for.

```json
{"command": "instance set", "args": {"instance": "mi-pack", "key": "memory-mb", "value": "4096"}}
{"command": "world delete", "args": {"instance": "mi-pack", "folder": "New World"}, "confirm": true}
```

Destructive (they ask for `confirm: true`): `instance delete`, `instance purge`,
`instance stop`, `backup restore`, `backup delete`, `world delete` (it sets the CLI's
`--yes`), `datapack remove`, `content remove`, `content import`, `content install`
(except `--dry-run`), `servers remove` and `host remove`. They also ask for `confirm` depending on their
arguments (`confirm_when`): `doctor` with `--fix`, `--auto` or `--undo` (without them it
diagnoses, like `diagnose`), `content updates --apply` (like `update_content`), `lan setup
--switch-to-fabric` (like `lan_setup`) and `instance set jvm-args` (JVM arguments can load
code with `-javaagent`). Also, with `confirm_required` and `confirm_reason` (except
`--dry-run`):

- `import prism`, `import atlauncher`, `import curseforge`, `import modrinth-app` and
  `import roxy`: they bring in, from a folder
  outside Shard, the instances' JVM arguments, and Roxy also its Javas (without
  `--no-link`), which `launch_instance` then runs.
- `lan join`: it opens the game and connects it to the address in the code.
- `host start` (the server keeps running after Shard closes), `host stop` (it disconnects
  the players), `host invite` (it lets that person in) and `host update-mods` (it replaces
  the server's mods).

`launch` and `logs` do not go through `run_command`: they have `launch_instance` and `read_logs`.

`run_command` does not accept program paths: `instance set java-path` (the Java that
`launch_instance` then runs) is listed in `excluded_values` and `horizon import` (a local
build without a verified signature that becomes the program that is launched) is
excluded.

Left out on purpose, with the reason:

| Command | Reason |
|---|---|
| `account *` | accounts, login and tokens stay with the user; `launch_instance` can play once with a saved one |
| `bedrock login` | it opens BedrockOnLinux's Microsoft sign-in window: accounts stay with the user |
| `settings set-curseforge-key`, `settings clear-curseforge-key` | they save or delete the CurseForge key: agents neither read nor write secrets |
| `skin *`, `cape *` | they change the skin or the cape on Mojang's servers |
| `mcp` | it starts this same server |
| `skill install` | it writes into the agent's own folders (`~/.claude`, `~/.codex`) |
| `skill show` | it is the resource `shard://skill/SKILL.md` |
| `backup run-scheduler` | one pass of the scheduler, for a system timer; for a backup now, `create_backup` |
| `update --install` | installing a new version replaces the running program; checking is allowed |
| `doctor --bisect` (and `--timeout`) | it launches the game over and over for minutes: run it in a terminal |
| `host eula` | the person has to read and accept the Minecraft EULA in a terminal |
| `lan link --wait` | it can block for as long as it is asked: `lan_link` has `wait_seconds`, up to 120 |
| `horizon import` | the local build has no verified signature and becomes the program Horizon launches; `horizon install` downloads a signed one |
| `instance set java-path` | it points the instance to a program that is later run: the user changes it in a terminal |

Pending: `modpack export` (exporting a Java instance as `.mrpack`, with the
Modrinth files by hash and URL in `modrinth.index.json` and the rest in
`overrides/`) does not exist in the CLI yet; the catalog lists it as
`pending`.

The descriptions of the tools and their parameters, the `instructions` and the
resources are in English, with `title` and the four annotations
(`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) on each
tool; the closed sets (`edition`, `loader`, `kind`, `engine`, `account_type`) come out as
`enum` in the schema, while still accepting what was accepted before. The
labels of the backups that the MCP makes (`before removing <file>`…), the
`warnings` of `create_instance` and the skill (`skills/shard/SKILL.md`, which
the MCP serves as a resource) are also in English. The server introduces
itself as `shard` with Shard's version. `bedrock_engines` and `list_content` no
longer exist: their data is in `engines_status` (with `engine`) and in
`instance_details`.

Each result is the same JSON the CLI gives with `--json`. The tools that make a
backup also return their `backup`; `set_content_enabled` does so even though
`content enable|disable` does not, because an agent calls it and not a click.
A core error arrives as a result with `isError: true` and the body above
(`error`, `message`, `detail` and, if recognized, `cause`), without
`exit_code`.
