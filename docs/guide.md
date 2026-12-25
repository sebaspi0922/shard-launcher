# Getting started with Shard

## Install

Download the package for your system from [Releases](https://github.com/sebaspi0922/shard-launcher/releases). In the file names, `<v>` is the version.

| System | What to do |
| --- | --- |
| Linux x86_64 | Make `Shard-<v>-linux-x86_64.AppImage` executable and open it. You can also extract `Shard-<v>-linux-x86_64.tar.gz` and run `shard-ui`. |
| Windows x86_64 | Open `Shard-<v>-windows-x86_64-setup.exe`. The installer works without administrator rights. For the portable version, extract `Shard-<v>-windows-x86_64.zip` and open `shard-ui.exe`. If [SmartScreen](releases.md#windows-smartscreen) shows up, check where the file came from before you choose **More info → Run anyway**. |
| macOS Intel or Apple Silicon | Open `Shard-<v>-macos-universal.dmg` and drag Shard to Applications. If [Gatekeeper](releases.md#macos-gatekeeper) blocks the first start, on macOS 15 or later look for **Open Anyway** in **System Settings → Privacy & Security**. Up to macOS 14, right-click Shard and choose **Open** twice. |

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

## Play in a friend's world

For Java worlds. Everyone needs a Microsoft account that owns Minecraft.

**Whose world it is:** open the instance, go to **Friends** and press **Set up for friends**. Shard installs e4mc, a free mod, and says what that means first. Open the game, enter your world and press **Esc → Open to LAN**. The link shows up in **Friends**: press **Copy invite** and send it. It changes every time you open the world.

**Who joins:** in **Servers → Join a friend**, paste the invite and press **Join**. Shard opens the game in the version of that world and goes into it. If you don't have that version, press **Set up and join**. If the world has mods you don't have, Shard says which ones, and you add them yourself.

If your friend doesn't use Shard, send them only the address: press **…** next to **Copy invite** and then **Copy only the address**. They add it in **Multiplayer → Add Server**.

## Try Horizon

Horizon is a Minecraft client written in Rust. It brings its own version of the game. To play you need a Microsoft account that owns Minecraft: Java Edition.

In **New instance**, choose **Horizon** as the loader. Under **Build**, choose an installed build or **Latest**. It supports resource packs and `.hshader` shaders. Java mods don't work with it.

## Use the terminal and MCP

All five packages include `shard`. None of them adds it to the PATH: see [where the executable is](releases.md#the-cli). If you already have it on the PATH, try these commands with an instance named `Forest`.

```sh
shard --help
shard instance list
shard doctor Forest
shard --json instance list
```

`shard doctor` takes the instance's name or its id. To process the results from a program, use [`--json`](cli-json.md).

In your MCP client, set `shard` as the command and `mcp` as its only argument. If the client can't find the executable, give the full path. The MCP server talks over standard input and output (stdio). Ask the client to list your instances with `list_instances`. It can then pass one of the ids to `diagnose` in the `instance` field.
