# 300 modpacks

Installs 300 popular modpacks of Modrinth with Shard, opens each one, creates a world, enters and stays
for a minute. The packs are not touched: it is what happens to a person who installs them. This page,
`plan.json` and the programs were written before the first result.

## The sample

`plan.json`, written once by `select_packs.py` on GitHub Actions on 25 December 2026: the most downloaded
packs of each group of loader and Minecraft version, with the quotas of `modpack-lab` times three, each
with its exact version, SHA-1 and SHA-512. The 60 packs of the first marathon are left out. 40 of the 300
(`listed_before`) had been in the list of `modpack-lab`, and were never opened.

In each group, by the hash of the name, two of every three are to work (200) and one is for the final
measure (100). The list does not change. Nobody opens the results of the final ones until there is
nothing left to correct, and nothing is corrected afterwards. 30 packs (20 and 10) also run on Windows.

## What is asked of each pack

| Step | It counts when |
|---|---|
| Installs | `shard modpack install` and the preparation of the launch end well. The files are compared one by one with the index of the pack |
| Reaches the menu | The game shows a screen where a player can choose, without an error screen of the loader |
| Enters a world | A new world is created with the buttons of the game and the player is in it |
| Stays | One minute later the player is still inside and the game answers |

A **success** is the four of them. A pack is opened until two tries agree, three times at most: one
success and it is over, and a failure needs another failure. A pack that fails once and then goes well
twice counts as good, and is written down as unsteady.

`lab_lost` is not a failure of the pack: the lab did not find how to create a world in a menu that the
pack changed. Those packs are counted apart, never as good.

**Accused without fault:** a pack that succeeds and where the Doctor has a warning or an error that names
an installed mod, or would change it. Notes (`info`) do not count.

**A failure** gets, in this order, up to three rounds of `shard doctor --auto`, and from a clean copy one try
with 8 GB, only to know whether memory was the reason.

## How it looks and clicks

Until the menu, nothing is in the game. Then a small Java agent (`probe/`) enters the open process with the
attach mechanism of Java. It reads which screen is shown and where its buttons are, and writes it down.
The clicks are made outside with the mouse. It knows six public class names and no table of names. In a menu
with no button for one player, it opens the list of worlds itself, and `worlds_opened_by_lab` says so.
The lab closes notices, and never accepts terms of anybody.

## Whose fault

By evidence, never by impression:

- **Shard:** what is on the disk or in the command is not what the pack or the game asks for, or another
  launcher would open it with the same files.
- **Doctor:** it accuses someone in a good pack, or its answer about a failure is wrong.
- **Pack:** the same files fail for a reason of their own: a missing dependency, a mod that crashes.
- **Lab:** the virtual screen, drawing with the processor, the memory of the machine, the network or the hands.

## Limits of the machine

4 processors, 16 GB, no graphics card (Mesa), Shard's default memory, no sound card. Java is the Temurin that
GitHub's machine already has (8, 17, 21 and 25), because the API of Adoptium has been closed since before this
lab: a download of Java is not part of what is measured.

At most 8 machines at once. Before each pack, if other work of the repository waits for a machine or a
release is being made, only 2 go on.

## Run it

A push to `lab/modpacks-300` that changes `lab.json` runs what it says. Then:

```sh
python3 -I tools/modpacks-300/results.py fetch <run id> <folder>
python3 -I tools/modpacks-300/summary.py <folder>/<tag>-linux --half work --packs
```

The logs, without names or personal paths, travel as text in the log of each job. Nothing of Mojang, of the
mods or of the packs is uploaded anywhere.

## Decided while trying the lab, before the first pack of the sample

- Six known packs of the first marathon served to try the lab, never one of the 300.
- If the mouse of the virtual screen does not reach a button twice, the same click is given to the screen from
  inside, and `pressed_inside` says so.
- A world is waited for 12 minutes, the menu for 15.
- The version measured in the work half is `7cbb9e49` of `main`, which already has the 13 corrections of the
  first marathon, the second source of Java (#690) and the six pull requests #692 to #697 of the Doctor.

## Corrected in the lab during the work half

A pack that the lab lost or closed is repeated with the corrected lab, and only that result counts. The final
half is played once, with the lab as it ends here.

- The machine lacked `libopengl0`, a library that desktops have and that a mod opens by itself.
- Some mods ask for OpenGL 4.6 and Mesa says 4.5. If a game does not open its window for that (GLFW error
  65543) or closes because a shader is of that version, it is tried again with Mesa saying 4.6, and only those tries count (`opengl_46` in the result).
- Minecraft 26 asks for an sRGB window, which the virtual screen does not have: SDL is told not to insist.
- A map brings its own world and can refuse a new one. If the new one fails, that start opens the world of the
  pack from a clean copy (`own_world`).
- The button to go on after the warnings of NeoForge is known in every language of the loader, not only English.
- "Preparing for world creation" can take longer than the 25 seconds after which the lab left a screen that it did
  not know. It is waited for 5 minutes; before, a big pack could end with two worlds being read at once.
- The screen of Not Enough Crashes is a game that crashed, not a menu that the lab does not understand.
- Of a long log, also the first errors of the middle are kept.
- The machine had no theme of cursors, which every desktop has and names.
- If a game closes inside GLFW on Linux, or with its stack smashed, one more try is made with the next version of that library
  (`with_newer_glfw`). Like the one with 8 GB, it tells the reason and does not count.
- Mods keep other screens in the object of the game. The probe reads the field of the game itself; before, a player
  who was already walking could count as still waiting for the world.
- FancyMenu moves the buttons without changing their fields: the probe asks the button where it is. Before,
  half of the packs with it needed the lab to open the list of worlds.
- A mod can load a second copy of the classes of the game that never runs: the probe takes the one that runs.
- The Windows machine has no Vulkan: the loader of LunarG and the driver of Mesa are added.
- A mod can finish its own installation in the first start and ask to open the game again. After the failed
  tries, which always start from a clean copy, the game is opened once more as it was left; if that one enters
  the world, the pack counts as good (`again` in the result).
- Windows that a mod leaves open after its game are closed before the next pack.
- The probe could not enter three games. Its class had no package, like the classes of Minecraft, which are signed,
  and Java refuses a class without a signature among them. It has a package of its own now.
