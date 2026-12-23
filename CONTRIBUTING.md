# Contributing to Shard

Issues are welcome. Use them to report bugs or propose changes.

Don't report a vulnerability in an issue: see [SECURITY.md](SECURITY.md).

Before you send a pull request, open an issue and wait until the project's author accepts the proposal. Link the issue in the pull request.

Shard and contributions to it are distributed under the GPLv3. See [LICENSE](LICENSE).

## Language

The repository is in English. There are two exceptions:

- **The app's UI**, which is translated into English and Spanish. Every text the UI shows goes through `ui/i18n/app_en.arb` and `ui/i18n/app_es.arb`, with the same key in both files. Don't hard-code visible text in `.slint` files or in `ui/src`.
- **`README.es.md`**, the Spanish copy of `README.md`. Change both in the same pull request.

Everything else is written in English: code comments, commit messages, pull requests, issues and docs. That includes what the CLI, its `--json` output and the MCP server print; `core/tests/mensajes_en_ingles.rs` fails if Spanish shows up there.

Some older code comments and the design notes in `docs/` are still in Spanish. They will be translated in one dedicated pull request. Until then, write new comments in English, and don't translate existing ones as part of an unrelated change.
