<div align="center">

<img src="ui/img/shard-512.png" alt="Shard" width="96">

# Shard

**All your Minecraft, in one launcher.**

</div>

Open Java or Bedrock from the same list, on Windows, Linux and macOS. For Java it also installs mods, modpacks and shaders, and if the game crashes, its **Doctor** looks for what happened, which mod did it and how to fix it. Shard is free and open source; you bring your own copy of Minecraft.

<div align="center">

**[Download](#download)** · [Guide](docs/guide.md) · [Website](https://shardlauncher.com) · [Report a problem](https://github.com/sebaspi0922/shard-launcher/issues)

**English** · [Español](README.es.md)

<img src="docs/screenshots/instances.webp" alt="Shard's library: eight games in one list, six Java and two Bedrock, each with its version" width="860">

</div>

## Download

| Your system | Get this file from the [latest release](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| --- | --- |
| **Windows** | The installer, `…-windows-x86_64-setup.exe` |
| **Linux** (x86_64) | The AppImage, `…-linux-x86_64.AppImage` |
| **macOS** (Intel and Apple Silicon) | The disk image, `…-macos-universal.dmg` |

There is also a portable ZIP for Windows and a `.tar.gz` for Linux. Windows and macOS may warn you the first time you open Shard, because it has no paid signing certificate: [what to do](docs/guide.md#install).

Shard is in beta. If something doesn't work, [tell us](https://github.com/sebaspi0922/shard-launcher/issues) and we'll look at it.

## Java and Bedrock together

Each game you set up is an **instance**, with its own name and its own **Play** button.

**Java.** Pick a Minecraft version and play it plain or with Fabric, Quilt, Forge or NeoForge. Shard downloads the Java that version needs. You can use a Microsoft account, or an offline one for single player.

**Bedrock.** Shard opens the game through another program, which depends on your system:

| Your system | Bedrock opens with |
| --- | --- |
| Windows | Minecraft from the Microsoft Store |
| Linux | [BedrockOnLinux](https://github.com/Wyze3306/BedrockOnLinux), which Shard can install |
| macOS | [Blockintosh](https://blockintosh.multision.dev), which Shard can install |

You sign in to Bedrock in the game or in that program, not in Shard. The Doctor and the backups don't cover Bedrock.

## The Doctor

You add a mod, press Play and the game closes. This is what happens in Shard, with a [real crash](https://github.com/barribob/bosses-of-mass-destruction/issues/46) that a player reported: Bosses of Mass Destruction on Minecraft 1.16.5.

**1. Shard tells you the game crashed.** Press **Diagnose**.

<p align="center"><img src="docs/screenshots/crash.webp" alt="Home after the crash: “The game crashed”, with the Diagnose and View logs buttons" width="640"></p>

**2. The Doctor says why.** It reads the log and your mods, and shows the line it relies on. Here the mod needs another one, Fabric Language Kotlin, and it isn't installed.

<p align="center"><img src="docs/screenshots/doctor.webp" alt="The Doctor: “Missing mod dependency”, the line from the log and the fix, “Install fabric-language-kotlin from Modrinth”, with an Apply button" width="640"></p>

**3. Press Apply.** Shard makes a backup and installs the missing mod from Modrinth. Then you play again. In the original report, installing that mod was what fixed it.

With several problems at once, **Review fixes** shows the whole list before it touches anything, and afterwards you can **Undo** it: your mods and settings go back, and your worlds stay as they are.

The diagnosis runs on your computer, with written rules and no AI. It doesn't always get it right: out of 62 real crashes collected from GitHub, it found the cause of 51, and in 34 it also proposed the right kind of fix ([how we measure it](docs/doctor-bench.md#real-crashes-corpus)). If it can't explain yours, [send it to us](https://github.com/sebaspi0922/shard-launcher/issues): that is how it learns new ones.

## Mods, modpacks and shaders

In **Explore** you search Modrinth and install mods, modpacks, resource packs, shaders and datapacks. Shard picks the version that fits your instance and adds the other mods it requires. When there are updates, you install them one by one or all together, and Shard makes a backup first.

<p align="center"><img src="docs/screenshots/explore.webp" alt="Explore: mods from Modrinth, ready to install in the chosen instance" width="860"></p>

- **CurseForge** works too, for Java and for Bedrock add-ons, but it asks for an API key of your own. You add it once in **Settings › Integrations**.
- **Shaders on Java** need a mod that loads them, such as Iris. You'll find it in Explore as well.

## Coming from another launcher

The first time you open it, Shard looks for the official launcher, TLauncher, SKlauncher and Roxy Launcher and offers to bring over your worlds, mods and settings. It copies them: your old launcher stays as it was.

Instances from **Prism Launcher, PolyMC, MultiMC and ATLauncher** are imported from the terminal, with the [`shard` command](docs/releases.md#the-cli) that comes with every download:

```sh
shard import prism        # Prism, PolyMC or MultiMC
shard import atlauncher
```

Add `--dry-run` to see what it would copy first.

## Fast and light

Shard is written in Rust and draws its own window, with no web browser inside. The Windows and Linux downloads take less than 50 MB each. The macOS one takes less than 100, because it includes both the Intel and the Apple Silicon versions.

## Make it yours

Five styles, or your own picture as the background, with as much blur and dimming as you like.

<p align="center">
<img src="docs/screenshots/style-landscape.webp" alt="Home with the Landscape style" width="49%">
<img src="docs/screenshots/style-aurora.webp" alt="Home with the Aurora style" width="49%">
</p>

## Backups and friends

- **Backups.** Save a whole Java instance and later restore all of it or only its worlds. You can also turn on automatic backups, which run while Shard is open.
- **Play with friends.** The **Friends** tab of a Java instance sets up [e4mc](https://modrinth.com/mod/e4mc), a free mod. You open your world to LAN, send the link and your friends join, with no ports to open. They need the same Minecraft version and the same mods.

## Horizon

[Horizon](https://github.com/horizon-rust/horizon) is a client for Minecraft: Java Edition written in Rust by another project. Shard installs it and opens it like any other instance, and Explore has a section with the mods, shaders and packs made for it. You need a Microsoft account that owns Java Edition, and regular Java mods don't work in it.

## For people who code

Every download includes `shard`, a command line with JSON output, and an MCP server, so that a script or an AI agent can create instances, install mods or run the Doctor: [command line and AI agents](docs/ai-agents.md).

To build the app you need a recent stable Rust. On Debian or Ubuntu:

```sh
sudo apt install build-essential pkg-config libfontconfig1-dev libxkbcommon-dev libwayland-dev libdbus-1-dev
cargo run --release -p shard-ui
```

Read [CONTRIBUTING.md](CONTRIBUTING.md) before you open a pull request.

## License

[GPL-3.0](LICENSE). Shard is not an official Minecraft product. It is not approved by or associated with Mojang or Microsoft.

<sub>The screenshots are from version 0.2, with sample data.</sub>
