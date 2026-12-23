# Security policy

## Supported versions

| Version | Security fixes |
|---|---|
| Latest stable release | Yes |
| Latest beta, while it is newer than the stable one | Yes |
| Anything older | No: update first |

Both are on the [releases page](https://github.com/sebaspi0922/shard-launcher/releases). Fixes ship in a new release; older versions get no backports.

## Reporting a vulnerability

Report it privately: open the repository's **Security** tab and press **Report a vulnerability**, or go straight to the [private form](https://github.com/sebaspi0922/shard-launcher/security/advisories/new). Only you and the maintainer can see it. Please don't open a public issue or pull request for it.

Include what you have:

- The Shard version (`shard --version`), the system and the package (AppImage, installer, ZIP, `.tar.gz` or DMG).
- What an attacker needs and what they get.
- Steps to reproduce it, or a small file that triggers it.

Don't include real tokens, passwords or other people's data. If a token of yours leaked, sign out of that account in Shard and revoke Shard's access in your Microsoft account first.

## What to expect

One person maintains Shard in their spare time. There is no guaranteed response time and no bug bounty. Reports go before new features, and you will be told whether the problem is confirmed, what will be done about it, and when a fix is out. You will be credited in the advisory if you want to be. If a report has had no answer for two weeks, write in the same thread again. Please give a fix a reasonable time to ship before you publish the details.

## In scope

These are the parts where a bug hurts the most, and what Shard is meant to guarantee.

- **Account tokens and keys.** They are stored in the system keyring (Secret Service, Credential Manager or Keychain), never in Shard's JSON files. Shard replaces the session token with `***` in the game log and in the launch command it shows. Any way to get a token out of Shard's files, logs, CLI output or MCP server is a vulnerability.
- **Updates.** Before the AppImage replaces itself, Shard checks the file's SHA-256 and its minisign signature against a public key built into the app. The signature names the version and the package, so an old one can't be reused, and Shard doesn't install an older version. `latest.json` itself is not signed. The other packages don't update themselves: Shard links the download, and you can check it with its `.minisig` and [the public key](tools/release/minisign.pub).
- **Modpacks and other archives.** An archive must not write outside the folder it is extracted to, and a modpack's own files (`overrides`) are capped at 4 GiB. Files that a modpack downloads must come over HTTPS from a list of known servers, and their hash is checked when the pack or the API gives one; otherwise Shard warns. Path traversal, writing through links and archives that exhaust memory or disk are all in scope.
- **The MCP server** (`shard mcp`). It talks over stdin and stdout and opens no port. `run_command` runs only commands from Shard's own catalog, without a shell. Accounts, tokens, the CurseForge key and the choice of Java program are left out on purpose. Running anything outside the catalog, reaching something that is left out, or running a command that asks for `confirm: true` without it is a vulnerability.
- **Anything else** that lets a web page, a file, a server or a download run code, or read or change files, without the user agreeing to it.

Shard's account server is a live service: test against your own copy (`deploy/drasl/`), not against other people's accounts.

## Out of scope

- **What a mod does once it runs.** Mods are programs with your user's permissions, and Shard doesn't sandbox the game. Report a malicious mod to the site that hosts it. A mod that runs without having been installed or enabled is in scope.
- **Someone who already controls your user account or your computer.** They can read the keyring as Shard does. While Java Edition runs, its session token is also in the game's command line, because that is how Minecraft receives it.
- **An AI agent that sets `confirm: true` without asking you.** `confirm` makes the agent state that you agreed; it can't prove it. Use your client's permission prompts, and remember that an agent with its own shell doesn't need Shard to change your files.
- **SmartScreen and Gatekeeper warnings.** The packages have no paid code-signing certificate ([why](docs/releases.md#no-code-signing)).
- **Bugs in Minecraft, mod loaders, mods or third-party services** such as Modrinth, CurseForge or e4mc. Report them to their authors, unless Shard makes them worse.
- **Automated scanner output** with no way to reach the problem from Shard.
