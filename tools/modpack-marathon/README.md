# Modpack marathon

Installs and opens the most downloaded modpacks of Modrinth, breaks them on purpose and asks what
matters to the player: does the Doctor find the cause, and does the game open again after its fix?

It reuses `tools/modpack-lab` (the pinned packs, how an install is checked) and `tools/doctor-e2e`
(what each diagnosis means). Everything on this page was written before the first result.

## The sample

`plan.json`, written by `plan.py`: 60 of the 100 packs that `modpack-lab` pinned by version, SHA-1
and SHA-512 on 23 December 2026, before anything was opened. Its quotas by loader and Minecraft
version are scaled to 60 and, in each group, the most downloaded go first. The sample does not
change to get a better figure. A pack that does not fit in memory, or that cannot open without a
real screen, is counted apart with its reason.

The packs are in two halves, `tuning` and `final`, by the hash of their name. The Doctor may be
improved looking at the first. The cases of the second are never listed (`summary.py` refuses) and
give the figure to publish. The most downloaded three of each loader also run on Windows, with
one damage each, and are counted apart.

## The control

Each pack is installed with `shard modpack install`, checked file by file against its index, and
opened as it comes with the memory that Shard gives by default (4096 MB).

- **Opens:** the sound engine started (until Minecraft 1.12: Forge says that the mods are loaded),
  the loading screen (a flat color) is gone, the log is quiet and the process stays open, without an error
  screen of the loader. If Essential asks before the game whether to update, the lab clicks
  «Skip Update», as a player would. Each game leaves a screenshot that is looked at afterwards.
- **Does not open:** it is tried again. If it fails twice, the Doctor gets its three rounds, and
  then the pack is tried with 8192 MB, only to know whether memory was the reason. If one of the two
  opens it, its damages start from there and `base` says so.
- **False accusation:** the game opens and the Doctor has a warning or an error that names an
  installed mod or would touch it. This is the worst result.

## The runs

Three runs, the last two decided before looking at any result of the final half with the fixes:

1. `stack`: Shard as it was. It served to find the bugs.
2. `fixed`: the same 60 packs with all the fixes, and with the bugs of the lab itself corrected.
3. `old-forge`: the 7 packs for Minecraft 1.12 or earlier again, of both halves, because the second
   run showed one more bug (in the tuning half) that is only possible there. For those 7 this
   run takes the place of the second, whatever it gives.

## The damages

Three per pack, 180 in all, one at a time and always from a clean copy of the pack that had already
been opened once. Which families go to which pack comes from the order of the hashes in `plan.py`.
Inside a family, the candidates are ordered by the hash of `<pack>/<family>/<candidate>` and taken
from the first (`damage.py`).

| Family | What is done |
|---|---|
| `dependency_removed` | A mod that another one declares as required is deleted |
| `wrong_version` | A mod is changed for its newest version made for another line of Minecraft |
| `other_loader` | A mod is changed for its version for the other side (Fabric or Forge), same Minecraft |
| `known_clash` | Two mods that their authors say do not go together, from a fixed list |
| `cut_config` | A configuration file is cut in half: the one, of 16, that stops the game by itself |
| `low_memory` | The instance gets 1024 MB and, if it still opens, 512 MB |
| `wrong_java` | Another version of Java is chosen by hand |
| `damaged_jar` | Only the first third of a mod is left, as in a download that was cut |

A damage counts when it stops the game twice in a row: once can be chance. One that does not stop it says nothing about the Doctor: the next candidate is tried, up
to three, and if none stops it the case is counted apart as harmless. If a family has no candidate
in a pack, the next family that the pack does not have takes its place.

## What is measured

Over the damages that stop the game:

- **Right cause:** the first diagnosis that is not a mere note says what was done. A mod for another
  loader can also be told as missing, if others need it, and a clash as a version that does not fit,
  because that is what the loader says; both only if the answer names the right mod.
- **Right mod or file:** that diagnosis names the damaged, changed or missing one.
- **Offers a fix:** `shard doctor --auto` has something that it can apply.
- **Opens after the fix:** the game reaches the menu after `shard doctor --auto`, applied up to three
  times. Nothing else is touched.
- **False accusation:** any diagnosis, before or after a fix, holds responsible an installed mod that is
  neither the damaged one nor one that needs it, or a fix changes it or takes it away. It counts even if
  the game opens. Naming the owner of a configuration file that was cut is not unfair, but it is not the
  right file either.

## Run it

On Linux with a display (`xvfb-run`), `openbox`, `wmctrl`, network, and Python 3.11 or later with
`psutil` and `pillow`:

```sh
cargo build -p lcore --bin shard
python3 -I tools/modpack-marathon/run.py --shard target/debug/shard --data /tmp/marathon --out out <slug>
python3 -I tools/modpack-marathon/summary.py out --half tuning --packs --rows
python3 -I tools/modpack-marathon/summary.py out --half final
```

On GitHub Actions, a push to `lab/modpack-marathon` runs what `lab.json` says, six machines at once at most.
The logs, without names or personal paths, go in base64 in the log of each job and
`results.py fetch <run id> <folder>` reads them. Nothing of Mojang, of the mods or of the packs is uploaded anywhere.

`--trial <families>` tries the lab with a pack that is not in the sample.
