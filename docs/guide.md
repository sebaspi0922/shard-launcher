# Getting started with Shard

Shard keeps all your Minecraft in one launcher: Java and Bedrock, with mods, modpacks and shaders, and a Doctor for when the game crashes. This guide takes you from the download to your first game.

## Install

Download the package for your system from [Releases](https://github.com/sebaspi0922/shard-launcher/releases). In the file names, `<v>` is the version.

| System | What to do |
| --- | --- |
| Linux x86_64 | Make `Shard-<v>-linux-x86_64.AppImage` executable and open it. You can also extract `Shard-<v>-linux-x86_64.tar.gz` and run `shard-ui`. |
| Windows x86_64 | Open `Shard-<v>-windows-x86_64-setup.exe`. The installer works without administrator rights. For the portable version, extract `Shard-<v>-windows-x86_64.zip` and open `shard-ui.exe`. The first time, Windows may show a warning because Shard doesn't have an official signature yet. If you got the file from that page, choose **More info → Run anyway** ([details](releases.md#windows-smartscreen)). |
| macOS Intel or Apple Silicon | Open `Shard-<v>-macos-universal.dmg` and drag Shard to Applications. The first time, on macOS 15 or later, try to open it once and then press **Open Anyway** in **System Settings → Privacy & Security**. Up to macOS 14, right-click Shard and choose **Open** twice ([details](releases.md#macos-gatekeeper)). |

### Debian and Ubuntu

On Debian 12, Ubuntu 22.04 or anything newer you can install Shard as a system package. Download `Shard-<v>-linux-x86_64.deb` and, in the folder where it is, run:

```sh
sudo apt install ./Shard-<v>-linux-x86_64.deb
```

It adds Shard to the applications menu and the `shard` command to the terminal. When there is a new version, Shard tells you and gives you the command, with a **Copy** button: it is the same one with the new file. If Shard is open, close it and open it again afterwards.

To uninstall it, run `sudo apt remove shard-launcher`. Your instances, worlds and settings stay in `~/.local/share/shard`; delete that folder yourself if you don't want them any more.

## Create your first instance

1. In the setup assistant, pick the language (German, English, Spanish, French, Italian, Polish, Brazilian Portuguese or Russian; you can change it later in **Settings › General**) and press **Get started**. If it finds another launcher and you'd rather start from scratch, press **Not now**.
2. Add an account. For single player, an offline account is enough. For servers that verify accounts, use Microsoft. Press **Next** and then **Go to Home**.
3. Open **Instances → New instance** and choose **Java**. Type a name, for example `Forest`, and pick the Minecraft version.
4. To start without mods, choose **Vanilla** under **Loader** and press **Create**. On the instance card, press **Play**.

To bring the instances you have in CurseForge, Modrinth App, Prism Launcher, PolyMC, MultiMC, ATLauncher or Roxy, use the same assistant or **Instances → Import**. You see what would be copied first, and the originals stay as they are.

To use **Fabric**, select it under **Loader**, as in this example.

![New Java instance with Minecraft 1.21.5 and Fabric](screenshots/create.webp)

For **Bedrock**, choose that card instead. Shard opens it with another program, which depends on your system: see [Bedrock](bedrock.md). On Linux, if the game opened without signing in, press **Sign in to Xbox** on the instance.

## Use the keyboard

- **Tab** moves to the active option of the rail or the tabs. **↑** and **↓** switch sections in the rail. **←** and **→** switch tabs. **Home** and **End** go to the first and last one.
- In lists, press **Tab** to enter and use the arrows to move through the cards or rows. **Enter** opens the selection. In **Instances**, press **Tab** from a card to reach **Play**.

## Go to a new Minecraft with your mods

When there is a new Minecraft for an instance with mods, its page shows **Upgrade to the new version**. Before it changes anything, Shard lists what happens to the mods of the modpack and to the ones you added, starting with those that have no version yet. You can wait, or go on without them: they stay in the instance, turned off, and the same button turns them on when their version is out. If the modpack itself is not out yet, it is better to wait.

Then Shard downloads everything, makes a backup and changes it all at once. The settings you changed stay. If something goes wrong, restore that backup in **Backups**. **Change version** only changes Minecraft and the loader.

## Use the Doctor when the game closes

When a Java game crashes, press **Diagnose** in the notice. You can also open the instance and choose **More options (…) → Diagnose**. The Doctor reads the logs, the mods and the settings. Read the proposal before you press **Apply**. In the screenshot, for example, a mod needs `fabric-language-kotlin` and the Doctor would install it.

If a Java game freezes after you entered a world and you close it with **Stop**, press **Did it freeze?** in the notice that appears for 30 seconds. The Doctor then checks the mods again as if you had not played. If Shard had to force the game to close, it already knows and does not ask.

**Review fixes** prepares a plan. Read the actions. If you decide to apply them, Shard first saves a copy of the instance. **Undo** puts back the mods and settings from that copy. Worlds are not touched. Use it before you change the Minecraft version or loader: after that, those mods are for the other version and Undo leaves everything as it is.

![Doctor report: a missing dependency, the line from the log and the fix](screenshots/doctor.webp)

## See your world in 3D

Open a Java instance, go to **Worlds**, choose a world and press **View in 3D**. It opens in your browser and starts where you left off. Drag to move, use the wheel to go from the map to 3D, and drag with the right button to turn. **Night** makes it dark, so you can see where light is missing.

- It only shows the overworld, with flat colors chosen to look like the blocks and drawings made for Shard, not the game's textures. Blocks from mods come out gray.
- With the game open you see what it has saved so far. To see the latest, press **View in 3D** again.
- The address only works on your computer and while the page is open. A few minutes after you close it, or if you close Shard, it stops working: press **View in 3D** again.
- Worlds from before Minecraft 1.13 can't be viewed.

## Play in a friend's world

For Java worlds. Everyone needs a Microsoft account that owns Minecraft.

**Whose world it is:** open the instance, go to **Friends** and press **Set up for friends**. Shard installs e4mc, a free mod, and says what that means first. Open the game, enter your world and press **Esc → Open to LAN**. The link shows up in **Friends**: press **Copy invite** and send it. It changes every time you open the world.

**Who joins:** in **Servers → Join a friend**, paste the invite and press **Join**. Shard opens the game in the version of that world and goes into it. If you don't have that version, press **Set up and join**. If the world has mods you don't have, Shard says which ones, and you add them yourself.

If your friend doesn't use Shard, send them only the address: press **…** next to **Copy invite** and then **Copy only the address**. They add it in **Multiplayer → Add Server**.

## Try Horizon

Horizon is a client for Minecraft: Java Edition written in Rust by [another project](https://github.com/horizon-rust/horizon). It brings its own version of the game. To play you need a Microsoft account that owns Minecraft: Java Edition.

In **New instance**, choose **Horizon**. Under **Build**, choose an installed build or **Latest**. In **Explore** you'll find the mods, shaders, resource packs and datapacks that work with it. Regular Java mods don't.

The build decides the version of Minecraft. When there is a newer one, open the instance and choose **… → Update loader to …**. Shard makes a backup first.

## Import from CurseForge, Modrinth App, Prism, PolyMC, MultiMC or ATLauncher

In the window, open **Instances → Import**. Shard shows the launchers it finds. If yours is missing, press the button to choose its folder. From the terminal:

```sh
shard import curseforge
shard import modrinth-app
shard import prism                          # Prism, PolyMC or MultiMC
shard import atlauncher /path/to/ATLauncher
```

Shard copies your instances: the other launcher stays as it was. They keep the memory and Java arguments you set on each one, and the ones from CurseForge, Modrinth App and Prism also keep their playtime.

From CurseForge and Modrinth App:

- You don't need a CurseForge key or an internet connection to import: the mods are already on your computer. Minecraft itself is downloaded when you press **Play**.
- An instance that was still installing is listed and not copied. Finish it in its app and import again.
- The memory and Java arguments come only if you set them on that instance. The ones you set for the whole app don't.
- Shard doesn't bring the Java you chose, environment variables, launch commands or your accounts. For the variables and commands of Modrinth App, it tells you which instance had them.
- Both apps can be open while you import, but close the game: a world that is being saved could be copied halfway.

The `shard` command comes with every download, but you have to [add it to the PATH or use its full path](releases.md#the-cli). With the AppImage it is `./Shard-….AppImage --cli import prism`. If it doesn't find your launcher, add its folder at the end. With `--dry-run` it only shows what it would copy.

## Use the terminal and MCP

All six packages include `shard`. Only the `.deb` adds it to the PATH: for the others, see [where the executable is](releases.md#the-cli). Once you have it on the PATH, try these commands with an instance named `Forest`.

```sh
shard --help
shard instance list
shard doctor Forest
shard --json instance list
```

`shard doctor` takes the instance's name or its id. To process the results from a program, use [`--json`](cli-json.md).

In your MCP client, set `shard` as the command and `mcp` as its only argument. If the client can't find the executable, give the full path. The MCP server talks over standard input and output (stdio). Ask the client to list your instances with `list_instances`. It can then pass one of the ids to `diagnose` in the `instance` field.
