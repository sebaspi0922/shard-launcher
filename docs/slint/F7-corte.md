# Phase 7: the Flutter cut

Plan for the last step of the migration (`PLAN.md` §4, row 7): stop maintaining `app/` (Flutter) and `app/rust` (the
bridge). Written on 10 Dec 2026, with `main` at 705a95f.

**Done on 16 Dec 2026** (Sebas's decision of 16 Dec, point 26): A1 and A2 were already in; B3, B4 and B5 go in a
single PR («corte»). The ARB files live in `ui/i18n/`, `app/` and the bridge are gone, and `cargo build` without `-p` compiles
only Slint, `lcore` and `shard-release`. From section C: the references in `tools/paridad/ref` stay as they are and
are still compared (the minimum of option (a); the `--refs` from Slint is still pending), `tools/medir.sh` measures
only Slint, `tools/export-web-shots.sh` reads the Slint scenes, and the PKGBUILD and the Flatpak in
`app/linux/packaging` went away with `app/` (pending: port them to `shard-ui`). The historical docs go separately
(point 27). What follows is the plan as it was written.

## Where we are

- **Users already use only Slint.** Since v0.1.0 `release.yml` builds only `shard-ui`; no published package (v0.1.0, v0.1.1) carries Flutter. The "version with both UIs" of the plan exists
  only in the repo: Flutter is still in `app/` and is built by hand with `tools/flutter.sh` and `tools/package.sh`.
- **CI does not build Flutter.** The three required checks of `main` («Linux (build, tests, paridad)», «windows-latest
  (build y tests)», «macos-latest (build y tests)») are for Slint and `lcore`. The parity harness compares against the
  references versioned in `tools/paridad/ref`; only `tools/paridad.sh --refs` needs Flutter.
- **There is no Flutter on this machine** (`app/.fvmrc` asks for 3.47.7, not installed). Nothing that depends on building
  Flutter can be verified here.

## What still depends on `app/`

| What | Where | What for |
|---|---|---|
| Texts (ARB) | `ui/build.rs:14`, `ui/src/i18n.rs:37-38`, `ui/src/arb.rs:269-270` | **Live source** of the Slint texts: they are still edited in `app/lib/l10n` |
| Test icons | `ui/src/fixtures/inst_content.rs:88`, `ui/src/accent.rs:195-198` | parity scenes and accent test |
| Two Flutter goldens | `ui/src/accent.rs:199-200` | test `mismo_acento_que_flutter` |
| Bridge crate | `Cargo.toml:3` (`app/rust` in `members`), `Cargo.lock` (`flutter_rust_bridge`) | Flutter only; CI does not build it, `cargo build` without `-p` does |
| `release-ui` profile | `Cargo.toml:12-18` | exists so as not to change the bridge's `release` |
| CI step | `.github/workflows/slint.yml:10` (`app/lib/l10n/**` in `paths`), `:46` («Paridad Flutter → Slint») | trigger CI with the ARB files; step name |
| Scripts | `tools/flutter.sh`, `tools/rustup-shim` (only used by `flutter.sh`), `tools/package.sh` (Flutter packages: PKGBUILD, Flatpak), `tools/paridad.sh --refs`, `tools/paridad/flutter/*.dart`, `tools/medir.sh` (compares with the Flutter bundle), `tools/export-web-shots.sh` (goldens from `app/test`) | development |
| Extra Linux packaging | `app/linux/packaging/` (PKGBUILD, Flatpak `dev.shard.Shard.yml`, `.desktop`, metainfo) | Flutter only today; the Flatpak declares `--filesystem=xdg-config/autostart:create` |
| Docs | `PLAN.md:168`, `docs/ui.md`, `docs/decisiones.md` (D1, D7), `docs/arquitectura.md`, `docs/plan.md`, `docs/releases.md`, `docs/slint/licencias-f5.md`, `CODEX-IMPLEMENTACION.md` | history |
| Comments | «port de `app/lib/…`» in ~15 files of `ui/src`, `ui/build.rs:2`, `ui/slint/{fmt,theme}.slint:1`; header of `slint.yml:1-2` | say which Dart file each piece comes from |
| `.gitignore` | section «Flutter / Dart» (`.dart_tool/`, `.fvm/`, `build/`) | — |

## Steps

Each step is its own PR with the three checks green. "Risk" is for the users and for the Slint UI.

### A. No risk: do them now

1. **This plan** and the README: `cargo build`/`cargo test` in the README change to `-p shard-ui -p lcore` (without `-p`
   they also build the Flutter bridge).
2. **Make Slint stop reading test resources from `app/test`.** The icons already have an identical copy in
   `ui/tests/data/icons` (used by `fixtures.rs`); what is missing is the two paths that still point to `app/test`
   (`inst_content.rs`, `accent.rs`) and copying byte by byte the two goldens that `accent.rs` uses. `app/` stays whole.
   Verification: `cargo test -p shard-ui` (parity scenes included) and `tools/paridad.sh all` give the same as
   before; if an image changed, the SSIM or the accent test would reveal it.

### B. They need Sebas's week of use (criterion of the plan)

3. **Move the ARB files out of `app/`** (to `ui/i18n/`, for example) and change `ui/build.rs`, `i18n.rs`, `arb.rs` and
   `slint.yml:10`. For Slint it is safe and CI checks it, but it leaves Flutter without texts unless `app/l10n.yaml`
   is touched, and that cannot be tested without Flutter. That is why it goes with the deletion, not before.
4. **Remove `app/rust` from the workspace** and regenerate `Cargo.lock` in the same PR (CI uses `--locked`). It very probably
   leaves Flutter unable to build (`app/rust/Cargo.toml` inherits `version.workspace` and `license.workspace`). After that the
   comment on the `release-ui` profile can be simplified.
5. **Delete `app/`**, `tools/flutter.sh`, `tools/rustup-shim`, `tools/paridad/flutter/`, the `--refs` option of
   `tools/paridad.sh` and `tools/export-web-shots.sh` (it reads the goldens from `app/test`; adapt it to Slint or delete it). Rename the step «Paridad Flutter → Slint» in `slint.yml` (and its header comment)
   **without** changing the job name, which is a required check. Clean the Flutter section out of `.gitignore`.
   The «port de `app/lib/…`» comments can stay (they say where each piece came from) or change to «portado de
   Flutter»; it makes no difference for the cut.

Steps 3 to 5 can go in a single PR («corte») or in three in a row; what matters is that they go together in
time, because each one breaks Flutter.

### C. They need a decision from Sebas

- **When the week counts.** Proposal: from when Sebas uses the Slint AppImage daily (v0.1.1 came out on
  29 Nov 2026), with no open regressions in the F6 checklist.
- **Packaging in `app/linux/packaging`.** The PKGBUILD and the Flatpak are Flutter's (the PKGBUILD says
  `license=('LicenseRef-proprietary')` and depends on GTK3). Are they ported to `shard-ui` or deleted? If Sebas installs
  Flutter with `tools/package.sh arch`, the cut takes that away from him.
- **Future of the parity harness.** After the cut the references in `tools/paridad/ref` are frozen: any
  intentional visual change forces regenerating them from Slint (they become Slint goldens) or removing the scene.
  Options: (a) Slint goldens with a new `--refs` that uses `shard-ui`; (b) keep only the scenes that still
  add value; (c) remove parity from CI. Recommendation: (a).
- **`tools/medir.sh`**: keep only Slint or remove the comparison.
- **Historical docs** (`docs/ui.md`, D1/D7 of `decisiones.md`, `CODEX-IMPLEMENTACION.md`): archive in
  `docs/historia/` or delete.

## How to check that the cut broke nothing

- The three required checks green, and the packages workflow (`release.yml`) launched by hand with
  `gh workflow run release.yml --ref <branch>`: the cut PR touches none of its `paths`, so it does not fire
  by itself.
- `cargo build --locked` without `-p` works (there is no bridge any more).
- No code reads from `app/`: `rg -n '\.\./app\b|"app/' ui core tools .github Cargo.toml` returns nothing (the
  «port de `app/lib/…`» comments do not count: they carry no `../app` or quotes).
- `tools/paridad.sh all` with the same result as before the cut.
