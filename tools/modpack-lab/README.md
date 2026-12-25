# Modpack lab

Installs a fixed list of modpacks with the core of Shard and says which ones fail and why. It
goes as far as the launch command: it never starts the game, logs in nowhere and accepts no EULA.

```sh
cargo build -p lcore --example pack_probe --locked
python3 tools/modpack-lab/lab.py select               # once: chooses 100 packs, writes packs.json
python3 tools/modpack-lab/lab.py run                  # target/modpack-lab/real/report.{json,md}
python3 tools/modpack-lab/lab.py shortlist            # the 15 most worth starting for real
python3 tools/modpack-lab/lab.py synthetic            # made-up packs, without a network (1 min)
python3 -m unittest discover -s tools/modpack-lab
```

`packs.json` pins the version, URL and hashes of each pack: commit it, and every run tests the
same. `select` takes the most downloaded packs of each loader and age of Minecraft (`QUOTAS`).

`run` writes the report after each pack and, if it is cut short, goes on where it was (`--again`
starts over). `--only <slug>` repeats one. Limits: `--jobs` packs at once, `--connections` for all
of them, `--max-disk-gb` (a pack that does not fit in its share is `skipped`) and
`--max-download-gb`. Each pack is deleted when it ends; the game, the loaders and Java stay for the
next one while they fit.

It needs Python 3.9 or later, and `java`, `javac` and `openssl` for `synthetic`. `run` uses these servers:
api.modrinth.com, cdn.modrinth.com, piston-meta.mojang.com, piston-data.mojang.com,
libraries.minecraft.net, resources.download.minecraft.net, meta.fabricmc.net, maven.fabricmc.net,
meta.quiltmc.org, maven.quiltmc.org, maven.minecraftforge.net, files.minecraftforge.net,
maven.neoforged.net, api.adoptium.net, github.com and release-assets.githubusercontent.com
(and api.azul.com, cdn.azul.com and corretto.aws, if Java does not come from Adoptium).

## What it checks

`core/examples/pack_probe.rs` installs the pack like the app does and asks the real launch
(`Core::prepare_launch`) for the command, with an offline account that only exists in the data
folder of the lab. So the Java in the report is the one that the game would start with; when the
game asks for another version, the table says which. Then `lab.py` reads the `.mrpack` on its own and compares: every file for the client
is there with its SHA-1, overrides win in their order, nothing that is only for the server is left,
the loader and the Minecraft version are the declared ones, the Java is the one the game asks for
and the command has every library, a main class and no `${variable}`. The Doctor reads the metadata
of the mods for missing and clashing dependencies.

## Results

| Result | Meaning |
|---|---|
| `ok` | Installed and everything fits. |
| `review` | Installed, but the Doctor warns about a mod. The pack or the Doctor may be wrong. |
| `shard` | Shard fails, or left something different from what the pack says. |
| `pack` | The pack asks for something that does not exist or that its format does not allow. |
| `internet` | A server does not answer. |
| `skipped` | It does not fit in the limits. |
| `unclear` | It could not be known. |

A failure is tried three times. If it repeats, the lab asks the servers itself: when the file or the
loader that the pack declares is there, the failure is `shard`.

## Synthetic packs

`mirror.py` is a small internet behind a local proxy with its own certificate, so the core runs
unmodified with its real URLs. The Mojang and Fabric JSON are the fixtures of `core/tests`; the
Forge and NeoForge installers only copy the layout of the real ones. `synthetic.py` has the packs
and the result that each one must get. A pack that passes here can still fail with the real servers.
