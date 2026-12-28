# MCPB packages for the MCP registry

`server.json` (at the root) publishes `shard mcp` in registry.modelcontextprotocol.io
as `io.github.sebaspi0922/shard`. The registry needs a package: the manifests of the
`.mcpb` files (a zip with `manifest.json` and the `shard` binary) live here. The file name
must contain "mcp" (the registry requires it).

After publishing a **stable** release (never a pre-release), in this order:

1. On a branch from `main`, with `v` as the version:

   ```sh
   v=0.2.0
   tools/release/mcp-files.sh $v    # needs curl, git, Python 3 and Node
   ```

   It downloads the release, checks its hashes, checks that the binary lists the tools of its
   source, packs the two `.mcpb` in `target/mcp-$v/` and writes the version and the hashes in
   the `Dockerfile`, `server.json` and the two manifests. `glama.json` has no version.
2. Check the image that Glama builds. It has to print the same tools:

   ```sh
   docker build -t shard-mcp .
   tools/release/mcp-tools.py docker run -i --rm shard-mcp
   ```

3. Upload the packages that `server.json` names. Don't pack them again after this: another run
   can give another hash.

   ```sh
   gh release upload v$v target/mcp-$v/shard-mcp-$v-*.mcpb
   ```

4. Commit the changed files, open the pull request and merge it.
5. Publish in the registry, from `main`: `mcp-publisher login github && mcp-publisher publish`.
6. In Glama, build and release the server again from its admin page, and check that it lists the
   same tools.
