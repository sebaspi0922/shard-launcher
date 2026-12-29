---
name: create-and-launch
description: Create a Minecraft Java or Bedrock instance with Shard's MCP tools and open the game. Use when the user wants a new instance or asks to play one.
---

# Create and launch an instance

Take instance ids from `list_instances`. Open the game only when the user asks to play.

## Java

1. Agree on the Minecraft version and the loader with the user. `loader` is `vanilla` (the
   default), `fabric`, `quilt`, `forge` or `neoforge`; without `loader_version` Shard picks the
   newest stable one.
2. Call `create_instance` with `name` and `mc`, for example
   `{"name": "Survival 1.21", "mc": "1.21.1", "loader": "fabric"}`. It returns
   `{id, name, edition, game}` and may add `warnings`. The id comes from the name; when it is
   taken Shard adds `-2`, `-3`..., so it never touches an existing instance.
3. Nothing is downloaded yet: the game, the loader and Java come at the first `launch_instance`.

## Bedrock

1. Call `engines_status` with `edition: "bedrock"`. The engine for this system (Microsoft Store
   on Windows, BedrockOnLinux on Linux, Blockintosh on macOS) must be `available` and `detected`.
2. If it is missing, tell the user. Call `install_engine` only when they ask; Shard does not
   install Microsoft Store or mcpelauncher, and the entry's `install` says where to get them.
3. Call `create_instance` with `{"name": "...", "edition": "bedrock"}`. Add `engine` or `build`
   (for example `"preview"`) only if the user wants something other than the default.
   `mc`, `loader` and `loader_version` are for Java only.

Shard does not sign in to Microsoft for Bedrock and keeps no Xbox login: the engine does that.

## Launch

- `launch_instance` with `instance`, or with `edition` alone to open the most recently played
  instance of that edition.
- Java and Horizon play with the account selected in Shard. Only when the user names or describes
  another saved one ("with my premium account"), add `account` (its name), `account_type`
  (`microsoft`, which is premium, `offline` or `shard`) or both. It is for that game only. If it
  fails, tell the user: do not try another account on your own.
- It returns at once with `{game_id, instance_id, pid, started_at}`, without waiting for
  the game to close: ask the user when it has. `stop_instance` closes it, with `confirm: true`,
  only when they ask. It cannot close a Bedrock game that this server did not open, nor one of
  the Microsoft Store, Blockintosh or mcpelauncher.
- If the game crashes, follow the crash-doctor skill.

## Common errors

| `error` | What to do |
|---|---|
| `invalid_input` | A field of another edition (such as `mc` or `account` with Bedrock), several saved accounts that match, or a Bedrock engine that is not installed or does not run on this system. Read `message`. |
| `version_not_found` | That Minecraft or loader version does not exist. Check the version with the user. |
| `account_not_found` | Java and Horizon need an account selected in Shard, or no saved one matches `account` and `account_type`. Only the user adds accounts, in the app. |
| `auth_session_expired`, `auth_refresh_token_missing` | The user has to sign in to that account again. `message` says where; you cannot do it. |
| `microsoft_required` | Horizon only takes Microsoft accounts. |
| `instance_running` | That instance is already open. |
| `game_already_running` | Another game is open. The user closes it or allows several games at once in Shard's settings. |
| `java_required` | Shard is offline and the Java this version needs is missing. |
| `java_download_failed` | None of the sites Shard gets Java from (Azul, Amazon Corretto, Adoptium) worked. Retry in a while, or the user installs that version of Java and Shard finds it. |
| `offline`, `network` | No connection. Retry when the user is back online. |
