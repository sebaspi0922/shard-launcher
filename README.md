<div align="center">

<img src="ui/img/shard-512.png" alt="Shard" width="96">

# Shard

**All your Minecraft, in one launcher.**

</div>

Open Java or Bedrock from the same list, on Windows, Linux and macOS. For Java it also installs mods, modpacks and shaders, and if the game crashes, its **Doctor** tries to work out what happened, which mod did it and how to fix it. Shard is free and open source. Minecraft isn't included: you need your own copy.

<div align="center">

**[Download](#download)** · [Guide](docs/guide.md) · [Website](https://shardlauncher.com) · [Report a problem](https://github.com/sebaspi0922/shard-launcher/issues)

**English** · [Español](README.es.md)

<img src="docs/screenshots/instances.webp" alt="Shard's library: eight games in one list, six Java and two Bedrock" width="860">

</div>

## Download

| Your system | Get this file from the [latest release](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| --- | --- |
| **Windows** | The installer, `…-windows-x86_64-setup.exe` |
| **Linux** (x86_64) | The AppImage, `…-linux-x86_64.AppImage` |
| **macOS** (Intel and Apple Silicon) | The disk image, `…-macos-universal.dmg` |

There is also a portable ZIP for Windows and a `.tar.gz` for Linux.

Windows may say it "protected your PC" the first time. That is because we don't pay for the certificate that signs programs. If you downloaded Shard from this page, press **More info → Run anyway**. macOS shows a similar warning: [what to do there](docs/releases.md#macos-gatekeeper).

Shard is in beta. If something doesn't work, [tell us](https://github.com/sebaspi0922/shard-launcher/issues) and we'll look at it.

## Java and Bedrock together

Each game you set up is an **instance**, with its own name and its own **Play** button.

**Java.** Pick a Minecraft version and play it plain or with Fabric, Quilt, Forge or NeoForge, the programs that load mods (each mod says which one it needs). Shard also downloads the Java program the game needs to run. On Apple Silicon Macs, old versions (1.18.2 and earlier) may not start. You can use a Microsoft account, or an offline one for single player.

**Bedrock.** What Shard uses to open the game depends on your system:

| Your system | Bedrock opens with |
| --- | --- |
| Windows | Minecraft from the Microsoft Store |
| Linux | [BedrockOnLinux](https://github.com/Wyze3306/BedrockOnLinux), which Shard can install |
| macOS | [Blockintosh](https://blockintosh.multision.dev), which Shard can install |

Shard never sees your Bedrock account: you sign in from the game or from that program's own window. On Linux, if the game opened without signing in, the instance shows a **Sign in to Xbox** button that opens that window. The Doctor and the backups don't cover Bedrock.

## The Doctor

You put a mod in by hand, press Play and the game closes. Here is what Shard does then, using a [real crash](https://github.com/barribob/bosses-of-mass-destruction/issues/46) that a player reported with the mod Bosses of Mass Destruction on Minecraft 1.16.5.

**1. Shard tells you the game crashed.** Press **Diagnose**.

<p align="center"><img src="docs/screenshots/crash.webp" alt="Home after the crash: “The game crashed”, with the Diagnose and View logs buttons" width="640"></p>

**2. The Doctor says why.** It reads the log and your mods, and shows the line it relies on. Here the mod needs another one, Fabric Language Kotlin, and it isn't installed.

<p align="center"><img src="docs/screenshots/doctor.webp" alt="The Doctor: “Missing mod dependency”, the line from the log and the fix, “Install fabric-language-kotlin from Modrinth”, with an Apply button" width="640"></p>

**3. Press Apply**, next to the fix. Shard makes a backup and installs the missing mod from Modrinth. Then you play again. In the original report, installing that mod was what fixed it.

**Review fixes** is for when there are several problems: it shows you the whole list before it changes anything. Afterwards you can press **Undo**, and your mods and settings go back to how they were without touching your worlds. After a single **Apply** there is no Undo button, but the backup is in the instance's **Backups** tab.

The diagnosis runs on your computer, with a fixed set of rules and no AI. It doesn't always get it right: out of 62 real crashes collected from GitHub, it found the cause of 51, and in 34 of those it also proposed the right kind of fix. We don't look at half of those crashes when we write the rules, and in that half it found the cause of 25 out of 31 ([how we measure it](docs/doctor-bench.md#real-crashes-corpus)). If it can't explain yours, [send it to us](https://github.com/sebaspi0922/shard-launcher/issues) so we can add a rule for it.

## Mods, modpacks and shaders

In **Explore** you search Modrinth and install mods, modpacks, resource packs, shaders and datapacks. Shard picks the version that fits your instance and adds the other mods it requires. For modpacks, open Explore without choosing an instance: each one creates its own.

When your Modrinth mods have updates, the instance shows them. You install them one by one or all together, and Shard makes a backup first.

<p align="center"><img src="docs/screenshots/explore.webp" alt="Explore: mods from Modrinth, ready to install in the chosen instance" width="860"></p>

- **CurseForge** works too, for Java and for Bedrock add-ons, but you need a personal key (an API key), which you can request for free at [console.curseforge.com](https://console.curseforge.com). You add it once in **Settings › Integrations**. Shard doesn't check CurseForge files for updates.
- **Shaders on Java** need a mod that loads them, such as Iris. You'll find it in Explore as well.

## Coming from another launcher

The first time you open it, Shard looks for the official launcher, TLauncher, SKlauncher and Roxy Launcher and offers to bring over your worlds, mods and settings. It copies them: your old launcher stays as it was.

Instances from **Prism Launcher, PolyMC, MultiMC and ATLauncher** can't be imported from the window yet, only from the terminal:

```sh
shard import prism                          # Prism, PolyMC or MultiMC
shard import atlauncher /path/to/ATLauncher
```

These are copies too. They keep the memory and Java arguments you set on each instance, and the ones from Prism also keep their playtime.

The `shard` command comes with every download, but you have to [add it to the PATH or use its full path](docs/releases.md#the-cli). With the AppImage it is `./Shard-….AppImage --cli import prism`. If it doesn't find your launcher, add its folder at the end. With `--dry-run` it only shows what it would copy.

## Fast and light

Shard is written in Rust and has no web browser inside. We measured it on a Linux machine with 4 cores and no graphics card: the window showed up in less than a tenth of a second and Shard used about 55 MB of memory while it waited ([how we measured it](docs/performance.md)). This is the launcher alone; Minecraft needs its usual memory.

The Windows and Linux downloads take less than 50 MB each. The macOS one takes less than 100, because it includes both the Intel and the Apple Silicon versions.

## Make it yours

Shard comes with five styles. You can also use your own picture as the background and choose how much to blur or darken it.

<p align="center"><img src="docs/screenshots/styles.webp" alt="Settings: the five styles (Shard, Graphite, Sebaspi, Landscape and Aurora) and the option to use your own picture as the background" width="640"></p>

## Backups and friends

- **Backups.** Save a whole Java instance and later restore all of it or only its worlds. You can also turn on automatic backups, which run while Shard is open.
- **Play with friends.** The **Friends** tab of a Java instance sets up [e4mc](https://modrinth.com/mod/e4mc), a free mod. You open your world to LAN, send your friends the link e4mc gives you and they join, without port forwarding. They don't need e4mc, only the same Minecraft version and, if your instance has other mods that add things to the game, those mods too. The connection goes through e4mc's servers, and anyone with the link can join while the world is open.

## Horizon

[Horizon](https://github.com/horizon-rust/horizon) is a client for Minecraft: Java Edition written in Rust by another project. Shard installs it and opens it like any other instance, and Explore has a section with the mods, shaders and packs made for it. You need a Microsoft account that owns Java Edition, and regular Java mods don't work in it.

## For people who code

Every download includes `shard`, a command line with JSON output, and an MCP server, so that a script or an AI agent can create instances, install mods or run the Doctor: [command line and AI agents](docs/ai-agents.md).

To build the app you need a recent stable Rust. On Debian or Ubuntu:

```sh
sudo apt install build-essential pkg-config libfontconfig1-dev \
  libxkbcommon-dev libwayland-dev libdbus-1-dev
cargo run --release -p shard-ui
```

Read [CONTRIBUTING.md](CONTRIBUTING.md) before you open a pull request.

## License

[GPL-3.0](LICENSE). Shard is not an official Minecraft product. It is not approved by or associated with Mojang or Microsoft.

<sub>The screenshots are from version 0.2, with sample data.</sub>
