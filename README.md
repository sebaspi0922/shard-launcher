English | [Español](README.es.md)

# Shard

Shard is an open-source (GPL-3.0) Minecraft launcher for Linux, Windows and macOS, with a Rust core and a native Slint UI. Website: [shardlauncher.com](https://shardlauncher.com).

- Microsoft accounts (device code) and offline accounts, plus Shard's own Yggdrasil-compatible auth server (Drasl, see `deploy/drasl/`).
- Instances with Fabric, Quilt, Forge and NeoForge, managed Java, and mods and modpacks from Modrinth and CurseForge.
- The Doctor diagnoses mod crashes: it names the broken mod, shows the log line that proves it and offers the fix, with a backup and undo. Bisection runs from the CLI: `shard doctor <instance> --bisect`.
- A CLI with `--json` output and an MCP server for AI agents such as Claude Code or Codex: see [With AI agents](#with-ai-agents).
- Imports instances from Prism Launcher, PolyMC, MultiMC, ATLauncher, the `.minecraft` of the official launcher (Flatpak builds included), TLauncher and SKlauncher, and Roxy Launcher.

The [user guide](docs/guide.md) covers installing Shard, creating an instance and using the Doctor. Design notes live in `docs/`.

<!-- HOLD: Linux repositories. Hidden until they are on: docs/linux-repo.md#turn-them-on

On Debian, Ubuntu and Fedora, Shard can [update with the rest of the system](docs/guide.md#update-it-with-the-system-debian-ubuntu-and-fedora).

HOLD ends -->

## With AI agents

Shard handles the three editions (Java, Bedrock and Horizon) with the same commands. Summary for agents: [llms.txt](llms.txt).

The `shard` CLI is meant for agents to use with `--json` (contract in
`docs/cli-json.md`). It ships in every package next to the app, but none of them
puts it on the PATH: in the AppImage it is `Shard-<v>-linux-x86_64.AppImage --cli`
(or a link to the AppImage named `shard`), on Windows
`%LOCALAPPDATA%\Programs\Shard\shard.exe` and on macOS
`/Applications/Shard.app/Contents/MacOS/shard`. Details in [docs/releases.md](docs/releases.md#the-cli).

The `skills/shard/SKILL.md` skill teaches an agent the usual workflows (why the
game crashes, updating without breaking things, setting up a modpack), through
the CLI and through MCP:

```sh
shard skill install          # into ~/.claude/skills
shard skill install codex    # into ~/.codex/skills
shard skill install <path>   # into any skills folder
```

For MCP clients, `shard mcp` is a stdio server with tools over the core
(diagnosis, content, updates, backups) and the skill as a resource:

```json
{"mcpServers": {"shard": {"command": "shard", "args": ["mcp"]}}}
```

Without `shard` on the PATH, put the full path in `command` (with the AppImage:
`"command": "/path/to/Shard.AppImage", "args": ["--cli", "mcp"]`).
The `Dockerfile` at the root packages the same server with the release binary
(`docker build -t shard-mcp .` and `docker run -i --rm -v shard-data:/data shard-mcp`).

### Glama listing

[![Shard MCP server](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher/badges/card.svg)](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher)

[Glama](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher) shows the server's tools and its score, and you can try it online with the [MCP Inspector](https://glama.ai/mcp/inspector) before installing Shard.

## Building

```sh
cargo build --release   # the app (shard-ui) and the CLI (shard)
cargo test
```

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request. It also covers which language goes where.

## License

GNU General Public License v3.0 (GPL-3.0). See `LICENSE`.
