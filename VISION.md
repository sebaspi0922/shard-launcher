# What Shard is for

Read this before you propose or build something. It says what Shard wants to be, what it leaves out and how to tell whether an idea fits. It is written for people and for the agents they work with.

What is planned, open or ruled out is in [Where Shard is going](docs/direction.md). How to build it and send a change is in [CONTRIBUTING.md](CONTRIBUTING.md).

## Purpose

Playing Minecraft can take one program for Java, another for Bedrock and a third for mods. When a mod breaks the game, the player is left with a log they can't read. Shard exists so that one launcher covers all of that.

**Mission.** Bring a player's Java and Bedrock games together in one launcher, and get them back into the game when something breaks.

**Vision.** Anyone can keep all their Minecraft in one place on Windows, Linux or macOS, try mods without risking their worlds, and understand what happened when the game closes.

## Who it is for

- **People who play**, with or without mods. They should not need to know what a loader, a JVM argument or a stack trace is. This is who the app's window is for.
- **People coming from another launcher**, who want to bring their instances and keep the old ones as they were.
- **People who automate**, through the `shard` command and the MCP server. They use the same core as the window.

When what they need pulls in different directions, the window stays simple and the detail goes to the command line.

## Principles

### All your Minecraft in one launcher

Java and Bedrock live in the same library, with the same way to create and open a game. [Bedrock](docs/bedrock.md) and [Horizon](docs/horizon.md), a Java client written in Rust, open through other programs, so they can't do everything a Java instance does. Show only what works in each one.

### A Doctor that repairs and doesn't accuse without proof

The [Doctor](docs/doctor-bench.md) says what happened, which mod caused it and what to do, and offers the fix when there is one. Naming an innocent mod is its worst mistake, worse than saying it isn't sure. That is why its tests count the innocent mods it blames, and fail if the number rises. A new rule needs a real crash whose cause someone confirmed.

### The player's worlds and data come first

A Doctor fix that touches the game's files makes a backup first, and if the backup fails it touches nothing. Undoing it doesn't change the worlds. Deleted instances spend 30 days in the trash, and importing copies without modifying the original. Between a faster way and one that can't lose a world, take the second.

### Light, and measured

The launcher runs next to a game that needs the machine's memory. Speed and memory claims come with a number, the machine and the way to repeat it. The [renderer choice](docs/renderers.md) is the model: the criterion was written before measuring.

### No accounts or servers of our own unless they are needed

Shard must open and start games even if nothing of ours is online. It uses the player's Microsoft account or an offline one, and keeps the keys in the system's keyring ([D3](docs/decisiones.md#d3--accounts-without-our-own-server-2026-10-11)). A feature that needs a server of ours has to show why it can't work without one. If it depends on someone else's service, the player is told before using it.

### A look of its own

Shard's default style is warm black with amber. Tone and space separate things before lines and boxes do, the content leads, and each state has one main button. A new screen should look like it was always there. Colors and sizes come from [`theme.slint`](ui/slint/theme.slint), today's screens are in [the screen gallery](docs/ux-todoterreno/README.md), and the method for design work is in [`no-ai-look-ui`](.claude/skills/no-ai-look-ui/SKILL.md).

### The best solution with the least complexity

- Find the root cause. A retry, a delay or a special case that hides the symptom is not a fix.
- Remove before adding. Look for what can be deleted, reused or simplified before writing something new.
- Measure before claiming that something is faster, lighter or more accurate.
- Every option, dependency and screen has to be maintained. Add one only when the problem can't be solved without it.

## What Shard is not

- **A way around Minecraft's rules.** Shard doesn't redistribute Mojang's files, accept the EULA for the player or create servers that let in people who didn't buy the game.
- **A social network or a store.** No profiles, rewards, rankings or partner news, and no telemetry.
- **A collection of every setting that exists.** If Shard can choose well, it chooses.
- **An AI product.** Agents can operate Shard, but the Doctor runs on the player's computer with fixed rules.

## Does an idea fit?

Answer these in the issue, in a sentence each:

1. **What problem does it solve for someone who plays, and how do you know it happens?**
2. **Does it belong in the launcher?** Maybe a mod, the game or something Shard already has solves it.
3. **Does it work without an account or a server of ours?**
4. **What happens to the player's worlds and files if it fails halfway?**
5. **What is the smallest version that solves it, and what could be removed instead?**
6. **Would it look and read like the rest of Shard?**

A weak answer to 1 or 2 means it probably doesn't fit. A weak answer to the others means the approach has to change before there is code.

| Idea | Fit? | Why |
|---|---|---|
| Set up e4mc in one click, to play in your world with friends ([#465](https://github.com/sebaspi0922/shard-launcher/pull/465)) | Yes | It solves a common need with a free mod that already exists. No server of ours, and the player sees what it implies before installing it. |
| Without a CurseForge key, search Java content only in Modrinth ([#115](https://github.com/sebaspi0922/shard-launcher/pull/115)) | Yes | It takes away an option that couldn't work. It comes back when the player adds a key. |
| A switch for Discord Rich Presence ([#370](https://github.com/sebaspi0922/shard-launcher/pull/370)) | No | It was in Settings and did nothing. It was removed. |
| Draw the window with Skia by default ([D9](docs/decisiones.md#d9--default-slint-renderer-software-2026-12-04)) | No | It measured about the same speed as the current renderer, with almost three times the memory and one more dependency. |
| A Shard account ([#11](https://github.com/sebaspi0922/shard-launcher/pull/11)) | No | It needed a server of ours to do what Microsoft and offline accounts already cover. It was taken out of the app. |

An idea that doesn't fit today can come back with new information: a real case, a measurement or a simpler way.
