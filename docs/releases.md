# Releases

How a version gets published and what people who download it see. The underlying decision is D8 (`docs/decisiones.md`).

## Packages

| Platform | File | Key in `latest.json` | Updates |
|---|---|---|---|
| Linux x86_64 | `Shard-<v>-linux-x86_64.AppImage` | `linux-x86_64-appimage` | By itself, from the notice |
| Linux x86_64 | `Shard-<v>-linux-x86_64.tar.gz` | `linux-x86_64-tar` | Notice with a link to the `.tar.gz` |
| Debian, Ubuntu x86_64 | `Shard-<v>-linux-x86_64.deb` | `linux-x86_64-deb` | Notice with a link to the `.deb` and its `apt` command |
| Fedora x86_64 | `Shard-<v>-linux-x86_64.rpm` | `linux-x86_64-rpm` | Notice with a link to the `.rpm` and its `dnf` command |
| Windows x86_64 | `Shard-<v>-windows-x86_64-setup.exe` (NSIS, no admin) | `windows-x86_64-nsis` | Notice with a link to the installer |
| Windows x86_64 | `Shard-<v>-windows-x86_64.zip` (portable) | `windows-x86_64-zip` | Notice with a link to the ZIP |
| macOS universal (arm64 + x86_64) | `Shard-<v>-macos-universal.dmg` | `macos-universal-dmg` | Notice with a link to the DMG |

All of them contain the app (`shard-ui`) and the CLI (`shard`, built from `core/src/bin/shard.rs` at the same version): see [The CLI](#the-cli). Each file has its `.minisig` and an entry in `latest.json` with size, SHA-256 and signature. The app tells which package it is from where its executable lives (`Package::detect` in `core/src/update.rs`):

- In `/usr`, except `/usr/local` → a system package: the `.deb` if dpkg has `shard-launcher` installed, the `.rpm` if its license folder and rpm's database are there, or pacman's. This one is looked at first, before the `APPIMAGE` variable, and the updater never writes there.
- Next to `Uninstall.exe` → Windows installer.
- Inside `*.app/Contents/MacOS` → macOS DMG.
- In a `Shard-<version>-…` folder → extracted ZIP or `.tar.gz`.
- Anything else (a local build): the notice links `https://shardlauncher.com/#descargas`.

On Linux, `shard-ui` and `shard` link only glibc and libgcc (`tools/release/check-needed.sh` checks it in `release.yml`). The AppImage carries no libraries: X11, Wayland, xkbcommon and fontconfig are opened with dlopen from the system's. Without libfontconfig the UI still starts, with its bundled fonts (Inter, JetBrains Mono) but without the system ones: characters those fonts lack (CJK, for example) have no font.

System dependencies of the UI on Linux (the CLI needs none):

| Session | Libraries | Debian/Ubuntu | Fedora | Arch |
|---|---|---|---|---|
| X11 | libX11.so.6, libX11-xcb.so.1, libXcursor.so.1, libXi.so.6, libxkbcommon.so.0, libxkbcommon-x11.so.0 | `libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon0 libxkbcommon-x11-0` | `libX11 libX11-xcb libXcursor libXi libxkbcommon libxkbcommon-x11` | `libx11 libxcursor libxi libxkbcommon libxkbcommon-x11` |
| Wayland | libwayland-client.so.0, libxkbcommon.so.0 | `libwayland-client0 libxkbcommon0` | `libwayland-client libxkbcommon` | `wayland libxkbcommon` |
| Optional | libfontconfig.so.1 (system fonts) | `libfontconfig1` | `fontconfig` | `fontconfig` |

Before opening the window, `ui/src/libs_linux.rs` looks at the session (the same rule as winit) and opens those libraries with dlopen. If there is no graphical session or one is missing, it says so on stderr with the command that installs them for the distribution in `/etc/os-release` (plus a zenity, kdialog, notify-send or xmessage dialog when there is a session) and exits with code 3. On Wayland without libwayland-client, if `DISPLAY` is set and X11 is complete, it opens with X11. With `SLINT_BACKEND` set to a backend other than winit it checks nothing. Before that, AppRun checks glibc (the minimum comes from the binaries at packaging time; with an older one the loader would abort before main) and also exits with code 3; with `--cli` or the `shard` link, only on stderr, without a dialog and with 127 (3 means "not found" in the CLI contract, `docs/cli-json.md`).

`tools/release/smoke-minimal.sh` tests this in `release.yml` with docker and `ubuntu:24.04` (no X11, xkbcommon or fontconfig): `--cli` works, without `DISPLAY` and without the libraries it exits with 3 and the message, and with the X11 ones installed it reaches the first frame. Locally, `smoke-minimal.sh --rootfs <Ubuntu rootfs> <AppImage>` does the same with unshare and chroot (`SMOKE_DISPLAY=:N` uses a display that is already open).

### The .deb

`tools/release/deb.sh` builds `shard-launcher` from the same binaries as the AppImage. It installs `/usr/bin/shard-ui`, `/usr/bin/shard`, the menu entry and the icon, and has no installation scripts: nothing in it touches a home folder, so updating, removing and purging leave the instances as they were.

- **Dependencies.** `dpkg-shlibdeps` reads from the binaries what they link: glibc 2.35 or newer (`hypot` and `hypotf` in `shard-ui`; the CLI alone needs 2.34) and libgcc. The X11 and Wayland libraries of the table above are opened with dlopen, so `deb.sh` lists them, with libxcb and the libdbus of the file picker. `ui/tests/desktop_appimage.rs` fails if one that the app looks for is missing.
- **Systems.** Debian 12 (glibc 2.36) and Ubuntu 22.04 (2.35) are the oldest ones where it installs. On Debian 11 (2.31) apt refuses it.
- **Version.** `0.2.1-beta.1` is `0.2.1~beta.1` for dpkg, which puts it before `0.2.1`.
- **No repository yet.** `apt upgrade` doesn't bring new versions, the notice in the app does. [Our apt and dnf repositories](linux-repo.md) are ready and off. On a system that has one, the notice says that the new version will come with the system.

`tools/release/smoke-package.sh` tests it in `release.yml` with docker on clean Debian 13, Ubuntu 24.04 and Ubuntu 26.04: it installs, updates (also with the app open), opens the window, runs `shard`, removes and purges, and compares the home folder before and after. When a new Debian stable or Ubuntu LTS comes out, change its list. `lintian` reports three things that are left as they are: the programs have no manual page; although the section is `games`, they are in `/usr/bin`, where the `shard` command is found in every terminal; and they look at dpkg's list of files directly, only to know that Shard came from the `.deb`.

### The .rpm

`tools/release/rpm.sh` builds `shard-launcher` for Fedora with the files of the `.deb`, so `deb.sh` goes first. It has no installation scripts either. What is different:

- **Dependencies.** `rpmbuild` reads from the binaries what they link. What they open with dlopen is asked for by the name of the library (`libX11.so.6()(64bit)`) and not of the package. `ui/tests/desktop_appimage.rs` compares them with the ones the app looks for.
- **Licenses.** They go in full in `/usr/share/licenses/shard-launcher`, with the list of crates.
- **Systems.** It is tested on the last two Fedora releases, 44 and 45. Not on atomic desktops (Silverblue, Bazzite), which install packages in another way.
- **No signature inside.** The file of the release has only its `.minisig`, like the others. `dnf install ./file.rpm` installs it with a warning; on Fedora 45, `rpm -i` refuses it.

`smoke-package.sh` does with it the same as with the `.deb`, on clean Fedora 44 and 45. When a new Fedora comes out, change its list and the image in `release.yml`.

## Publishing

1. Bump `version` in `[workspace.package]` of `Cargo.toml` and update `tools/release/notes.md`.
2. Tag `v<version>` on `main` and push. `release.yml` builds the three systems, starts each package (AppImage, `.deb`, `.rpm`, ZIP, installer and DMG) against a local `latest.json`, tests the CLI of all seven (`tools/release/smoke-cli.sh`: `shard --version` and that `shard update` detects its package), uninstalls the Windows installer and, in the `Publicar release` job, signs with the `MINISIGN_KEY` secret, writes `latest.json` and creates the release as a **draft and prerelease**. That way nobody downloads it and the updater doesn't see it while it is being tested.
3. Test the draft's packages. To publish it: `gh release edit v<version> --draft=false --prerelease=false --latest`. It has to end up as `Latest`: the app reads `latest.json` from `/releases/latest`, which doesn't see drafts or prereleases (D8).
4. After publishing, redeploy the website. If [the Linux repositories](linux-repo.md) are on, check that the run of `linux-repo.yml` is green; if it isn't, the release is fine: start a new run with `gh workflow run linux-repo.yml --ref main`, don't repeat that one.

### Pre-releases

For a test version (`0.2.0-beta.1`, `0.2.0-rc.1`), the same steps with `version = "x.y.z-beta.N"` in `Cargo.toml` and the tag `vx.y.z-beta.N`: the workflow and the packages are the usual ones. The DMG has the full version in its name, but `Info.plist` only gets `x.y.z` (macOS accepts nothing else). When publishing, keep it as a prerelease and not `Latest`:

```sh
gh release edit v<version> --draft=false --prerelease --latest=false
```

That way the website, AUR, Glama and the updater's stable channel stay on the latest stable release: `/releases/latest` doesn't see prereleases. Apps on the beta channel (`update-channel beta`) do get it: they take the highest version among the releases that carry a `latest.json`. `server.json`, the `Dockerfile`, `glama.json` and `deploy/mcpb/*` don't change until the stable release. An app with a pre-release installed gets the notice for that version's stable release (`0.2.0-beta.1` → `0.2.0`), because the updater orders versions as semver.

### Testing without publishing

`gh workflow run release.yml --ref <branch>` does the same but creates no release: it uploads the packages (`shard-linux`, `shard-windows`, `shard-macos`) and the signatures with `latest.json` and `SHA256SUMS.txt` (`shard-release-prueba`) as workflow artifacts. The manifest URLs point to the tag of the version in `Cargo.toml`, which doesn't exist in a test.

Run it on the three systems before a stable release, from the branch with the version bump, and tag only when it is green. A pre-release skips it: tag as soon as `main` is green on Linux, because the tag's own run builds and smoke-tests the three systems and leaves only a draft. Check its assets, `latest.json` and signatures before publishing it; if the run fails, nothing has been published.

## The CLI

Every package ships the `shard` CLI next to the app. Only the `.deb` and the `.rpm` put it on the PATH: with the others, do it yourself if you want to use it from a terminal or from an agent (`shard mcp`, `skills/shard/SKILL.md`).

| Package | Where it is | To get it on the PATH |
|---|---|---|
| AppImage | Inside the AppImage (`usr/bin/shard`) | `ln -s /path/to/Shard-<v>-linux-x86_64.AppImage ~/.local/bin/shard`, or call it as `Shard-<v>-linux-x86_64.AppImage --cli <command>` |
| `.tar.gz` | `Shard-<v>-linux-x86_64/shard` | `ln -s /path/to/Shard-<v>-linux-x86_64/shard ~/.local/bin/shard` |
| `.deb`, `.rpm` | `/usr/bin/shard` | It already is |
| Windows installer | `%LOCALAPPDATA%\Programs\Shard\shard.exe` | Add that folder to the user PATH or use the full path |
| Windows ZIP | `Shard-<v>-windows-x86_64\shard.exe` | Same, with the folder you extracted it to |
| macOS DMG | `/Applications/Shard.app/Contents/MacOS/shard` | `mkdir -p ~/.local/bin && ln -s /Applications/Shard.app/Contents/MacOS/shard ~/.local/bin/shard` (and `~/.local/bin` on the PATH) |

- **AppImage.** `AppRun` opens the CLI if the first argument is `--cli` (it is removed and the rest goes to the CLI) or if the AppImage is called through a link named `shard`. An AppImage **renamed** to `shard` still opens the UI, as do the restart after an update and autostart, which use the `$APPIMAGE` path. The link points to the file, so the CLI updates with the AppImage (also with `shard update --install`). If you delete the AppImage and download another one with a different name, recreate the link.
- **`shard launch --detach` from the AppImage** works: the process that stays behind reading the log inherits the pipe the AppImage runtime uses to keep the mount alive, so the mount lasts as long as the game (comment in `spawn_log_relay`, `core/src/launch.rs`).
- **`.tar.gz` and ZIP.** Each version extracts into a new folder (`Shard-<v>-…`): a link or a PATH entry to the old folder stays on the old version. Recreate it after updating.
- **Windows installer.** Reinstalling replaces `shard.exe` in the same folder and uninstalling deletes it. It doesn't touch the PATH (NSIS without plugins can truncate it). SmartScreen can also warn the first time `shard.exe` runs. If `shard.exe` is open (for example an agent's `shard mcp`), the installer can't replace it and the uninstaller leaves the folder behind: close the agent first.
- **macOS.** The CLI is signed ad hoc like the app. If macOS blocks it when you run it from the terminal, open the app once from the Finder (see [Gatekeeper](#macos-gatekeeper)) or remove the quarantine: `xattr -dr com.apple.quarantine /Applications/Shard.app`.
- If you copy the binary out of its package (for example into `~/.local/bin`), `shard update` no longer knows which package it came from and links the downloads page.

## No code signing

Shard doesn't pay for code-signing certificates. minisign protects the updates (the app rejects a file the release key didn't sign), but Windows and macOS don't know that signature and warn the first time the app opens.

### Windows: SmartScreen

When you open the installer or the ZIP's `shard-ui.exe`, SmartScreen shows "Windows protected your PC" because the file has no Authenticode signature and no reputation.

- Click **More info → Run anyway**. It's needed only once per file.
- If the browser blocks the download, choose **Keep**.
- With the ZIP, if Windows flags the extracted files: right-click the ZIP → **Properties → Unblock** before extracting.

A free option for later (step 5d): [SignPath Foundation](https://signpath.org/) signs open-source projects at no cost. It requires a public repository with an OSI license (GPLv3 qualifies), builds that come out of CI and signing from its GitHub action. With a certificate, SmartScreen keeps warning until the file earns reputation, but the warning shows the publisher.

### macOS: Gatekeeper

The DMG has an ad hoc signature (Apple Silicon doesn't run binaries without any signature), but no Developer ID and no notarization. Gatekeeper says the app "can't be opened because Apple cannot check it for malicious software".

- **macOS 14 or earlier**: in Applications, right-click Shard → **Open** → **Open**.
- **macOS 15 or later**: try to open it once, then go to **System Settings → Privacy & Security** and press **Open Anyway** next to Shard's notice.
- From the terminal, without the menus: `xattr -dr com.apple.quarantine /Applications/Shard.app`.

There is no free option: notarizing requires the Apple Developer Program (99 USD a year). Without that account, the DMG stays unnotarized.
