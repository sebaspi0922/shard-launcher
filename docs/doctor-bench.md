# Doctor benchmark

It measures how well the doctor (`core/src/doctor/`) does on real crashes. It serves to judge phases 2 to 4 with numbers (prevention before launch, bisection and the «Identificar y arreglar» button).

Whether the game opens after the fix is measured apart, with real games: see [`doctor-e2e.md`](doctor-e2e.md).

```sh
cargo test -p lcore --test doctor_bench -- --nocapture   # table in the terminal
# full report: target/tmp/doctor-bench/informe.md and informe.json
DOCTOR_BENCH_ACTUALIZAR=1 cargo test -p lcore --test doctor_bench   # new baseline
```

CI (`.github/workflows/doctor-bench.yml`, Linux, Windows and macOS) fails if the cause, the culprit or the fix drop relative to `core/tests/doctor_corpus/linea-base.json`, in the total or in the held-out cases, or if false positives rise. Another test checks that the corpus has no user paths, UUIDs, tokens, emails or IPs.

## Corpus

`core/tests/doctor_corpus/<case>/` has `latest.log`, `crash-report.txt` or `hs_err.log`, plus `instancia.json` (MC, loader, memory, JVM arguments and mods with file and id) and `esperado.json` (cause, culprit, fix and origin).

| Source | Fabric | Quilt | Forge | NeoForge | Total |
|---|---:|---:|---:|---:|---:|
| Generated with Shard (`gen-*`) | 25 | 4 | 8 | 9 | 46 |
| GitHub issues (`gh-*`) | 5 | 3 | 10 | 6 | 24 |
| Synthetic | – | – | – | – | 0 |

By version there are 31 cases of 1.20.x, 29 of 1.21.x and 10 of 26.x. Seven cases are healthy controls (`kind: "sano"`): the game starts, so the doctor is right if it does not warn of anything serious.

- **Generated.** `tools/doctor-corpus/generar.py` builds broken instances with the CLI (separate `--data-dir` and offline account), launches them in Xvfb and saves the logs after passing them through `anonimizar.py`. Each case is described in `tools/doctor-corpus/casos.json`, and its `esperado.json` comes from how the case was built, not from what the doctor says. Several cases did not do what was intended and were relabeled by looking at the loader log:
  - Fabric, Quilt and NeoForge load the newest version of a duplicated mod and Minecraft ignores an `options.txt` with garbage: those cases ended up as healthy controls.
  - `-Xmx256M` clashes with Shard's `-Xms512M` and the JVM does not start.
  - Recent JEI asks for `mezz_config`.
- **GitHub.** These are closed issues where the maintainer confirmed the cause. The URL and the confirmation are in `esperado.json` (`url`, `nota`).
- **Held-out.** `tools/doctor-corpus/reservar.py` sets aside 14 cases out of 70 (20 %), sorting by the hash of the name. Those cases were not looked at when tuning rules.

## Metrics

The metrics are computed on the first diagnosis that is not `info`:

- **Cause (top-1):** its `kind` is the expected one or one of `tambien`.
- **Culprit:** it points to the expected mod, by id or by file. It only counts in the cases that have a culprit.
- **Fix:** the `FixAction` is of the expected type. It only counts in the cases that have a fix.
- **False positives:** the diagnosis is wrong and has confidence ≥ 70.
- **Unknown:** `unknown_crash` comes out or nothing comes out in a case that is not healthy.

## Results

| Set | Cases | Cause | Culprit | Fix | False positives | Unknown |
|---|---:|---:|---:|---:|---:|---:|
| **Baseline** (original doctor) | | | | | | |
| All | 70 | 55.7 % | 27.9 % | 16.7 % | 4.3 % | 25.7 % |
| Tuning | 56 | 60.7 % | 25.7 % | 13.0 % | 3.6 % | 23.2 % |
| Held-out | 14 | 35.7 % | 37.5 % | 28.6 % | 7.1 % | 35.7 % |
| **With the cheap fixes** | | | | | | |
| All | 70 | 78.6 % | 58.1 % | 43.3 % | 1.4 % | 15.7 % |
| Tuning | 56 | 83.9 % | 60.0 % | 43.5 % | 0.0 % | 12.5 % |
| Held-out | 14 | 57.1 % | 50.0 % | 42.9 % | 7.1 % | 28.6 % |
| **5b-2: metadata and correct Modrinth version** | | | | | | |
| All | 70 | 78.6 % | 58.1 % | 63.3 % | 1.4 % | 15.7 % |
| Tuning | 56 | 83.9 % | 60.0 % | 67.4 % | 0.0 % | 12.5 % |
| Held-out | 14 | 57.1 % | 50.0 % | 50.0 % | 7.1 % | 28.6 % |
| **5b-3: rules with evidence and owner of the class** | | | | | | |
| All | 70 | 81.4 % | 62.8 % | 66.7 % | 1.4 % | 10.0 % |
| Tuning | 56 | 85.7 % | 62.9 % | 69.6 % | 0.0 % | 7.1 % |
| Held-out | 14 | 64.3 % | 62.5 % | 57.1 % | 7.1 % | 21.4 % |

By source, after the fixes: the generated cases get the cause right 93.5 % of the time and the GitHub ones 50.0 %. The GitHub cases are harder: packs of hundreds of mods, crashes inside a mod's code, and drivers.

### What was fixed (commit «arreglos baratos de reglas»)

These are rules that already existed and failed with real messages from the current loaders. No new rule taken from the corpus was added:

- In Fabric, `requires … of 'OpenJDK…' (java)` was read as a mod dependency and now gives incompatible Java with `InstallJava`.
- When a mod asks for another version of `minecraft` or of the loader, the culprit becomes that mod (before, «minecraft» came out) and disabling it is proposed. The other dependencies that mod is missing no longer hide the cause.
- In Forge 1.20.x the format `Failure message: Mod X requires Y … / Currently, Y is …` is read. Before, it only gave «Forge rechazó algunos mods».
- In Fabric the `breaks` lines are read (`is incompatible with … yet a conflicting version is present`), which is the real case of Sodium 0.9.4-beta.2 with Iris 1.11.7 on 26.3, and the new message `Incompatible mods found!`.
- In Quilt, `Duplicate mandatory mod ids [x]` is read.
- In the JVM, an `-Xmx` smaller than the launcher's `-Xms` now proposes removing that `-Xmx`. If the JVM does not recognize an option the user did not set (`-p`, `UseBASE64Intrinsics`), the cause is an old Java (Java 8 with Forge 1.20 or with Fabric 0.20) and not the arguments.
- The jars that the loader skips because they are for another loader («Skipping jar… is a Fabric mod», «Found N non-fabric mods») are reported even if there is no crash, because the game starts without that mod.
- The message `OpenGL is not supported` of 26.x and the `net.optifine.` frames in the trace.

## Backlog: failures that remain

The figures are cases. «(R)» marks the held-out ones (reservados).

### The fix is missing (for phase 4)

The doctor gets the cause right, but there is no `FixAction` that resolves it.

- **`install_dependency` (10).** Fabric API, Sodium, QSL, Balm or mezz_config is missing. This is the biggest gap: the doctor already knows which mod is missing, but it cannot install it. It affects `gen-*-falta-*`, `gen-*-iris-sin-sodium` and `gen-{forge,neoforge}-*-memoria-256`.
- **`update_mod` (3).** A mod in a version that does not fit another one: `iris-con-sodium-viejo`, `sodium-iris-caso-real` (R) and `gh-neoforge-26.3-sodium-desfasado-mixin` (R).
- **`update_driver` (2).** The GPU driver or OpenGL: `gh-fabric-26.3-opengl-no-disponible-iris` and `gh-neoforge-1.21.1-intel-xe-driver-voidscape`.

### Wrong culprit (8)

- **Truncated jar in Forge and NeoForge (2):** `gen-forge-1.20.1-jar-cortado` and `gen-neoforge-1.21.1-jar-cortado`. The log does not say which jar it is (`zip END header not found`). Each jar has to be opened or its hash compared, which is phase 2 work.
- **Mixin with Sinytra Connector or several mods (2):** `gh-neoforge-1.21.1-sodium-leaf-culling-connector` and `gh-quilt-1.20.6-sodium-vulkanmod-mixin`. The doctor points to the mod whose mixin fails, but the culprit is the one that clashes with it. The `mixin target` has to be read, or the bisection of phase 3 is needed.
- **Mod compiled for another Java (1):** `gh-fabric-1.21.1-mod-compilado-java25`. The error is a Java one, but the fix is to update that mod; the doctor does not get the mod from the trace.
- **Several (3):**
  - `gh-fabric-26.1.2-dependencia-fabric-erronea`: the culprit is the mod that declares the dependency wrongly.
  - `gh-neoforge-1.21.1-alltheleaks-verifyerror-jei`: the `VerifyError` points to the class and not to the mod that modifies it.
  - `gh-neoforge-1.21.1-sable-ticking-entity`: the entity id does not match the mod's file.

### The rule fails (9)

The rule exists, but it does not recognize this case.

- **`wrong_loader_mod` (2):** `gen-forge-1.20.1-mod-de-fabric` and `gh-forge-…-inventorymanagement-connector`. Forge 1.20.1 skips the Fabric jar without saying anything, and with Connector the mod does load. Phase 2 should read the metadata (`fabric.mod.json` or `mods.toml`) before launching.
- **`java_version_mismatch` (2):**
  - `gh-fabric-1.21.10-immediatelyfast-java25`: the crash with Java 25 leaves no clear trace in the log.
  - `gh-forge-1.20.1-java8-con-embeddium` (R).
- **`mixin_crash_known` (1, R):** `gen-fabric-1.20.1-mixin-sodium-forzado`.
- **`dependency_version_mismatch` (1):** `gh-fabric-1.20.1-create-sodium-0.5.8-desfasado`. A `ClassNotFoundException` from the Sodium API: Create asks for a newer Sodium, but does not declare it.
- **`loader_install_broken` (1):** `gh-forge-1.20.1-forge-processor-hash-mismatch`, a failure of the Forge installer (hash of a processor).
- **Confuses `duplicate_mods` with `missing_dependency` (1, R):** `gen-forge-1.20.1-jei-duplicado`. Forge first reports that `mezz_config` is missing and never says that there are two JEI. Phase 2 would see it before launching.
- **Confuses `forge_dependency_version_mismatch` with `missing_dependency` (1, R):** `gh-forge-1.20.1-nvidium-requiere-sodium-0.5.8`.

### The rule is missing (6)

These are causes that today have no `kind` at all.

- **`incompatible_mods` (2):** two mods that clash without a clear mixin error. `gh-forge-1.20.1-starlight-create` and `gh-neoforge-1.21.1-sodium-beta-iceberg`. This is material for the bisection of phase 3 and for the Modrinth `breaks` of phase 2.
- **`mod_code_crash` (1, R):** an exception inside the code of a specific mod (`gh-forge-1.20.1-carbonconfig-jei-noclassdef`). The mod's package could be taken from the first frame of the trace that is not the game's.
- **`client_mod_on_server` (1):** `gh-forge-1.20.1-servidor-con-mods-de-cliente`.
- **`loader_outdated` (1, R)** and **`loader_unsupported_mc_version` (1):** Quilt Loader old or without support for 26.1.

## Real crashes corpus

`core/tests/doctor_real/` holds only real crashes: 62 public GitHub issues where the author or a maintainer named the cause, or where their fix proves it. The same test measures it apart, with its own `linea-base.json`:

```sh
cargo test -p lcore --test doctor_bench doctor_bench_real -- --nocapture
# full report: target/tmp/doctor-bench-real/informe.md and informe.json
```

| | Fabric | Quilt | Forge | NeoForge | Total |
|---|---:|---:|---:|---:|---:|
| Cases | 22 | 5 | 24 | 11 | 62 |

They go from Minecraft 1.8 to 26.x. Each `esperado.json` has the `url` of the issue and a `nota` that says who confirmed the cause (by role, never by name) and why.

- **How a case gets in.** One pass collected 66 cases and a second, independent pass opened every issue again to refute them. Four were dropped because the confirmation was only a guess.
- **What the logs are.** Excerpts of the text in the issue, not full logs. They were read through a web reader that returns short pieces, so long lines were joined again and tabs, column padding and `<init>` were put back. Clues that point at the wrong mod were kept on purpose. Some issues only quote a few lines.
- **Labels.** They come from the issue, never from what the doctor says. When a dependency is missing, the culprit is that dependency. When the loader is too old there is no culprit: the mod that asks for a newer one is innocent.
- **Two halves.** `reservar.py doctor_real 0.5` splits by the hash of the name: 31 cases to tune and 31 that are only measured at the end. The report does not list the rows of the final half, so nobody tunes rules by looking at them.

Two metrics keep apart the two ways of not finding the culprit. In both corpora:

- **Blames an innocent:** the first diagnosis names or proposes to change an installed mod that is not the culprit. This is the worst error, and the test fails if it rises.
- **Not sure:** the case has a culprit and the first diagnosis names nobody.

### Results

Version 0.2.0:

| Set | Cases | Cause | Culprit | Fix | False positives | Unknown | Blames an innocent | Not sure |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| All | 62 | 85.5 % | 81.8 % | 59.7 % | 1.6 % | 9.7 % | 3.2 % | 15.9 % |
| Tuning | 31 | 90.3 % | 87.5 % | 61.3 % | 3.2 % | 3.2 % | 0.0 % | 12.5 % |
| Final | 31 | 80.6 % | 75.0 % | 58.1 % | 0.0 % | 16.1 % | 6.5 % | 20.0 % |

In numbers of crashes, that is the cause of 53 out of 62, the right mod in 36 of the 44 that had one to blame, and the right type of fix in 37 of the 62. The bench checks the type of the fix; it does not start the game with it.

`linea-base.json` still keeps the numbers from before #621, #624, #625 and #626 (82.3 %, 77.3 % and 54.8 %). The test fails only when a number gets worse than that. Five of the cases now also accept the two causes that #624 added (`loader_too_old` and `corrupted_config`).

The first measurement, before #602, #603 and #604:

| Set | Cases | Cause | Culprit | Fix | False positives | Unknown | Blames an innocent | Not sure |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| All | 62 | 64.5 % | 45.5 % | 38.7 % | 3.2 % | 21.0 % | 14.5 % | 38.6 % |
| Tuning | 31 | 58.1 % | 41.7 % | 38.7 % | 6.5 % | 22.6 % | 16.1 % | 41.7 % |
| Final | 31 | 71.0 % | 50.0 % | 38.7 % | 0.0 % | 19.4 % | 12.9 % | 35.0 % |

## 1,222 public crashes

The two corpora above are small, so the rules were also measured against 1,222 different crashes of 656 public projects. Only this summary is in the repository: the logs are other people's text, and a copy without names, paths, addresses or ids stays out of it. The tests of the rules use short made-up logs with the same words.

- **What counts as a case.** A closed issue with a log or a crash report, where the author or a maintainer confirmed the cause, or a commit fixed it. Two passes labeled each case without seeing each other. If they did not agree and the source did not settle it, the case was left out. In a check of 64 random labels, 57 were right, 1 was wrong and 6 were doubtful; those 7 were left out too.
- **Two halves.** Before anyone read a log, the hash of the name of each project put it on one side: 895 crashes to work with and 327 that were only measured at the end, once for each version of the Doctor.
- **Healthy games.** 216 logs of games that worked, with their usual warnings (173 and 43). There the Doctor has to keep quiet.
- **What it favors.** 71 % of the crashes are of Forge and 37 % of Minecraft 1.7, because their issues are the ones that bring a log and a clear end. It says less about Quilt, macOS and the newest versions.

A case is **right** if the first diagnosis has the cause and the culprit of the label, **wrong** if it says something else, and **unknown** if the Doctor says that it does not know.

| | Crashes | Right | Wrong | Unknown | Healthy games with a serious alarm |
|---|---:|---:|---:|---:|---:|
| Working half, before | 895 | 55.1 % | 17.9 % | 27.0 % | 11 of 173 |
| Working half, after | 895 | 77.0 % | 11.3 % | 11.7 % | 4 of 173 |
| Final half, before | 327 | 56.9 % | 19.9 % | 23.2 % | 8 of 43 |
| Final half, after | 327 | 70.3 % | 17.4 % | 12.2 % | 3 of 43 |

On crashes that no rule had seen, the Doctor is right less often than on the ones it was tuned with, 70.3 % against 77.0 %, and wrong more often. The final half is the number to trust.

The ten causes that most cases have: a bug in a mod (472), a mod in a version that does not go with another (143), a mod that is missing (87), a mod that needs a newer Java (76), a mod for another Minecraft (66), client code on a server (64), memory (58), two mods that clash (44), a loader that is too old (35) and a value in the settings of a mod (31).

What the log does not say, and the Doctor cannot know from it:

- which mod changed a class of the game, if no frame of the trace has its name;
- that the driver failed because of what a mod asked for;
- that the launcher or the computer put a wrong native library (ARM, for example);
- that a file of settings or of the world is damaged, if the mod only says `NullPointerException`.

## Notes

- In the baseline, Fabric got the cause right in the "mod for another version" cases, but pointed to `minecraft` as the culprit instead of the mod. Fixing that is what raised culprit accuracy the most, from 27.9 % to 58.1 %.
- The held-out cases come in below the tuning set (57 % against 84 %). The sample is small (14 cases) and half are from GitHub. That difference is the one to watch in the next phases.
- To add cases, edit `casos.json` or create a `gh-*` folder, and then run `reservar.py` and `DOCTOR_BENCH_ACTUALIZAR=1` if the numbers change on purpose.
