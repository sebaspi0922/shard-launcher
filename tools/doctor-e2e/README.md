# End-to-end bench of the doctor

It asks what matters to the player: the game closed, the doctor said something and its fix was
applied. Does the game open now?

`run.py` builds each case with real mods, opens the real game without a screen, runs
`shard doctor`, applies `shard doctor --auto` and opens the game again. The results and how
to read them are in `docs/doctor-e2e.md`.

## Run it

On Linux, with `xvfb`, `openbox`, `wmctrl`, `imagemagick` and network. It uses its own data folder and a made-up
offline account.

```sh
cargo build -p lcore --bin shard
xvfb-run -s "-screen 0 1280x720x24" bash -c 'openbox & \
  python3 -I tools/doctor-e2e/run.py --shard target/debug/shard fabric-1.21.1-iris-without-sodium'
python3 -I tools/doctor-e2e/summary.py target/doctor-e2e --half tuning --rows
```

Without names it runs all of them, and `--part 1/8` one share. On GitHub Actions, the branch
`lab/doctor-e2e` compares two commits (`tools/doctor-e2e/lab-plan.json`).

## A case

One file per case, `cases/<name>.json`. It says how to break the instance and what is wrong with
it. The truth comes from how the case is built, never from what the doctor says.

```json
{
  "name": "fabric-1.21.1-iris-without-sodium",
  "family": "missing_dependency",
  "story": "The player adds Iris by hand and forgets Sodium.",
  "mc": "1.21.1",
  "loader": "fabric",
  "mods": [{"p": "fabric-api"}, {"p": "iris"}],
  "truth": {
    "causes": ["missing_dependency"],
    "culprits": ["sodium", "iris"],
    "why": "Iris declares `depends: sodium`.",
    "repair": "install sodium"
  }
}
```

| Field | What it is |
|---|---|
| `name` | `<loader>-<mc>-<what-is-wrong>`, unique, also the file name |
| `family` | one of the families below |
| `story` | how a player gets there, in one sentence |
| `mc`, `loader`, `loader_version` | `loader`: `vanilla`, `fabric`, `quilt`, `forge`, `neoforge`. Without a version, the recommended one |
| `mods` | from Modrinth: `p` (slug), `v` (exact version number), or `mc` / `loader` to take one made for something else. `as`: another file name. `strip_deps`: forget what a Fabric mod declares it needs. `truncate`: a download cut short. `disabled`. `with_required`: also what it declares it needs, when the case is about something else. Or a made-up jar: `jar` (file name) and `entries` (`{path: text}`) |
| `files` | damage inside the game folder: `path` (it can be a glob) and one of `text`, `hex`, `garbage` (number of zero bytes), `truncate` (part that stays, 0 to 1), `replace` (`[from, to]`), `delete` |
| `shared_files` | the same in Shard's data folder: `versions/<mc>/<mc>.jar`, `libraries/**`, `assets/**`. It happens after the install |
| `set` | `memory-mb`, `jvm-args`, `java-path` (a number: that Java) |
| `env` | variables of the game, such as `MESA_GL_VERSION_OVERRIDE` |
| `warm_up` | open the game once before breaking it, so the mods write their configuration |
| `world` | put a real world in `saves/world` |
| `open_world` | `"world"`: open that world on start (Minecraft 1.20 or later) |
| `game_args` | more arguments for the game |
| `kill` | `{"when": "<regex of the log>", "wait": 3, "signal": "SIGKILL"}`: something outside closes the game |
| `control` | `true`: nothing is wrong, the game must open and the doctor must not accuse anyone |
| `replay` | the crash cannot happen on the lab machine (a Windows driver): the case is the text of a public report, with `url` and `confirmed` |
| `truth.causes` | what is wrong, from the list below. More than one only if both are true |
| `truth.culprits` | ids of the mods that a player can blame and be right. `[]` if it is no mod's fault |
| `truth.why` | the proof, in one or two sentences |
| `truth.repair` | what makes the game open, in a few words |
| `truth.by_hand` | `true`: no launcher can repair it by itself (a driver, a machine out of memory) |

Families: `missing_dependency`, `wrong_version`, `duplicate`, `other_loader`, `java`, `memory`,
`clash`, `mixin`, `damaged_data`, `graphics`, `half_install`, `no_report`.

Causes: `missing_dependency`, `wrong_version`, `duplicate`, `other_loader`, `loader_version`, `java`,
`memory`, `jvm_args`, `mods_clash`, `broken_mod`, `damaged_mod_file`, `damaged_config`,
`damaged_world`, `graphics`, `damaged_install`, `closed_from_outside`, `none`.
