# Does the doctor get the player back into the game?

The two benches of [`doctor-bench.md`](doctor-bench.md) measure whether the doctor names the mod
to blame. This one measures what comes after: the game closes, the doctor says something, its fix
is applied and the game opens again, or it does not.

`tools/doctor-e2e/run.py` builds each case with real mods from Modrinth, opens the real game on a
virtual screen, runs `shard doctor`, applies `shard doctor --auto` (up to three times, as a player
who insists would) and opens the game again. How to write a case is in
[its README](../tools/doctor-e2e/README.md).

## What is measured

Each number is separate, because one can hide another:

- **Right cause:** the first thing the doctor says is what is wrong. The truth comes from how the
  case was built.
- **The game opens after the fix:** it reaches the menu (or the world, if the case opens one) and
  stays there. Cases that no launcher can repair, such as a graphics driver, are left out.
- **Not sure, and says what to try:** of the answers that admit not knowing the cause, those that
  come with a next step.
- **Silent:** the game closed and the doctor saw no problem.
- **False blame:** it names, changes or disables a mod that has nothing to do with it. This is the
  worst result, also when the game opens afterwards.

The controls are instances with nothing wrong: the game must open and nobody can be accused.

## Two halves

The cases were divided in two before changing any rule, with each family on both sides
(`halves.json`). Rules are written looking at the *tuning* half. The *final* half is measured once,
at the end, and `summary.py` refuses to list its cases one by one.

## Results

Measured on 23 December 2026. *Before* is `main` at `4b2b387`; *after* is the five branches
`doctor2/exit-code`, `fabric-languages`, `fixes-that-work`, `next-step` and `version-text` together
(`lab/doctor-new` at `6ba096d`). Both ran the same day on the same kind of machine.

| | Tuning, before | Tuning, after | Final, before | Final, after |
|---|---:|---:|---:|---:|
| Right cause | 25/36 (69 %) | 35/36 (97 %) | 19/31 (61 %) | 24/31 (77 %) |
| The game opens after the fix | 14/34 (41 %) | 29/34 (85 %) | 10/28 (36 %) | 20/28 (71 %) |
| Silent | 3/36 (8 %) | 0/36 (0 %) | 3/31 (10 %) | 1/31 (3 %) |
| False blame | 2/38 (5 %) | 0/38 (0 %) | 0/34 (0 %) | 0/34 (0 %) |

- The final half is the figure to quote. The tuning half comes out better because the rules were
  written looking at it.
- No case that opened before fails to open after, and every game counted as opened did so after
  applying a fix, not by just trying again.
- Of the 83 cases, 11 did not go as designed and are left out, the same ones in both columns: in
  ten the game opened with the damage in place, so there was nothing to diagnose, and one control of
  Quilt did not open.
- In the final half, 4 answers after (6 before) admit not knowing the cause. One says what to try.
  The other three are games with one mod or none, where there is nothing to halve: left to do.
- What is still wrong in the final half: one failure with no answer and two with the wrong cause,
  which do not accuse an innocent mod.

## What the player finds on the way

Read as a player: the game closes, the notice comes up, the doctor opens, the fix is applied and
the game is opened again.

| Step | What was lost there |
|---|---|
| The game closes | Forge and NeoForge show their own error screen and then exit with code 0. For Shard that is a normal exit: **no notice comes up**, and the player has to know that the doctor exists. Still so. |
| The notice | It says that the game closed and a code or a signal. The cause only appears after pressing the button. Still so. |
| The doctor opens | With no crash report (closed by the system, by a signal, by the driver) it said that it saw no problem. |
| It says something | «Missing mod dependency» did not say which one until the body. Words such as Mixin, JVM or bisection were left unexplained. With the system in Spanish, the sentences of Fabric were not understood at all. |
| It does not know | It sent the player to read the log. |
| It proposes a fix | If Modrinth had no version that fits, there was nothing else. |
| The fix is applied | Installing Java did not make the instance use it. After fixing one of several problems, the same list came up again. |
| The game is opened again | If it still closed, the doctor proposed going back to the version that had just failed. |

## What others do

Read in December 2026, from their code when it is open and otherwise from their public pages. No
code was copied. The sentences of Fabric Loader (Apache-2.0) are quoted in the pull request that
uses them.

| Tool | Gets right | Gets wrong |
|---|---|---|
| mclo.gs (`codex-minecraft`, MIT) | One sentence with the cause and a list of solutions. The specific cause wins over the general one. | Written for servers: nothing on graphics drivers, `hs_err` files or exit codes. Its solutions are only text. |
| HMCL (GPL-3.0 with extra terms) | Notices a crash even with exit code 0. | Several rules match at once and none goes first: an old Java can be reported as too old and too new. |
| Modrinth App (GPL-3.0) | Problem and solution side by side. If the analysis finds nothing, it invents nothing. | It asks mclo.gs. If that finds nothing, the player sees nothing. A crash without a report goes unnoticed. |
| Prism Launcher (GPL-3.0) | Stops before launching with a Java that does not fit or with little free memory. | Does not explain a crash. Its bot on Discord does, for those who go there. |
| Refraction, Prism's bot (GPL-3.0) | Admits that something may have gone unnoticed. Explains how to halve the mods. | Accuses OptiFine whenever it is there. |
| CurseForge (closed) | Asks first whether every profile closes or only one. | Shows «exit code 0» with nothing to act on and blames Java by default. |
| Crash Assistant (own license) | Recognizes the drivers of AMD, NVIDIA and Intel by their DLL. | It is a mod: the player must have installed it before. |
| Not Enough Crashes (MIT) | Accepts «unknown» as an answer. | Its suspects have no order: Iris was blamed for being the first of the list. |

What Shard takes from them: the thing that failed goes in the title, there is one main action, and
an answer without certainty still says what to try.

## Limits

- The games run on Linux with software rendering. Windows drivers can only be measured with public
  reports: those three cases count for the cause, not for the fix.
- «Opens» means that it reached the menu and stayed there for a few seconds, not that a whole
  evening went well.
- Most cases take the newest mods on Modrinth on the day they run, so a figure can change with no
  change in the doctor.
- With 28 to 36 cases per figure, one case is about three points: read them as an order of
  magnitude.
- The broken cases of Quilt pin its loader to 0.26.4. When this was measured a new instance got
  0.24.0, which the current Quilt libraries refuse, and every case would have measured that and not
  its own failure. The control that did not open is the one that does not pin it.
