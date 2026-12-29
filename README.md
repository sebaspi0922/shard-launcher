<div align="center">

<img src="ui/img/shard-512.png" alt="Shard" width="96">

# Shard

**All your Minecraft, in one launcher.**

</div>

Play Java and Bedrock from the same list, on Windows, Linux and macOS. Install mods, modpacks and shaders, and if a mod breaks your game, the **Doctor** finds it and fixes it for you. Free and open source.

<div align="center">

**[Download](#download)** · [Guide](docs/guide.md) · [Website](https://shardlauncher.com) · [Report a problem](https://github.com/sebaspi0922/shard-launcher/issues)

**English** · [Español](README.es.md)

<img src="docs/screenshots/instances.webp" alt="Shard's library: eight games in one list, six Java and two Bedrock" width="860">

</div>

## Download

| Your system | Get this file from the [latest release](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| --- | --- |
| **Windows** | The installer, `…-windows-x86_64-setup.exe` |
| **Debian 12, Ubuntu 22.04** or later | The package, `…-linux-x86_64.deb` |
| **Other Linux** (x86_64) | The AppImage, `…-linux-x86_64.AppImage` |
| **macOS** (Intel and Apple Silicon) | The disk image, `…-macos-universal.dmg` |

There is also a portable ZIP for Windows and a `.tar.gz` for Linux.

If something doesn't work, [tell us](https://github.com/sebaspi0922/shard-launcher/issues) and we'll look at it.

**The first time**, Windows may show a warning because Shard doesn't have an official signature yet. If you downloaded it from this page, press **More info → Run anyway**. macOS needs one extra step too: [how to open it on each system](docs/releases.md#opening-shard-for-the-first-time).

## Java and Bedrock together

Each game you set up is an **instance**, with its own name and its own **Play** button.

**Java.** Pick a Minecraft version and play it plain or with Fabric, Quilt, Forge or NeoForge, the programs that load mods (each mod says which one it needs). Shard also downloads the Java program the game needs to run. You can use a Microsoft account, or an offline one for single player. On Apple Silicon Macs, versions 1.18.2 and earlier may not start.

**Bedrock.** What Shard uses to open the game depends on your system:

| Your system | Bedrock opens with |
| --- | --- |
| Windows | Minecraft from the Microsoft Store |
| Linux | [BedrockOnLinux](https://github.com/Wyze3306/BedrockOnLinux), which Shard can install |
| macOS | [Blockintosh](https://blockintosh.multision.dev), which Shard can install |

Shard never sees your Bedrock account: you sign in from the game or from that program's own window. The Doctor and the backups are only for Java.

## The Doctor

A mod doctor that actually works. If the game crashes, it reads the log and your mods, tells you what caused it and gives you the fix, ready to apply with one click.

<p align="center"><img src="docs/screenshots/doctor.webp" alt="The Doctor: the problem, the line of the log it relies on and the fix, with an Apply button" width="640"></p>

It can install a missing mod, swap one for the version that fits your game, turn off the one that fails, set up the right Java, reinstall the loader or remove a bad setting. If it has to touch the game files, it makes a backup first.

We tried it on 62 real crashes reported by other players and it found the cause of 53, more than 8 out of 10 ([how we measure it](docs/doctor-bench.md#real-crashes-corpus)). Not all of them have a one-click fix. If it can't explain yours, [send it to us](https://github.com/sebaspi0922/shard-launcher/issues) so it learns to recognize it.

The Doctor runs on your computer, with fixed rules and no AI.

## Mods, modpacks and shaders

In **Explore** you search Modrinth and install mods, modpacks, resource packs, shaders and datapacks. Shard picks the version that fits your instance and adds the other mods it requires. For modpacks, open Explore without choosing an instance: each one creates its own.

When your Modrinth mods have updates, the instance shows them. You install them one by one or all together, and Shard makes a backup first. When a new Minecraft comes out, **Upgrade to the new version** moves the instance with its modpack and the mods you added, and tells you first which ones are not ready.

<p align="center"><img src="docs/screenshots/explore.webp" alt="Explore: mods from Modrinth, ready to install in the chosen instance" width="860"></p>

- **CurseForge** works too, for Java and for Bedrock add-ons, with a personal key (an API key) that you request for free at [console.curseforge.com](https://console.curseforge.com) and add once in **Settings › Integrations**. Shard doesn't check CurseForge files for updates.
- **Shaders on Java** need a mod that loads them, such as Iris. You'll find it in Explore as well.

## Coming from another launcher

The first time you open it, Shard looks for the official launcher, TLauncher, SKlauncher and Roxy Launcher and offers to bring over your worlds, mods and settings. It copies them: your old launcher stays as it was.

It also brings your instances from **CurseForge, Modrinth App, Prism Launcher, PolyMC, MultiMC and ATLauncher**, there or later in **Instances › Import**. You can do it [from the terminal](docs/guide.md#import-from-curseforge-modrinth-app-prism-polymc-multimc-or-atlauncher) too.

## Fast and light

Shard is written in Rust and has no web browser inside. In our test on Linux, the window showed up in about two tenths of a second and Shard used about 73 MB of memory ([how we measured it](docs/performance.md)). Minecraft uses its own memory on top.

The Windows installer and the Linux AppImage take less than 50 MB each. The macOS disk image takes less than 100, because it includes both the Intel and the Apple Silicon versions.

## Make it yours

The app is in English, Spanish, German, French, Italian, Polish, Brazilian Portuguese and Russian.

Shard comes with five styles. You can also use your own picture as the background and choose how much to blur or darken it.

<p align="center"><img src="docs/screenshots/styles.webp" alt="Settings: the five styles (Shard, Graphite, Sebaspi, Landscape and Aurora) and the option to use your own picture as the background" width="640"></p>

## Backups and friends

- **Backups.** Save a whole Java instance and later restore all of it or only its worlds. You can also turn on automatic backups, which run while Shard is open.
- **See your world in 3D.** In **Worlds**, **View in 3D** opens a Java world in your browser, as a map or in 3D, with the place where you left off. It is drawn on your computer: nothing is uploaded and the world isn't touched. It works without internet and with the game open, for worlds from Minecraft 1.13 on.
- **Play with friends.** The **Friends** tab of a Java instance sets up [e4mc](https://modrinth.com/mod/e4mc), a free mod. You open your world to LAN, send your friends the link e4mc gives you and they join, without port forwarding. They don't need e4mc, only the same Minecraft version and, if your instance has other mods that add things to the game, those mods too. The connection usually goes through e4mc's servers. If you and your friend both have a recent version of the mod, it can be direct, and each of you could see the other's IP address. Anyone with the link can join while the world is open.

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

<sub>The screenshots are from version 0.2.0, with sample data.</sub>
