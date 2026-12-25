# Getting started with Shard

## Install

Download the package for your system from [Releases](https://github.com/sebaspi0922/shard-launcher/releases). In the file names, `<v>` is the version.

| System | What to do |
| --- | --- |
| Linux x86_64 | Make `Shard-<v>-linux-x86_64.AppImage` executable and open it. You can also extract `Shard-<v>-linux-x86_64.tar.gz` and run `shard-ui`. |
| Windows x86_64 | Open `Shard-<v>-windows-x86_64-setup.exe`. The installer works without administrator rights. For the portable version, extract `Shard-<v>-windows-x86_64.zip` and open `shard-ui.exe`. If [SmartScreen](releases.md#windows-smartscreen) shows up, check where the file came from before you choose **More info → Run anyway**. |
| macOS Intel or Apple Silicon | Open `Shard-<v>-macos-universal.dmg` and drag Shard to Applications. If [Gatekeeper](releases.md#macos-gatekeeper) blocks the first start, on macOS 15 or later look for **Open Anyway** in **System Settings → Privacy & Security**. Up to macOS 14, right-click Shard and choose **Open** twice. |

### Debian and Ubuntu

On Debian 12, Ubuntu 22.04 or anything newer you can install Shard as a system package. Download `Shard-<v>-linux-x86_64.deb` and, in the folder where it is, run:

```sh
sudo apt install ./Shard-<v>-linux-x86_64.deb
```

It adds Shard to the applications menu and the `shard` command to the terminal. When there is a new version, Shard tells you and gives you the command, with a **Copy** button: it is the same one with the new file. If Shard is open, close it and open it again afterwards.

To uninstall it, run `sudo apt remove shard-launcher`. Your instances, worlds and settings stay in `~/.local/share/shard`; delete that folder yourself if you don't want them any more.

### Fedora

On Fedora 44 or newer, download `Shard-<v>-linux-x86_64.rpm` and, in the folder where it is, run:

```sh
sudo dnf install ./Shard-<v>-linux-x86_64.rpm
```

The rest is as on Debian: the menu, the `shard` command, and the notice with its command when there is a new version. To uninstall it, run `sudo dnf remove shard-launcher`. Your instances, worlds and settings stay in `~/.local/share/shard`.

<!-- HOLD: Linux repositories. Hidden until they are on: docs/linux-repo.md#turn-them-on

### Update it with the system: Debian, Ubuntu and Fedora

With our repository, new versions of Shard come with the rest of the updates of the system. Add it and install Shard on Debian 12, Ubuntu 22.04 or anything newer:

```sh
sudo wget -O /etc/apt/sources.list.d/shard-launcher.sources https://packages.shardlauncher.com/shard-launcher.sources
sudo apt update
sudo apt install shard-launcher
```

On Fedora 44 or newer:

```sh
sudo curl -fLo /etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher https://packages.shardlauncher.com/shard-launcher.asc
sudo curl -fLo /etc/yum.repos.d/shard-launcher.repo https://packages.shardlauncher.com/shard-launcher.repo
sudo dnf install shard-launcher
```

The first time, dnf asks whether to trust the key of Shard. If you already had the `.deb` or the `.rpm`, do the same: you don't have to remove it. From then on, `sudo apt upgrade` or `sudo dnf upgrade` brings the new versions, and so does the system's software app. Updates that Debian and Ubuntu install on their own, without you, only cover their own packages.

| To… | Debian, Ubuntu | Fedora |
| --- | --- | --- |
| See the versions there are (the last five) | `apt list -a shard-launcher` | `dnf list --showduplicates shard-launcher` |
| Go back to one | `sudo apt install shard-launcher=<v>` | `sudo dnf downgrade shard-launcher-<v>` |
| Stay on it | `sudo apt-mark hold shard-launcher` | `sudo dnf versionlock add shard-launcher` |
| Update again | `sudo apt-mark unhold shard-launcher` | `sudo dnf versionlock delete shard-launcher` |
| Remove Shard | `sudo apt purge shard-launcher` | `sudo dnf remove shard-launcher` |
| Remove the repository | `sudo rm -f /etc/apt/sources.list.d/shard-launcher.sources` | `sudo rm -f /etc/yum.repos.d/shard-launcher.repo /etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher` |

None of this touches your instances, worlds and settings, which stay in `~/.local/share/shard`.

After moving to a new Ubuntu version, repeat the first command: the upgrade turns off the repositories that are not Ubuntu's. On Fedora, if no new versions come after going back to an older one, repeat the two `curl` commands.

HOLD ends -->

## Create your first instance

1. In the setup assistant, pick the language and press **Get started**. If it finds another launcher and you'd rather start from scratch, press **Not now**.
2. Add an account. For single player, an offline account is enough. For servers that verify accounts, use Microsoft. Press **Next** and then **Go to Shard**.
3. Open **Instances → New instance**. Type a name, for example `Forest`, and pick the Minecraft version.
4. To start without mods, choose **Vanilla** under **Loader** and press **Create**. On the instance card, press **Play**.

To use **Fabric**, select it under **Loader**, as in this example (the screenshot shows the Spanish UI).

![New instance with Minecraft 1.21.5 and Fabric](capturas/guia/crear.webp)

## Use the keyboard

- **Tab** moves to the active option of the rail or the tabs. **↑** and **↓** switch sections in the rail. **←** and **→** switch tabs. **Home** and **End** go to the first and last one.
- In lists, press **Tab** to enter and use the arrows to move through the cards or rows. **Enter** opens the selection. In **Instances**, press **Tab** from a card to reach **Play**.

## Use the Doctor when the game closes

Open the instance and choose **More options (…) → Diagnose**. The Doctor reads the logs, the mods and the settings. Read the proposal before you press **Apply**. In the screenshot, for example, it would disable `sodium-extra`.

**Review fixes** prepares a plan. Read the actions. If you decide to apply them, Shard first saves a copy of the instance. **Undo** puts back the mods and settings from that copy. Worlds are not touched. If you changed the Minecraft version or loader after the fix, Undo does nothing: those mods were for the other version.

![Doctor report with diagnoses and proposed fixes](capturas/guia/doctor.webp)

## Try Horizon

Horizon is a Minecraft client written in Rust. It brings its own version of the game. To play you need a Microsoft account that owns Minecraft: Java Edition.

In **New instance**, choose **Horizon** as the loader. Under **Build**, choose an installed build or **Latest**. It supports resource packs and `.hshader` shaders. Java mods don't work with it.

## Use the terminal and MCP

All seven packages include `shard`. Only the `.deb` and the `.rpm` add it to the PATH: for the others, see [where the executable is](releases.md#the-cli). Once you have it on the PATH, try these commands with an instance named `Forest`.

```sh
shard --help
shard instance list
shard doctor Forest
shard --json instance list
```

`shard doctor` takes the instance's name or its id. To process the results from a program, use [`--json`](cli-json.md).

In your MCP client, set `shard` as the command and `mcp` as its only argument. If the client can't find the executable, give the full path. The MCP server talks over standard input and output (stdio). Ask the client to list your instances with `list_instances`. It can then pass one of the ids to `diagnose` in the `instance` field.
