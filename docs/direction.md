# Where Shard is going

What has been decided and still needs doing, what is still being discussed, and what was ruled out. Read [what Shard is for](../VISION.md) first: it explains the principles behind each choice.

Nothing here has a date, and being on the list doesn't reserve the work or approve a design. Before you start, look at the [open pull requests](https://github.com/sebaspi0922/shard-launcher/pulls), open an [issue](https://github.com/sebaspi0922/shard-launcher/issues) with your approach and wait for a yes, as [CONTRIBUTING.md](../CONTRIBUTING.md) explains.

## Decided, not finished

Known bugs are not on this page: they are in the [open issues](https://github.com/sebaspi0922/shard-launcher/issues). For something small to start with, see [Ideas for a first change](../CONTRIBUTING.md#ideas-for-a-first-change).

### Try the beta on real computers

- **Why:** the CI can't check that a real game opens and plays well. Bedrock and Horizon also depend on other programs.
- **Direction:** play with [the latest beta](https://github.com/sebaspi0922/shard-launcher/releases), above all Bedrock and Horizon on Windows, and report your system, what you did and what happened. See [Bedrock](bedrock.md) and [Horizon](horizon.md).

### Never lose a world, a setting or a backup

- **Why:** a full disk, a cut download or two copies of Shard open at once must not cost the player anything.
- **Direction:** write a file completely before it replaces the good one, and check what happens if Shard closes halfway. If you find a way to lose data, [report it](https://github.com/sebaspi0922/shard-launcher/issues) with the steps to repeat it. A fix comes with a test that fails without it.

### Doctor fixes that get the player back into the game

- **Why:** naming the right mod is not enough if the game still doesn't open after the fix.
- **Direction:** judge a fix by whether the game opens afterwards. What helps most is a real crash with a confirmed cause, added as a case to [the bench](doctor-bench.md#real-crashes-corpus). A rule that finds more causes but blames more innocent mods is not accepted. Look at [what is open about the Doctor](https://github.com/sebaspi0922/shard-launcher/issues?q=is%3Aopen+Doctor+in%3Atitle) first.

### The system's own window buttons on macOS

- **Why:** with Shard's own buttons, the green button and full screen in its own space don't work.
- **Direction:** native frame only on macOS; Windows and Linux stay as they are. It is written in [#543](https://github.com/sebaspi0922/shard-launcher/pull/543) and needs someone to look at it on a real Mac.

### A `.deb` package for Debian and Ubuntu

- **Why:** people on these systems expect to install, update and remove an app with the system's tools. It is planned for after 0.2.0.
- **Direction:** it installs the app with its icon and menu entry, and the `shard` command, and declares its dependencies. Removing it leaves the player's data alone. The app's updater must not replace files of a system package: today [it only replaces the AppImage](../core/src/update.rs), but it doesn't know the `.deb` yet, so it needs its own kind there and in the release files. Try it on a clean Debian and a clean Ubuntu.

### Let the owner of a world accept offline accounts

- **Why:** Minecraft checks with Mojang the account of whoever joins, so today a friend with an offline account can't get in. A server's owner can already choose this in Minecraft; Shard should give the same choice to whoever opens a world or invites.
- **Direction:** it is planned for after 0.2. It is off by default and the owner of the world turns it on. Before that, the app explains what it means: without Mojang's check, someone can join with another player's name.
- **Before any code:** how to do it is still being researched. Two things need an answer first: how to stop someone from passing as another player, and how each player keeps their inventory and progress, because Minecraft identifies players in a different way without that check.

### Finish moving the repository to English

- **Why:** anyone should be able to follow the code and the decisions.
- **Direction:** the comments and design notes still in Spanish go in [one dedicated pull request](../CONTRIBUTING.md#language), without mixing in other changes.

## Open: help decide

These have no answer yet. A real case, a test or a comparison helps more than code.

### How should Shard help friends play together?

Today the **Friends** tab sets up e4mc for a Java world, and an experimental server for Vanilla and Fabric can be run from the command line. [D10](decisiones.md#d10--playing-with-friends-third-party-services-eula-and-secrets-2026-12-19) covers how those use other people's services.

A player asked to see which friends are online, invite them, have them receive the invitation and join the world from there. The options below cover different parts of that, and none has been chosen. Whichever it is, people with offline accounts must be able to use it too:

| Option | In favor | Against |
|---|---|---|
| Improve what exists: paste a friend's link and Shard opens the right version in their world | No accounts and no server of ours | The link still has to be sent through another app, and e4mc is run by one person |
| Add a friends list without accounts: a code, a key kept on each computer and a notice when a world is open | No need to send the link every time | The notice has to travel through some service, and it is more to maintain |
| Add a friends list with accounts and a server | Friends and notices on any computer | Personal data, moderation and a server to keep online, which goes against [D3](decisiones.md#d3--accounts-without-our-own-server-2026-10-11) |
| Finish the player's own server: screens in the app and a public address through playit | Friends can join when the owner isn't playing | It uses the player's computer, and playit needs an account and a protocol without public documentation |

The first thing to find out is where people get stuck today. If you play with a friend using the Friends tab, tell us in an issue what worked and what didn't.

The research is in [Playing with friends](jugar-con-amigos.md) and [Hosting](hosting.md). Their step-by-step plans are not approved work: ask before starting one.

### Should instances move between computers?

The [first plan](plan.md#h5--services-on-the-home-server-optional) had synchronized and shared instances as optional services. What has to be answered is whether it can be done without a server of ours, and what happens when both computers changed the same world.

### Which Horizon features come next?

There is a [list ordered by what a player would notice](ux-todoterreno/horizon-parity.md#next-if-wanted-what-a-player-notices-first), such as opening a world directly or turning off mods that were withdrawn. If you play Horizon, say which one you miss and when. Each one also needs Horizon itself to support it.

### Does each Bedrock instance need its own profile on Linux?

Today they share BedrockOnLinux's default profile, with its account and worlds. Separating them means signing in again for each one, so it was [left for later](bedrock.md#linux-bedrockonlinux). A clear case for it would help.

### Should there be Flatpak and Arch packages?

Both existed for the old interface and left with it in [#376](https://github.com/sebaspi0922/shard-launcher/pull/376). Nobody has confirmed that they are coming back. It would help to know who would use them instead of the AppImage, where they would be published and who would keep them up to date. A Flatpak repository of our own was [ruled out](decisiones.md#d8--signed-updates-from-github-releases-2026-10-12-revised-2026-11-28).

### Should there be a light style?

The [first design](ui.md#4-visual-system-own) left it for later. It would need a proposal that still looks like Shard, and every screen would have to pass the contrast tests. Start with images, not code.

## Ruled out

Please don't open a pull request for one of these. If you have new information, bring it in an issue.

| What | Why | Where |
|---|---|---|
| An account of our own | Shard must work without a server of ours. Microsoft and offline accounts are enough. | [D3](decisiones.md#d3--accounts-without-our-own-server-2026-10-11), [#11](https://github.com/sebaspi0922/shard-launcher/pull/11) |
| Rewards, rankings, a store, partner news or telemetry | Left out of the scope from the start. | [Architecture](arquitectura.md#1-scope) |
| An interface on the system's web view, or going back to Flutter | The web view behaves differently on each system. Slint used less memory and opened faster than Flutter when both were measured. | [D1](decisiones.md#d1--stack-2026-10-11-revised-2026-12-19), [measurements](slint/medicion-f0/resumen.md) |
| Skia or femtovg as the default renderer | Skia tied with the current one and used almost three times the memory. femtovg dropped frames when changing page. | [D9](decisiones.md#d9--default-slint-renderer-software-2026-12-04) |
| The Discord switch | It was saved and did nothing. | [#370](https://github.com/sebaspi0922/shard-launcher/pull/370) |
| Shipping or mirroring Minecraft, its servers, e4mc or playit | Their terms or the project's rules don't allow it. They come from the official source. | [Playing with friends](jugar-con-amigos.md#what-is-not-done), [Bedrock](bedrock.md#what-shard-never-does) |
| Accepting Minecraft's EULA for the player | It is the person's decision. An agent can't accept it either. | [D10](decisiones.md#d10--playing-with-friends-third-party-services-eula-and-secrets-2026-12-19) |
| Opening router ports or changing the firewall | The aim is to play without exposing the computer that way. | [Playing with friends](jugar-con-amigos.md#what-is-not-done) |
| Modifying Bedrock or injecting code into it | Shard opens the game; it doesn't change it. | [Bedrock](bedrock.md#what-shard-never-does) |
| Horizon's native mods | They run with the player's permissions and no isolation. | [Horizon parity](ux-todoterreno/horizon-parity.md#left-out-on-purpose) |
