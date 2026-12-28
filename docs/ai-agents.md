# Command line and AI agents

Shard handles the three editions (Java, Bedrock and Horizon) with the same commands. Summary for agents: [llms.txt](../llms.txt).

The `shard` CLI is meant for agents to use with `--json` (contract in
[cli-json.md](cli-json.md)). It ships in every package next to the app, but none of them
puts it on the PATH: in the AppImage it is `Shard-<v>-linux-x86_64.AppImage --cli`
(or a link to the AppImage named `shard`), on Windows
`%LOCALAPPDATA%\Programs\Shard\shard.exe` and on macOS
`/Applications/Shard.app/Contents/MacOS/shard`. Details in [docs/releases.md](releases.md#the-cli).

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

## Glama

[![Shard MCP server](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher/badges/card.svg)](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher)

[Glama](https://glama.ai/mcp/servers/sebaspi0922/shard-launcher) shows the server's tools and its score, and you can try it online with the [MCP Inspector](https://glama.ai/mcp/inspector) before installing Shard.
