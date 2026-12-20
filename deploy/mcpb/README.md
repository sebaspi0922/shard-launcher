# MCPB packages for the MCP registry

`server.json` (at the root) publishes `shard mcp` in registry.modelcontextprotocol.io
as `io.github.sebaspi0922/shard`. The registry needs a package: the manifests of the
`.mcpb` files (a zip with `manifest.json` and the `shard` binary) live here.

For each version:

```sh
v=0.1.4
mkdir -p linux/server win/server
tar xzf Shard-$v-linux-x86_64.tar.gz && cp Shard-$v-linux-x86_64/{shard,LICENSE} linux/server/
cp deploy/mcpb/manifest.linux.json linux/manifest.json      # bump "version"
npx -y @anthropic-ai/mcpb pack linux shard-mcp-$v-linux-x86_64.mcpb
# same with shard.exe from the Windows zip and manifest.windows.json
sha256sum shard-mcp-$v-*.mcpb   # goes into "fileSha256" of server.json
gh release upload v$v shard-mcp-$v-*.mcpb
mcp-publisher login github && mcp-publisher publish
```

The file name must contain "mcp" (the registry requires it).
