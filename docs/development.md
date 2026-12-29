# Development guide

The details behind [CONTRIBUTING.md](../CONTRIBUTING.md): setting up each system, comparing screens, what the CI runs and what to do when it fails.

## Set up your system

The project builds with the current stable Rust. If you already had it, run `rustup update stable`: the CI always uses the latest.

`CARGO_PROFILE_DEV_DEBUG=0` leaves out the debug information, as the CI does. If memory runs out while building, add `-j 2` to the Cargo command.

### Linux

Ubuntu and Debian are in [CONTRIBUTING.md](../CONTRIBUTING.md#get-it-running). On other distributions you need a C compiler, `pkg-config` and the development packages of fontconfig, libxkbcommon, Wayland and D-Bus. If a library for opening the window is missing, Shard says which package to install.

### Windows

1. Install the [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with **Desktop development with C++**.
2. Install [Rust](https://rustup.rs), [Git](https://git-scm.com/download/win) and [NASM](https://www.nasm.us/), and check that `nasm -v` works in a new terminal. The encryption library needs NASM to build.
3. Follow [CONTRIBUTING.md](../CONTRIBUTING.md#get-it-running) from step 2, in PowerShell. The commands are the same, except the variable: `$env:CARGO_PROFILE_DEV_DEBUG = "0"`.

The app has no console on Windows. To see what it prints, send it to a file by adding `*> shard.log` to the command. To stop it, choose **Quit** in its tray menu: Ctrl+C in the terminal doesn't reach it.

### macOS

1. Run `xcode-select --install`.
2. Install [Rust](https://rustup.rs).
3. Follow [CONTRIBUTING.md](../CONTRIBUTING.md#get-it-running) from step 2.

## Screens and reference images

The CI paints each screen without a window and compares it with its image in `tools/paridad/ref/`. The images are made on Linux.

You need Python with the versions the CI uses:

```sh
sudo apt install python3-venv
python3 -m venv target/venv
target/venv/bin/pip install numpy==2.5.5 pillow==13.0.0 scikit-image==0.26.0
```

Compare one screen, or all of them:

```sh
PYTHON=target/venv/bin/python tools/paridad.sh settings_es
PYTHON=target/venv/bin/python tools/paridad.sh all
```

The names are those of the files in `tools/paridad/ref/`. Open `target/paridad/informe/informe.html` to see the reference, the new image and the differences in red.

If a screen fails and you didn't mean to change it, fix the change. If you did, update its reference:

1. Look at the new image, `target/paridad/slint/<screen>.png`, and copy it over the one in `tools/paridad/ref/`.
2. If the report says that boxes moved, copy their new numbers too. They are under `boxes` in the `.json` next to each image. Don't replace the whole `.json`: the reference also holds the clock of the animated background. This updates one:

   ```sh
   python3 - settings_es <<'EOF'
   import json, sys
   ref = f"tools/paridad/ref/{sys.argv[1]}.json"
   new = json.load(open(f"target/paridad/slint/{sys.argv[1]}.json"))["boxes"]
   data = json.load(open(ref))
   data["boxes"].update(new)
   open(ref, "w").write(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
   EOF
   ```

3. Run the comparison again. Commit only the references of the screens you meant to change. A screen that passes doesn't need a new one.

On Windows and macOS, push the change and download the `paridad` report from the CI run. It shows the differences, but the reference has to be made on Linux; say in the pull request if you can't.

## What the CI runs

A pull request that only touches Markdown or `docs/` skips all of this and passes, except `docs/cli-json.md`, which is part of the program. For the rest, `.github/workflows/slint.yml` runs these jobs. The tests use [cargo-nextest](https://nexte.st/docs/installation/pre-built-binaries/); `cargo test` runs the same ones.

| Job | Command | In the CI |
|---|---|---|
| Linux · lcore | `cargo nextest run -p lcore --locked --profile ci` | 2-6 min |
| Linux · paridad | `python3 -m unittest discover -s tools/medir`<br>`tools/paridad.sh all` | 3-5 min |
| Linux · UI | `cargo build -p shard-ui --locked`<br>`tools/release/check-needed.sh target/debug/shard-ui`<br>`cargo nextest run -p shard-ui --locked --profile ci -E 'not binary(=paridad) and not binary(=contraste)'` | 9-14 min |
| Linux · contraste | `CARGO_PROFILE_DEV_OPT_LEVEL=1 cargo test -p shard-ui --locked --test contraste` | 11-19 min on two machines |
| Windows · lcore | the same as on Linux | 6-12 min |
| Windows · UI del sistema | the UI tests that depend on the system; the list is in the workflow | 6-10 min |

The contrast test is the slow one. This measures only the screens you name:

```sh
CONTRASTE_ESCENAS=settings_es,home_es cargo test -p shard-ui --test contraste
```

macOS, the packages and the whole UI suite on Windows run on `main` every few hours. If your change depends on macOS, ask in the pull request for the `ci:macos` label.

`--locked` fails if `Cargo.lock` is out of date. After changing a `Cargo.toml`, run `cargo check` and commit `Cargo.lock` too.

## Translations

The app's texts are in `ui/i18n/app_<language>.arb`, one file per language. A pull request always brings a new text in English and Spanish. In the other six languages the app shows the English text until somebody translates it, so they don't hold a pull request up. A release does need them all: the workflow stops on a version tag if one is missing.

```sh
tools/translations.py
```

It lists what each language lacks as lines with the English text, to copy into its file and translate, and the keys that no longer exist. **If you change what a text says, delete its key in the languages you don't write**: that is how it shows up in the list.

- **Plurals.** `=1{…}` is exactly 1. `one`, `few`, `many` and `other` are the forms of each language: in French and Portuguese `one` is also 0, and in Russian also 21 and 101, so write `{n}` in it and never «1». English, Spanish, German and Italian use `=1` and `other`; French and Portuguese, `one` and `other`; Polish and Russian, `one`, `few`, `many` and `other`.
- **Whole sentences.** Don't build one from pieces or put a noun in an argument: other languages decline it. Use one key per case.
- **Names and numbers in an argument** can't be declined either. In Polish and Russian put a noun or a colon before them.

Many texts go in narrow boxes. This lays out every screen in each language, also in the smallest window, and says which texts are cut or step on another one there and not in Spanish or English. The top of `ui/tests/recortes.rs` says how to pick languages and screens and how to save the images:

```sh
cargo test -p shard-ui --test recortes -- --ignored --nocapture
```

A line of data that ends in «…» because a name in it is long can stay. For the rest, look for a shorter text before touching the design.

To add a language, add it to `core/src/languages.rs` (its name, plural rule, numbers and dates) and create its `.arb`. The settings, the first start and `shard settings set language` read that list. The two fonts in `ui/fonts` have to cover its letters.

## Why the CI fails

`Linux (build, tests, paridad)` and `windows-latest (build y tests)` only add up the others. Open the job that failed, such as **Linux · UI**, and search its log for `FAIL` or `error`. The log names the test, so you can run just that one:

| In the log | On your computer |
|---|---|
| `shard-ui::teclado recorridos_con_tab` | `cargo test -p shard-ui --test teclado recorridos_con_tab` |
| `shard-ui i18n::tests::…` | `cargo test -p shard-ui --lib i18n` |

The first six come from runs that failed in this repository. The other four are checks you can also run into.

| What you see | Why | What to do |
|---|---|---|
| `error[E0050]`, `E0063`, `E0407`… in a file of `tests/` | You changed a trait or a struct and the tests still use the old one. `cargo build` doesn't compile them. | `cargo check --workspace --all-targets`, and fix each place. |
| `kind nuevo del núcleo sin clave en CLAVE_DE_KIND` | A new error in the core has no text in the app. | Add its text to both `.arb` files, its key in `ui/src/errors.rs`, and the pair to `CLAVE_DE_KIND` in `ui/tests/propiedades_textos.rs`. |
| `«key» no está en app_es.arb` | The key is missing in English or Spanish. | Add it to both files, with the same `{arguments}`. [The other languages can wait](#translations). |
| `<screen>: SSIM … boxes 7/9 … FAIL` | The screen no longer looks like its reference. | [Compare it](#screens-and-reference-images). |
| `recorridos_con_tab` … `orden de Tab` | You added, removed or moved something that takes the keyboard focus. | If the new order makes sense, update the list in `ui/tests/teclado.rs`. |
| It fails only on Windows | Usually paths with `\`, names that only differ in upper case, files that are still open, or CRLF line endings. | Build paths with `Path::join`, close files before moving them, and don't compare a path as text. |
| `textos de en copiados de es` | The English text is the same as the Spanish one. | Translate it. If they really are the same word, add the key to `IGUALES_EN_ES` in `ui/src/i18n.rs`. |
| `mensajes_en_ingles` | A message of the core, the CLI or the MCP server is in Spanish. | Write it in English. The Spanish of the app goes in `app_es.arb`. |
| `colour literals outside theme.slint` | A color was written in a screen. | Use one from `Palette` or `Theme`. |
| `contraste_…` | Something can't be read well over its background in one of the five styles. | Use the token meant for that background. The message names the style, the component and the ratio. |

Sometimes it isn't your change: a download from the system's packages fails, the disk fills up, or a test that depends on timing falls on a busy machine. If the test has nothing to do with what you touched and passes on your computer, say so in the pull request and ask for the job to be run again.

The CI doesn't check format or lints, so a green run doesn't mean they are fine. They come up in review.
