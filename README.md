<div align="center">

<img src="ui/img/shard-512.png" alt="Shard" width="112">

# Shard

**A native Minecraft launcher that tells you which mod broke your game.**

[Website](https://shardlauncher.com) · [Download](#download) · [User guide](docs/guide.md) · [Report a bug](https://github.com/sebaspi0922/shard-launcher/issues)

[![Latest release](https://img.shields.io/github/v/release/sebaspi0922/shard-launcher?style=flat-square&label=release&color=F9AE24)](https://github.com/sebaspi0922/shard-launcher/releases/latest)
[![License: GPL-3.0](https://img.shields.io/github/license/sebaspi0922/shard-launcher?style=flat-square&label=license&color=555)](LICENSE)

**English** · [Español](README.es.md)

<img src="docs/screenshots/home.webp" alt="Shard home screen: the last instance played, recent instances and servers" width="860">

</div>

## Download

| System | Package |
| --- | --- |
| **Windows** (x86_64) | [Installer or portable ZIP](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| **Linux** (x86_64) | [AppImage or `.tar.gz`](https://github.com/sebaspi0922/shard-launcher/releases/latest) |
| **macOS** (Intel, Apple Silicon) | [Universal DMG](https://github.com/sebaspi0922/shard-launcher/releases/latest) |

Windows and macOS warn you the first time you open Shard, because it has no paid code-signing certificate. The [guide](docs/guide.md#install) shows what to do, and every file has a [checksum and a signature](docs/releases.md) you can check.

Want to try what comes next? The betas are in [Releases](https://github.com/sebaspi0922/shard-launcher/releases).

## Features

- **Instances** with Fabric, Quilt, Forge or NeoForge. Shard downloads the right Java for each one.
- **Mods, modpacks, resource packs and shaders** from Modrinth and CurseForge, inside the app.
- **The Doctor** finds the cause of a crash and offers a fix you can undo.
- **Backups** of your worlds, or of the whole instance.
- **Import** from Prism Launcher, MultiMC, the official launcher and others.
- **Accounts**: Microsoft and offline.
- **Bedrock and Horizon** next to your Java instances (0.2 beta).
- **Native**: Rust and Slint, with no browser inside.

### When the game crashes

The Doctor reads the logs, names the mod behind the crash and shows the line that proves it. If you accept the fix, Shard saves a copy first.

<p align="center"><img src="docs/screenshots/doctor.webp" alt="The Doctor explaining a crash and offering a fix" width="760"></p>

### Everything in one place

<p align="center">
<img src="docs/screenshots/instances.webp" alt="Instances" width="49%">
<img src="docs/screenshots/content.webp" alt="Mods of an instance" width="49%">
</p>

<p align="center"><sub>Screenshots from the upcoming 0.2, with sample data.</sub></p>

## Command line

Every package includes `shard`, a command line with JSON output, and an MCP server. See [Command line and AI agents](docs/ai-agents.md).

## Building

You need a recent stable Rust. On Debian or Ubuntu, install these packages first:

```sh
sudo apt install pkg-config libfontconfig1-dev libxkbcommon-dev libwayland-dev libdbus-1-dev
cargo run --release -p shard-ui
```

## Contributing

Bug reports and ideas are welcome in [Issues](https://github.com/sebaspi0922/shard-launcher/issues). Read [CONTRIBUTING.md](CONTRIBUTING.md) before you open a pull request.

## License

[GPL-3.0](LICENSE).

Shard is not an official Minecraft product. It is not approved by or associated with Mojang or Microsoft.
