//! BedrockOnLinux (github.com/Wyze3306/BedrockOnLinux, MIT): the port of the Windows version
//! for Linux. Contract tested with 3.0.2:
//!
//! - `--version` → `BedrockOnLinux 3.0.2`.
//! - `versions --beta` → per edition a header `Nombre  (--mc <id>)` and one line per build
//!   (`    1.26.71.1     installed`).
//! - `versions --installed` → the builds on disk, the one `play` opens with `in use`.
//! - `instances close default` (3.0.0 and later) asks the game to close and waits for it.
//! - `play` opens the game (its own process); `setup --mc <release|preview> [--version B]`
//!   installs a build and leaves it selected.
//! - `play` says on stdout, in English, when Xbox Live is signed out ([`account_line`]);
//!   `login` opens BoL's Microsoft window and exits 0 once an account is linked ([`login`]).
//!
//! Shard never calls `inject`, `betterrtx` or anything from LeviLamina.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;

use super::host::{Host, engine_command, is_executable};
use super::{Channel, Detected, GameBuild, LATEST, Launch, PREVIEW, Via};
use crate::instance::Instance;
use crate::{Error, Result};

pub const EXE: &str = "bedrock-on-linux";
pub const FLATPAK_ID: &str = "io.github.wyze3306.BedrockOnLinux";
/// Stable releases (the GitHub API gives the latest one that is not a prerelease).
pub const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/Wyze3306/BedrockOnLinux/releases/latest";
/// Where Shard leaves the AppImage it installs (inside `bedrock/`).
pub const APPIMAGE: &str = "engines/bol/BedrockOnLinux.AppImage";
/// How long `instances close` may take: BoL gives the game 15 s before stopping its prefix.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(40);

/// `BedrockOnLinux 3.0.2` → `3.0.2`.
pub fn parse_version(out: &str) -> Option<String> {
    let line = out.lines().find(|l| !l.trim().is_empty())?;
    let v = line.trim().rsplit(' ').next()?;
    v.starts_with(|c: char| c.is_ascii_digit())
        .then(|| v.to_owned())
}

/// Version from `flatpak info <id>` (`Version: 3.0.2`, also translated: `Versión: …`).
pub fn parse_flatpak_version(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        let k = k.trim().to_lowercase();
        (k == "version" || k == "versión").then(|| v.trim().to_owned())
    })
}

/// Builds from `versions --beta`: only the release and preview editions.
pub fn parse_versions(out: &str) -> Vec<GameBuild> {
    let mut channel = None;
    let mut list = Vec::new();
    for line in out.lines() {
        if !line.starts_with(' ') {
            // Edition header (or a warning line): `Minecraft for Windows  (--mc release)`.
            channel = match line
                .rsplit_once("(--mc ")
                .map(|(_, r)| r.trim_end_matches(')'))
            {
                Some("release") => Some(Channel::Release),
                Some("preview") => Some(Channel::Preview),
                _ => None,
            };
            continue;
        }
        let Some(ch) = channel else { continue };
        let mut parts = line.split_whitespace();
        let Some(id) = parts.next() else { continue };
        if !id.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let rest = parts.collect::<Vec<_>>().join(" ");
        list.push(GameBuild {
            id: id.to_owned(),
            channel: ch,
            installed: rest.split(',').any(|n| n.trim() == "installed"),
        });
    }
    list
}

/// Looks for BedrockOnLinux: in the `PATH`, as Flatpak and as Shard's AppImage.
pub async fn detect(host: &Host) -> Option<Detected> {
    if let Some(path) = host.which(EXE) {
        let version = host
            .output(&path, &["--version"])
            .await
            .and_then(|o| parse_version(&o));
        return Some(Detected {
            path,
            version,
            via: Via::Path,
            preview_version: None,
        });
    }
    if let Some(flatpak) = host.which("flatpak")
        && let Some(info) = host.output(&flatpak, &["info", FLATPAK_ID]).await
    {
        return Some(Detected {
            path: PathBuf::from(FLATPAK_ID),
            version: parse_flatpak_version(&info),
            via: Via::Flatpak,
            preview_version: None,
        });
    }
    let appimage = host.data.join(APPIMAGE);
    // Empty or without permission to run is what an install that was cut could leave.
    if is_executable(&appimage) && std::fs::metadata(&appimage).is_ok_and(|m| m.len() > 0) {
        let version = host
            .output(&appimage, &["--version"])
            .await
            .and_then(|o| parse_version(&o));
        return Some(Detected {
            path: appimage,
            version,
            via: Via::AppImage,
            preview_version: None,
        });
    }
    None
}

/// Program and first arguments to talk to the detected engine.
fn command(host: &Host, d: &Detected) -> (PathBuf, Vec<String>) {
    match d.via {
        Via::Flatpak => (
            host.which("flatpak").unwrap_or_else(|| "flatpak".into()),
            vec!["run".into(), FLATPAK_ID.into()],
        ),
        _ => (d.path.clone(), vec![]),
    }
}

pub async fn versions(host: &Host, d: &Detected) -> Result<Vec<GameBuild>> {
    let (program, mut args) = command(host, d);
    args.extend(["versions".into(), "--beta".into()]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = host.run(&program, &args).await;
    let text = out
        .as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout))
        .unwrap_or_default();
    if out.as_ref().is_ok_and(|o| o.status.success()) {
        return Ok(parse_versions(&text));
    }
    // This command only waits for the network, and with a connection that hangs, longer than Shard.
    let timed_out = matches!(&out, Err(e) if e.kind() == std::io::ErrorKind::TimedOut);
    let message =
        "BedrockOnLinux could not list the versions (no network? try `bedrock-on-linux versions`)"
            .into();
    Err(if timed_out || LOST_CONNECTION.is_match(&text) {
        Error::ProgramNetwork(message)
    } else {
        Error::InvalidInput(message)
    })
}

/// What `versions --installed` prints.
async fn installed(host: &Host, d: &Detected) -> Option<String> {
    let (program, mut args) = command(host, d);
    args.extend(["versions".into(), "--installed".into()]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    host.output(&program, &args).await
}

/// The instance's channel. `latest` has that of the build in use, which `setup` for another
/// instance changes: they share BoL's profile. That of a specific build is that of the one on the
/// disk and, before its first Play, the one that the engine's list says, which needs the network.
/// Release if the engine does not say.
pub async fn channel(host: &Host, d: Option<&Detected>, instance: &Instance) -> Channel {
    let (mc, d) = match (instance.game.mc.as_str(), d) {
        (PREVIEW, _) => return Channel::Preview,
        (_, None) => return Channel::Release,
        (mc, Some(d)) => (mc, d),
    };
    let out = installed(host, d).await.unwrap_or_default();
    let line = match mc {
        LATEST => build_in_use(&out),
        build => builds(&out).find(|l| l.split_whitespace().next() == Some(build)),
    };
    match line {
        Some(l) if l.contains("Minecraft Preview for Windows") => Channel::Preview,
        None if mc != LATEST => versions(host, d)
            .await
            .ok()
            .and_then(|l| l.into_iter().find(|b| b.id == mc).map(|b| b.channel))
            .unwrap_or(Channel::Release),
        _ => Channel::Release,
    }
}

/// The builds that `versions --installed` prints: `1.26.71.1        2.1 GiB  Minecraft for
/// Windows  (in use)`, and its folder below with more indentation.
fn builds(out: &str) -> impl Iterator<Item = &str> {
    out.lines()
        .filter_map(|l| l.strip_prefix("  "))
        .filter(|l| !l.starts_with(' '))
}

/// The line of the build that `play` opens.
fn build_in_use(out: &str) -> Option<&str> {
    builds(out).find(|l| {
        l.rsplit_once('(')
            .is_some_and(|(_, notes)| notes.starts_with("in use"))
    })
}

/// Whether `versions --installed` says that `play` has nothing to open: no build, or none
/// `in use` (the first download was cut). Any other output leaves it to `play`.
pub fn no_game(out: &str) -> bool {
    if builds(out).next().is_none() {
        return out
            .lines()
            .any(|l| split_line(l).1 == "No Minecraft build is installed.");
    }
    build_in_use(out).is_none()
}

/// `play`, first with `setup` if the instance asks for Preview or a build, or if BoL has no
/// game yet (just installed): `play` never downloads the first one.
pub async fn launch(host: &Host, d: &Detected, instance: &Instance) -> Launch {
    let (program, base) = command(host, d);
    let with = |extra: &[&str]| {
        let mut a = base.clone();
        a.extend(extra.iter().map(|s| s.to_string()));
        a
    };
    let setup = match instance.game.mc.as_str() {
        LATEST => installed(host, d)
            .await
            .is_some_and(|o| no_game(&o))
            .then(|| with(&["setup", "--mc", "release"])),
        PREVIEW => Some(with(&["setup", "--mc", "preview"])),
        build => Some(with(&[
            "setup",
            "--mc",
            match channel(host, Some(d), instance).await {
                Channel::Release => "release",
                Channel::Preview => "preview",
            },
            "--version",
            build,
        ])),
    };
    Launch::Process {
        program,
        args: with(&["play"]),
        setup,
    }
}

// --- Xbox Live sign-in -----------------------------------------------------------------------
//
// BoL 3.0.0 moved Xbox Live to the sign-in of Minecraft for Windows (its #386) and signs out,
// once, an account an earlier version linked. It has no command that tells the state (no
// `status`, no `--json`), and `login` is no probe: without an account it opens the Microsoft
// window. So Shard reads what `play` prints (English only, on stdout), and what a `setup` that
// fails printed, and keeps one marker per engine, which a later `play` or `login` clears.

/// What a `play` line says about the Xbox Live account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountLine {
    /// The account is signed out or not linked: Minecraft starts offline until `login`.
    SignedOut,
    /// Minecraft is starting and nothing before said it is signed out.
    Started,
}

/// Starts of the `play` warnings that the account is signed out or not linked (3.0.2 and
/// 3.0.3: cli.py before the launch, launch.py during it). A prefix, so that a line that only
/// quotes one further in does not count.
const SIGNED_OUT: [&str; 4] = [
    "Signed out by this update",
    // "…for online play: …" (Bedrock) and "Not signed in: the game cannot reach Xbox Live."
    "Not signed in",
    "No Microsoft account is linked",
    "The Microsoft account an earlier version",
];
/// What launch.py prints right before Bedrock opens, in both states. Other games of the
/// launcher (Education, Dungeons…) and UWP builds print `Starting <title> …`: they say nothing
/// about Bedrock's account and do not match.
const STARTING: &str = "Starting Minecraft \u{2026}";
const STARTING_LINKED: &str = "Starting Minecraft \u{2026} your account is already linked";

/// A BoL line split into its label (`info`, `ok`, `warn`, `error`; `""` if it has none) and its
/// message, without colour (on a terminal BoL colours both).
fn split_line(line: &str) -> (&'static str, String) {
    let clean = crate::logs::strip_ansi(line);
    let text = clean.trim();
    for label in ["info", "ok", "warn", "error"] {
        if let Some(rest) = text.strip_prefix(label)
            && rest.starts_with(char::is_whitespace)
        {
            return (label, rest.trim().to_owned());
        }
    }
    ("", text.to_owned())
}

/// What `play` says about the account, if this line says anything.
pub fn account_line(line: &str) -> Option<AccountLine> {
    let (_, msg) = split_line(line);
    // `Sign in with:  bedrock-on-linux login`, and never `… store-login` (the download account).
    let asks_login = msg
        .strip_prefix("Sign in with:")
        .is_some_and(|rest| rest.split_whitespace().last() == Some("login"));
    if asks_login || SIGNED_OUT.iter().any(|p| msg.starts_with(p)) {
        return Some(AccountLine::SignedOut);
    }
    (msg == STARTING || msg.starts_with(STARTING_LINKED)).then_some(AccountLine::Started)
}

/// Whether a line of a failed `setup` asks for the account that downloads the game
/// (`Sign in with:  bedrock-on-linux store-login`). The first [`login`] links it too; if Xbox Live
/// is already linked, only [`store_login`] does.
pub fn asks_download_account(line: &str) -> bool {
    let (_, msg) = split_line(line);
    msg.strip_prefix("Sign in with:")
        .is_some_and(|rest| rest.split_whitespace().last() == Some("store-login"))
}

/// What BoL (3.0.2 to 3.0.4) says when it gives up because of the connection: the errors of Python
/// (those of the system by number: their text comes in its language), its own words for them, and
/// how the download of the game ends after trying every server.
static LOST_CONNECTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\[Errno (-2|-3|-5|100|101|103|104|110|111|113)\]",
        r"|(urlopen error|(read|handshake) operation|connection to .+) timed out",
        r"|EOF occurred in violation of protocol|IncompleteRead|Remote end closed connection",
        r"|connection to .+ was cut|did not answer in time|refused the connection",
        r"|looks offline|no network connection|network is unreachable",
        r"|The lookup failed in this computer's DNS|had no route to the internet",
        r"|the connection failed every time|Nothing came from any of Microsoft's download servers",
        r"|licensing service could not be reached|Could not reach Microsoft's servers",
    ))
    .unwrap()
});

/// Whether `setup` failed because of the connection. Only its last error decides: the warnings
/// before it may be of a server that BoL did without.
pub fn lost_connection(out: &str) -> bool {
    let mut lines = LoginOutput::default();
    out.lines().for_each(|l| lines.push(l, true));
    lines
        .last_error
        .is_some_and(|e| LOST_CONNECTION.is_match(&e))
}

/// Marker in `bedrock/` (Shard's engine data): the last `play` said Xbox Live is signed out, or
/// the last `setup` had no account to download the game with. Engine-wide, like BoL's account.
const MARKER: &str = "bol-xbox-signed-out";

/// Whether the last launch that decided needed the sign-in (`data` = `bedrock/`).
pub fn sign_in_needed(data: &Path) -> bool {
    data.join(MARKER).is_file()
}

/// Leaves or removes the marker of [`sign_in_needed`].
pub async fn set_sign_in_needed(data: &Path, needed: bool) -> Result<()> {
    let marker = data.join(MARKER);
    if needed {
        tokio::fs::create_dir_all(data)
            .await
            .map_err(|e| Error::io(data, e))?;
        tokio::fs::write(&marker, b"")
            .await
            .map_err(|e| Error::io(&marker, e))
    } else {
        match tokio::fs::remove_file(&marker).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(&marker, e)),
            _ => Ok(()),
        }
    }
}

/// `login` arrived with BoL 3.0.0 (#386: the Microsoft window of Minecraft for Windows).
/// Before, it printed a device code and waited, with nothing for the app to show.
const LOGIN_SINCE_MAJOR: u32 = 3;

/// Part of the too-old error of [`login`]: the app tells it apart from "not installed".
pub const LOGIN_TOO_OLD: &str = "signs in with a device code";
/// Before BoL's own reason in the `auth_unexpected` detail of [`login`]. Without it the
/// detail is Shard's (`sign-in did not finish (exit code N)`): BoL printed nothing.
pub const LOGIN_FAILED: &str = "sign-in did not finish: ";
/// Start of BoL's reason when the person closed its Microsoft window before finishing
/// (3.0.2 and 3.0.3: auth.py for Xbox Live, xodus.py for the download account): a cancel.
pub const LOGIN_WINDOW_CLOSED: &str = "The Microsoft sign-in window was closed";

/// What `login` or a failed `setup` printed, for its result.
#[derive(Debug, Default)]
pub(super) struct LoginOutput {
    already_linked: bool,
    /// Message of the last `error` line, with the unlabeled lines that follow it: BoL prints
    /// a message of several paragraphs (`die(…)`) in one go, and only its first line has
    /// the label. The cause or the remedy is in the next ones.
    pub(super) last_error: Option<String>,
    /// Which pipe (`true` = stdout) printed `last_error`, while its message goes on (blank
    /// lines between paragraphs do not end it). The two pipes arrive in any order, so a line
    /// from the other one neither ends the message nor belongs to it.
    in_error: Option<bool>,
    /// The last non-empty line (a Python traceback ends on stderr without a label).
    last_line: Option<String>,
}

impl LoginOutput {
    pub(super) fn push(&mut self, line: &str, stdout: bool) {
        let (label, msg) = split_line(line);
        if msg.is_empty() {
            return;
        }
        // `store-login` goes on with "for the download."
        if msg.starts_with("A Microsoft account is already linked") {
            self.already_linked = true;
        }
        match label {
            "error" => {
                self.last_error = Some(msg.clone());
                self.in_error = Some(stdout);
            }
            "" if self.in_error == Some(stdout) => {
                if let Some(e) = self.last_error.as_mut() {
                    e.push(' ');
                    e.push_str(&msg);
                }
            }
            _ if self.in_error == Some(stdout) => self.in_error = None,
            _ => {}
        }
        self.last_line = Some(msg);
    }

    /// Why `login` did not link the account, without BoL's "Click 'Sign in' …", which names
    /// a button of its own window.
    fn failure(self, status: std::process::ExitStatus) -> Error {
        let detail = match self.last_error.or(self.last_line) {
            Some(m) => {
                let why = match m.find(" Click 'Sign in'") {
                    Some(i) => &m[..i],
                    None => &m,
                };
                format!("{LOGIN_FAILED}{why}")
            }
            None => match status.code() {
                Some(code) => format!("sign-in did not finish (exit code {code})"),
                None => format!("sign-in did not finish (ended by {status})"),
            },
        };
        Error::Auth(crate::auth::AuthError::Unexpected {
            service: "BedrockOnLinux",
            detail,
        })
    }
}

/// `<engine> login`: BoL opens its own Microsoft window (an xodus webview) and returns when
/// the person finishes or closes it. Exit 0 = an account is linked (now or already: `Ok(true)`
/// if it was already); anything else, `auth_unexpected` with BoL's reason. Each line it prints,
/// on stdout or stderr, goes to `on_line` as it arrives (before the window it may download a
/// helper for a while).
///
/// No time limit: signing in can take minutes. Nothing stops it from Shard either: the window
/// runs in its own session (`start_new_session`), so killing BoL would leave it open; closing
/// the window ends `login`.
pub async fn login(host: &Host, d: &Detected, on_line: impl FnMut(&str) + Send) -> Result<bool> {
    sign_in(host, d, "login", on_line).await
}

/// `<engine> store-login`: like [`login`], for the account that downloads the game, which BoL keeps
/// apart and can lose alone.
pub async fn store_login(
    host: &Host,
    d: &Detected,
    on_line: impl FnMut(&str) + Send,
) -> Result<bool> {
    sign_in(host, d, "store-login", on_line).await
}

async fn sign_in(
    host: &Host,
    d: &Detected,
    command_name: &str,
    mut on_line: impl FnMut(&str) + Send,
) -> Result<bool> {
    if let Some(v) = d.version.as_deref()
        && let Some(major) = major(v)
        && major < LOGIN_SINCE_MAJOR
    {
        return Err(Error::InvalidInput(format!(
            "BedrockOnLinux {v} {LOGIN_TOO_OLD} that Shard cannot show: update \
             BedrockOnLinux, or sign in from BedrockOnLinux itself"
        )));
    }
    use tokio::io::AsyncBufReadExt;
    let (program, mut args) = command(host, d);
    args.push(command_name.into());
    let mut child = tokio::process::Command::from(engine_command(&program))
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| Error::io(&program, e))?;
    // Both pipes at once, so that a full one never stops BoL and each line, from either,
    // goes to `on_line` as it arrives.
    let mut stdout = child
        .stdout
        .take()
        .map(|o| tokio::io::BufReader::new(o).split(b'\n'));
    let mut stderr = child
        .stderr
        .take()
        .map(|e| tokio::io::BufReader::new(e).split(b'\n'));
    let mut out = LoginOutput::default();
    loop {
        let (next, from_stdout) = tokio::select! {
            l = async { stdout.as_mut()?.next_segment().await.ok()? }, if stdout.is_some() => (l, true),
            l = async { stderr.as_mut()?.next_segment().await.ok()? }, if stderr.is_some() => (l, false),
            else => break,
        };
        match next {
            Some(l) => {
                let line = String::from_utf8_lossy(&l);
                let line = line.trim_end();
                on_line(line);
                out.push(line, from_stdout);
            }
            None if from_stdout => stdout = None,
            None => stderr = None,
        }
    }
    let status = child.wait().await.map_err(|e| Error::io(&program, e))?;
    if status.success() {
        Ok(out.already_linked)
    } else {
        Err(out.failure(status))
    }
}

/// Major version (`3.0.2` → 3, `v2.3.1` → 2).
fn major(v: &str) -> Option<u32> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-', '+', ' '])
        .next()?
        .parse()
        .ok()
}

/// The engine's data folder (BoL's `docs/files.md`): the one that `install_location` names, if
/// the person moved it in its Settings > Advanced > Storage, or the default one.
fn data_dir(host: &Host, d: Option<&Detected>) -> Option<PathBuf> {
    let home = host.home.as_ref()?;
    let (config, data) = if d.is_some_and(|d| d.via == Via::Flatpak) {
        let app = home.join(".var/app").join(FLATPAK_ID);
        (app.join("config"), app.join("data"))
    } else {
        let or_home = |xdg: &Option<PathBuf>, default| match xdg {
            Some(dir) => dir.clone(),
            None => home.join(default),
        };
        (
            or_home(&host.xdg_config_home, ".config"),
            or_home(&host.xdg_data_home, ".local/share"),
        )
    };
    let moved = std::fs::read_to_string(config.join("bedrock-on-linux/install_location"))
        .map(|s| PathBuf::from(s.trim()))
        .ok()
        .filter(|p| p.is_absolute());
    Some(moved.unwrap_or_else(|| data.join("bedrock-on-linux")))
}

/// Worlds are in `compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock`, or
/// `Minecraft Bedrock Preview` for that channel (per account, in
/// `Users/*/games/com.mojang/minecraftWorlds`). Only if it already exists.
pub async fn worlds_dir(host: &Host, d: Option<&Detected>, instance: &Instance) -> Option<PathBuf> {
    let name = match channel(host, d, instance).await {
        Channel::Release => "Minecraft Bedrock",
        Channel::Preview => "Minecraft Bedrock Preview",
    };
    let dir = data_dir(host, d)?
        .join("compatdata/pfx/drive_c/users/steamuser/AppData/Roaming")
        .join(name);
    dir.is_dir().then_some(dir)
}

/// Asks BedrockOnLinux to close the game of its default profile (the one `play` opens): the
/// window first, then the processes. The game does not save the last seconds of an open world
/// (seen with a real one): it has to be left first. `false` if it could not
/// (before 3.0.0 there is no `instances`; or the game is not registered yet).
///
/// Never as a Flatpak: `flatpak run` opens another sandbox, which does not see the processes of
/// the one that plays, so BoL takes its game for a dead one and deletes its record. `flatpak
/// enter` does not do either: it has none of the environment of `play` and ends with 0 even if
/// the command fails (flatpak 1.16.1).
///
/// Never `--all`: it also closes the profiles that Shard did not open.
pub(crate) async fn close(d: &Detected) -> bool {
    if d.via == Via::Flatpak {
        return false;
    }
    let mut cmd = tokio::process::Command::from(engine_command(&d.path));
    cmd.args(["instances", "close", "default"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    matches!(
        tokio::time::timeout(CLOSE_TIMEOUT, cmd.status()).await,
        Ok(Ok(status)) if status.success()
    )
}

#[derive(Debug, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

/// The x86_64 AppImage and its `SHA256SUMS` from a release.
pub fn pick(release: &Release) -> Option<(&Asset, &Asset)> {
    let v = release.tag_name.trim_start_matches('v');
    let find = |n: String| release.assets.iter().find(|a| a.name == n);
    Some((
        find(format!("BedrockOnLinux-{v}-x86_64.AppImage"))?,
        find(format!("BedrockOnLinux-{v}-SHA256SUMS"))?,
    ))
}

/// La suma de `name` en un `SHA256SUMS` (`<hex>  <nombre>`, o `*<nombre>` en binario).
pub fn sum_of(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hex, file) = l.trim().split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        (file == name && hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hex.to_ascii_lowercase())
    })
}

/// Makes the AppImage executable.
pub fn make_executable(p: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| Error::io(p, e))?;
    }
    #[cfg(not(unix))]
    let _ = p;
    Ok(())
}
