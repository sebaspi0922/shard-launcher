# Paquetes MCPB para el registro de MCP

`server.json` (en la raíz) publica `shard mcp` en registry.modelcontextprotocol.io
como `io.github.sebaspi0922/shard`. El registro necesita un paquete: aquí van los
manifiestos de los `.mcpb` (un zip con `manifest.json` y el binario `shard`).

Por cada versión:

```sh
v=0.1.4
mkdir -p linux/server win/server
tar xzf Shard-$v-linux-x86_64.tar.gz && cp Shard-$v-linux-x86_64/{shard,LICENSE} linux/server/
cp deploy/mcpb/manifest.linux.json linux/manifest.json      # sube "version"
npx -y @anthropic-ai/mcpb pack linux shard-mcp-$v-linux-x86_64.mcpb
# igual con shard.exe del zip de Windows y manifest.windows.json
sha256sum shard-mcp-$v-*.mcpb   # va a "fileSha256" de server.json
gh release upload v$v shard-mcp-$v-*.mcpb
mcp-publisher login github && mcp-publisher publish
```

El nombre del archivo debe contener «mcp» (lo exige el registro).
