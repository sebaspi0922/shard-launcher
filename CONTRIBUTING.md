# Contributing to Shard

You don't need to know the project to help. This page takes you from nothing to a pull request with its checks passing. You need some Git, and some Rust or [Slint](https://slint.dev/docs) depending on the change.

Before you propose something, read [what Shard is for](VISION.md) and [where it is going](docs/direction.md): what is decided, what is open and what was ruled out. If you work with an agent, have it read [AGENTS.md](AGENTS.md) first.

## The short version

1. **Ask first.** Open an [issue](https://github.com/sebaspi0922/shard-launcher/issues) with what you want to change and wait until the project's author accepts it. This also applies to small changes.
2. Fork the repository and make a branch from `main`.
3. Make the change, with a test.
4. Run [the checks](#check-your-change) on your computer.
5. Open a pull request that links the issue.

Found a security problem? Don't open an issue: use **Report a vulnerability** in the repository's **Security** tab.

These need an agreement on the approach, not only on the idea, before you write code: changes to the design, new features, new dependencies, and anything that needs a server or an outside service. In the issue, answer the questions in [Does an idea fit?](VISION.md#does-an-idea-fit)

## Get it running

These are the steps for Ubuntu and Debian. For other distributions, Windows and macOS, install [what your system needs](docs/development.md#set-up-your-system) and come back to step 2.

1. Install the build tools and [Rust](https://rustup.rs):

   ```sh
   sudo apt update
   sudo apt install build-essential curl git pkg-config libfontconfig1-dev libxkbcommon-dev libwayland-dev libdbus-1-dev
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   . "$HOME/.cargo/env"
   ```

2. Press **Fork** on GitHub, then clone your fork and make a branch:

   ```sh
   git clone https://github.com/YOUR-USER/shard-launcher.git
   cd shard-launcher
   git remote add upstream https://github.com/sebaspi0922/shard-launcher.git
   git switch -c my-change
   ```

3. Create sample data and open the app with it:

   ```sh
   export CARGO_PROFILE_DEV_DEBUG=0   # skips debug information: smaller and faster
   cargo run -p shard-ui -- --seed target/sample-data
   cargo run -p shard-ui -- --data-dir target/sample-data
   ```

The first build takes about 10 minutes. Later ones only rebuild what changed. Set that variable in every terminal you use, because Cargo rebuilds everything when it changes. Leave about 15 GB free, or 40 GB to run every test.

**Always pass `--data-dir`.** Without it, Shard opens your real instances. The sample data starts in Spanish; change it in **Ajustes → General → Idioma**. There, closing the window sends Shard to the tray: press Ctrl+C in the terminal to stop it. Don't sign in to a real account while testing, because accounts keep their keys in the system keyring, outside that folder.

The command line works with the same data:

```sh
cargo run -p lcore -- --data-dir target/sample-data instance list
```

## Where things are

| Folder | What is in it |
|---|---|
| `core/` | The crate `lcore`: accounts, instances, downloads, launching, the Doctor. Also the `shard` command and the MCP server, in `core/src/bin/`. It knows nothing about the window. |
| `ui/slint/` | How the app looks: `screens/`, shared `components/`, and colors and sizes in `theme.slint`. |
| `ui/src/` | The Rust code between the screens and the core. |
| `ui/i18n/` | Every text of the app, in English and Spanish. |
| `core/tests/`, `ui/tests/` | Tests of each part from the outside. Unit tests sit next to the code. |
| `tools/` | Scripts for screenshots, releases and measurements. `tools/paridad/ref/` has the reference image of each screen. |

| To change… | Start in… |
|---|---|
| A text of the app | `ui/i18n/app_en.arb` and `ui/i18n/app_es.arb` |
| How a screen looks | `ui/slint/screens/` |
| What a button does | the file in `ui/src/` named like the screen, then `core/src/` |
| Mods and modpacks | `core/src/content/` |
| Crash diagnosis | `core/src/doctor/` and its cases in `core/tests/doctor_corpus/` |
| A command or an MCP tool | `core/src/bin/`; if the JSON output changes, also `docs/cli-json.md` |

Many tests and some code have Spanish names. Write new ones in English. Some documents in `docs/` still describe `app/`, an older Flutter version of the interface that is gone. When they disagree with the code, the code is right.

## Check your change

Go from the fastest to the slowest, and stop at the first thing that fails.

```sh
# 1. Does everything compile, tests included?
cargo check --workspace --all-targets

# 2. Lints. The CI does not run them; reviewers expect them clean.
cargo clippy -p lcore -p shard-ui --all-targets -- -D warnings

# 3. Format, only for the files you changed.
rustfmt --edition 2024 path/to/file.rs

# 4. The quick tests that catch most mistakes in texts, colors and keyboard order.
cargo test -p lcore --test mensajes_en_ingles
cargo test -p shard-ui --lib --test tokens --test propiedades_textos --test teclado
```

Don't run `cargo fmt` on the whole project: a few files on `main` are not formatted and it would add them to your pull request. Finish with `git status` to see that only your files changed.

Then run the tests of the part you touched: `cargo test -p lcore`, `CONTRASTE_ESCENAS=ninguna cargo test -p shard-ui` (that variable skips the slow contrast test), or one file with `--test <name>`. If a screen changed, also [compare its image](docs/development.md#screens-and-reference-images). [The exact commands the CI runs](docs/development.md#what-the-ci-runs) are in the development guide.

The full set is long. Run what your change touches and let the CI do the rest.

## Open the pull request

```sh
git add path/to/your/files
git commit -m "Servers: say why a ping failed"
git push -u origin my-change
```

GitHub then offers to open the pull request. Fill in the template it shows. What is expected:

- **One change per pull request**, as small as it can be. Leave other things you find for another one.
- **A test** that fails without your change, when it changes how something behaves.
- **Before and after** if anything visible changes: two images at most, or a short video for motion. Use the sample data, never your accounts or personal folders. Attach the images to the pull request; don't commit them.
- **The docs that the change affects**, [in the same pull request](#keep-the-docs-true).
- **What you tested and what you didn't.** Not having a Mac is fine; just say so.

If it is your first contribution here, the CI waits until the author approves the run. After that it takes about 20 minutes. Two checks must pass: `Linux (build, tests, paridad)` and `windows-latest (build y tests)`. If one is red, open the job that failed above it and look in [why the CI fails](docs/development.md#why-the-ci-fails). To fix it, commit and push to the same branch.

## Keep the docs true

A pull request that changes what people see or how they use Shard also updates the text that describes it:

| If you change… | Update… |
|---|---|
| What Shard can do, or how it is installed | `README.md` and `README.es.md` |
| The steps to do something in the app | [The user guide](docs/guide.md) and its screenshots |
| A command, its JSON output or an MCP tool | [docs/cli-json.md](docs/cli-json.md), and `llms.txt` and `skills/` if they mention it |
| How Bedrock, Horizon, the Doctor or the releases work | Their document in `docs/` |
| A decision, or a point in [Where Shard is going](docs/direction.md) | That document, and [docs/decisiones.md](docs/decisiones.md) if the decision changed |

If nothing needs an update, say so in the pull request. If the website needs one too, mention it there.

## Language

The repository is in English. There are two exceptions:

- **The app's UI**, which is translated into English and Spanish. Every text the UI shows goes through `ui/i18n/app_en.arb` and `ui/i18n/app_es.arb`, with the same key in both files. Don't hard-code visible text in `.slint` files or in `ui/src`.
- **`README.es.md`**, the Spanish copy of `README.md`. Change both in the same pull request.

Everything else is written in English: code comments, commit messages, pull requests, issues and docs. That includes what the CLI, its `--json` output and the MCP server print; `core/tests/mensajes_en_ingles.rs` fails if Spanish shows up there.

Some older code comments and the design notes in `docs/` are still in Spanish. They will be translated in one dedicated pull request. Until then, write new comments in English, and don't translate existing ones as part of an unrelated change.

## Ideas for a first change

These come from the list of known debt in [#435](https://github.com/sebaspi0922/shard-launcher/issues/435). None changes what the app does, so they are a good way to learn the project. The rule is the same: say which one you want in an issue and wait for a yes.

- **One helper instead of several copies** ([#278](https://github.com/sebaspi0922/shard-launcher/issues/278), [#268](https://github.com/sebaspi0922/shard-launcher/issues/268)). Some tests in `core/` compute SHA-1 on their own instead of using `sha1_hex`.
- **Repeated helpers in the UI tests** ([#314](https://github.com/sebaspi0922/shard-launcher/issues/314)). `by_label` and `wait` are written again in several files of `ui/tests/`, although `ui/tests/comun/` has them.
- **Slint components with the same name** ([#411](https://github.com/sebaspi0922/shard-launcher/issues/411)). `IconAction`, `StageProgress` and `Viewer` are each defined in two screens. The images must stay the same.

## License

Shard and contributions to it are distributed under the GPLv3. See [LICENSE](LICENSE).
