//! Launch: arguments, game process, logs and end of game.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::auth::{AccountKind, AuthError, Session};
use crate::bedrock::bol;
use crate::bedrock::host::engine_command;
use crate::download::Verify;
use crate::events::{Event, LogStream};
use crate::install::{Installed, next_task_id};
use crate::instance::Instance;
use crate::launcher::Core;
use crate::meta::VersionInfo;
use crate::meta::rules::{Features, Platform};
use crate::meta::version::ArgEntry;
use crate::servers::{DEFAULT_PORT, ascii_host, display_endpoint, resolve_endpoint, split_address};
use crate::{Error, Result};

pub const LAUNCHER_NAME: &str = "shard";
/// First argument with which the current executable acts as the log relay in detached
/// games; whoever receives it must call [`run_log_relay`].
pub const LOG_RELAY_ARG: &str = "__mask-log";
/// The token reaches the relay through the environment, not through the command line.
const LOG_RELAY_SECRET_ENV: &str = "SHARD_LOG_SECRET";
/// Without it, a console program opened from the app flashes a window over it.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MIN_HEAP_MB: u32 = 512;
const KEPT_LOGS: usize = 10;

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    /// Cuenta (id o nombre); `None` = la activa.
    pub account: Option<String>,
    /// Entrar directamente a un servidor (`host[:puerto]`).
    pub server: Option<String>,
    /// Check hashes of everything installed.
    pub verify_files: bool,
    /// The launcher does not stay listening (CLI with `--detach`): the game's output goes to
    /// `logs/latest.log` through a relay that hides the token (the current executable relaunched
    /// with [`LOG_RELAY_ARG`]).
    pub detached: bool,
}

/// Command ready to run. It carries the token in `args` (Java) or in `stdin` (Horizon): it is
/// not serialized and `Debug` hides it; to show it use `masked_args`.
#[derive(Clone)]
pub struct LaunchCommand {
    /// `java` o, en Horizon, `horizon-client`.
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    secret: String,
    /// It is written to the process input and closed (Horizon session).
    stdin: Option<String>,
    /// Bedrock: arguments of the same program that are run before launching and must finish
    /// well (leaving the build chosen). Only on a real launch, not with `--print`.
    pub setup: Option<Vec<String>>,
}

impl LaunchCommand {
    /// Arguments with the token replaced by `***`.
    pub fn masked_args(&self) -> Vec<String> {
        self.args.iter().map(|a| mask(a, &self.secret)).collect()
    }

    /// The session goes through standard input and not in `args`.
    pub fn session_on_stdin(&self) -> bool {
        self.stdin.is_some()
    }
}

impl std::fmt::Debug for LaunchCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchCommand")
            .field("program", &self.program)
            .field("args", &self.masked_args())
            .field("stdin", &self.stdin.as_ref().map(|_| "***"))
            .field("cwd", &self.cwd)
            .finish()
    }
}

/// Previous step of a Bedrock engine (leaving the build chosen). It may take a while: it
/// downloads the game. If BedrockOnLinux cannot because no account is signed in, the notice of
/// the instance (`data` = `bedrock/`) offers the sign-in: `play` does not get to say it.
async fn run_setup(program: &Path, args: &[String], cwd: &Path, data: &Path) -> Result<()> {
    tracing::info!(program = %program.display(), ?args, "preparing Bedrock");
    let out = Command::from(engine_command(program))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| Error::io(program, e))?;
    if out.status.success() {
        return Ok(());
    }
    // BoL writes its errors to standard output: both are checked.
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let tail: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(3)
        .collect();
    let mut reason = tail.into_iter().rev().collect::<Vec<_>>().join(" · ");
    if text.lines().any(bol::asks_download_account) {
        if let Err(e) = bol::set_sign_in_needed(data, true).await {
            tracing::warn!(error = %e, "could not save the Xbox sign-in state");
        }
        reason.push_str(" · From Shard: shard bedrock login");
    }
    let message = format!(
        "the engine could not prepare the version ({}): {reason}",
        out.status
    );
    Err(if bol::lost_connection(&text) {
        Error::ProgramNetwork(message)
    } else {
        Error::InvalidInput(message)
    })
}

/// What comes out of preparing a launch.
enum Prepared {
    /// A process that Shard launches and follows, with the account whose session it uses (if it
    /// uses one).
    Command(Instance, LaunchCommand, Option<String>),
    /// Bedrock opened by handoff: Shard does not follow it.
    Handoff(Instance, crate::bedrock::Handoff),
}

fn mask(s: &str, secret: &str) -> String {
    if secret.len() > 1 && s.contains(secret) {
        s.replace(secret, "***")
    } else {
        s.to_owned()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GameInfo {
    pub game_id: u64,
    pub instance_id: String,
    pub pid: Option<u32>,
    pub started_at: i64,
}

/// What the core contributes to build the arguments (separated to test it).
pub struct ArgsInput<'a> {
    pub installed: &'a Installed,
    pub instance: &'a Instance,
    pub session: &'a Session,
    pub game_dir: &'a Path,
    pub libraries_dir: &'a Path,
    pub memory_mb: u32,
    pub jvm_args: Vec<String>,
    /// For `--server` and `--port`, in the versions without quick play.
    pub server: Option<(String, u16)>,
    /// The same server for quick play: [`quick_play_address`].
    pub quick_play: Option<String>,
    pub platform: &'a Platform,
}

/// Whether the version takes the server in `--quickPlayMultiplayer`.
fn has_quick_play(v: &VersionInfo) -> bool {
    v.arguments.as_ref().is_some_and(|a| {
        a.game.iter().any(|e| matches!(e, ArgEntry::Conditional { rules, .. }
            if rules.iter().any(|r| r.features.as_ref().is_some_and(|f| f.contains_key("is_quick_play_multiplayer")))))
    })
}

/// Builds the argument list (without the Java executable).
pub fn build_args(input: &ArgsInput) -> Vec<String> {
    let v = &input.installed.version;
    let platform = input.platform;
    let mut features = Features::new();
    let window = &input.instance.window;
    let has_resolution = window.width.is_some() && window.height.is_some();
    features.insert("has_custom_resolution".into(), has_resolution);

    let quick_play = input.quick_play.is_some() && has_quick_play(v);
    if quick_play {
        features.insert("is_quick_play_multiplayer".into(), true);
    }

    let sep = platform.classpath_separator();
    let mut classpath: Vec<String> = input
        .installed
        .classpath
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    classpath.push(input.installed.client_jar.display().to_string());

    let mut vars: HashMap<&str, String> = HashMap::new();
    let s = input.session;
    vars.insert("auth_player_name", s.name.clone());
    vars.insert("auth_uuid", s.uuid.clone());
    vars.insert("auth_access_token", s.access_token.expose().to_owned());
    vars.insert(
        "auth_session",
        format!("token:{}:{}", s.access_token.expose(), s.uuid),
    );
    vars.insert("auth_xuid", String::new());
    vars.insert("clientid", String::new());
    vars.insert("user_type", s.user_type.as_arg().to_owned());
    vars.insert("user_properties", "{}".into());
    vars.insert("version_name", v.id.clone());
    vars.insert(
        "version_type",
        v.kind.clone().unwrap_or_else(|| "release".into()),
    );
    vars.insert("game_directory", input.game_dir.display().to_string());
    vars.insert(
        "assets_root",
        input.installed.assets.root.display().to_string(),
    );
    vars.insert(
        "game_assets",
        input.installed.assets.game_assets.display().to_string(),
    );
    vars.insert(
        "assets_index_name",
        input.installed.assets.index_name.clone(),
    );
    vars.insert(
        "natives_directory",
        input.installed.natives_dir.display().to_string(),
    );
    vars.insert(
        "library_directory",
        input.libraries_dir.display().to_string(),
    );
    vars.insert("classpath_separator", sep.to_owned());
    vars.insert("classpath", classpath.join(sep));
    vars.insert("launcher_name", LAUNCHER_NAME.into());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").into());
    if let (Some(w), Some(h)) = (window.width, window.height) {
        vars.insert("resolution_width", w.to_string());
        vars.insert("resolution_height", h.to_string());
    }
    if let Some(address) = &input.quick_play {
        vars.insert("quickPlayMultiplayer", address.clone());
    }
    let subst = |arg: &str| substitute(arg, &vars);

    let mut out = vec![
        format!("-Xmx{}M", input.memory_mb),
        format!("-Xms{}M", MIN_HEAP_MB.min(input.memory_mb)),
    ];

    // JVM: from the JSON or, in the old format, the equivalent minimums.
    match &v.arguments {
        Some(args) if !args.jvm.is_empty() => {
            for e in &args.jvm {
                out.extend(e.values(platform, &features).iter().map(|a| subst(a)));
            }
        }
        _ => {
            out.push(subst("-Djava.library.path=${natives_directory}"));
            out.push(subst("-Dminecraft.launcher.brand=${launcher_name}"));
            out.push(subst("-Dminecraft.launcher.version=${launcher_version}"));
            out.push("-cp".into());
            out.push(subst("${classpath}"));
        }
    }
    // The user's go afterwards so that they win.
    out.extend(input.jvm_args.iter().cloned());

    out.push(v.main_class.clone().unwrap_or_default());

    let mut game: Vec<String> = Vec::new();
    match (&v.arguments, &v.minecraft_arguments) {
        (Some(args), _) if !args.game.is_empty() => {
            for e in &args.game {
                game.extend(e.values(platform, &features).iter().map(|a| subst(a)));
            }
        }
        (_, Some(legacy)) => {
            game.extend(legacy.split_whitespace().map(subst));
            if has_resolution {
                game.extend(["--width".into(), vars["resolution_width"].clone()]);
                game.extend(["--height".into(), vars["resolution_height"].clone()]);
            }
        }
        _ => {}
    }
    if window.fullscreen {
        game.push("--fullscreen".into());
    }
    if let Some((host, port)) = &input.server
        && !quick_play
    {
        game.extend([
            "--server".into(),
            host.clone(),
            "--port".into(),
            port.to_string(),
        ]);
    }
    out.extend(game);
    out
}

/// Replaces `${var}`; unknown ones are left as they are.
fn substitute(arg: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = String::with_capacity(arg.len());
    let mut rest = arg;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match vars.get(name) {
                    Some(v) => out.push_str(v),
                    None => out.push_str(&rest[start..start + 2 + end + 1]),
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn parse_server(s: &str) -> Result<(String, u16)> {
    let s = s.trim();
    if s.is_empty() {
        return Err(Error::InvalidInput("empty server address".into()));
    }
    // IPv6 in brackets: [::1]:25565
    if let Some(rest) = s.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| Error::InvalidInput(format!("invalid address: {s}")))?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p
                .parse()
                .map_err(|_| Error::InvalidInput(format!("invalid port: {p}")))?,
            None => 25565,
        };
        return Ok((host.to_owned(), port));
    }
    match s.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            let port = port
                .parse()
                .map_err(|_| Error::InvalidInput(format!("invalid port: {port}")))?;
            Ok((host.to_owned(), port))
        }
        _ => Ok((s.to_owned(), 25565)),
    }
}

/// The address for `--quickPlayMultiplayer`. The game looks for it in its own server list by the
/// exact text and uses the name and the resource pack choice saved there. With another text it is
/// a new server: a port that was not written is not added.
pub(crate) fn quick_play_address(address: &str) -> Result<String> {
    let (host, port) = parse_server(address)?;
    let written = address.trim();
    // The game only takes brackets around an IPv6 address.
    let without_port = written == host || (host.contains(':') && written == format!("[{host}]"));
    Ok(if without_port {
        written.to_owned()
    } else {
        display_endpoint(&host, port)
    })
}

impl Core {
    /// Installs what is missing and returns the launch command. It does not touch
    /// `accounts.json` (except for a new Mojang name): marking the account as used is up to
    /// `launch`, once the game is already open.
    pub async fn prepare_launch(
        &self,
        instance_id: &str,
        opts: &LaunchOptions,
    ) -> Result<(Instance, LaunchCommand)> {
        match self.prepare_launch_with_account(instance_id, opts).await? {
            Prepared::Command(instance, cmd, _) => Ok((instance, cmd)),
            Prepared::Handoff(instance, h) => Err(Error::InvalidInput(format!(
                "{} opens through '{h}' and Shard stops tracking it: there is no command to show",
                instance.id
            ))),
        }
    }

    /// `prepare_launch` and the id of the account whose session was used (Bedrock uses no
    /// account), or the handoff of a Bedrock instance that does not run as its own process.
    async fn prepare_launch_with_account(
        &self,
        instance_id: &str,
        opts: &LaunchOptions,
    ) -> Result<Prepared> {
        let mut instance = self.get_instance(instance_id).await?;
        if instance.game.loader == crate::instance::LoaderKind::Horizon {
            let (instance, cmd, account) = self.prepare_horizon_launch(instance, opts).await?;
            return Ok(Prepared::Command(instance, cmd, Some(account)));
        }
        if instance.game.loader == crate::instance::LoaderKind::Bedrock {
            return self.prepare_bedrock_launch(instance).await;
        }
        let settings = self.settings().await;
        // Account and session first: without them nothing is downloaded.
        let account = self.resolve(opts.account.as_deref()).await?;
        let (session, yggdrasil_base) = self.session_with_account(&account).await?;
        let version_id = self.prepare_instance_loader(&mut instance).await?;
        let verify = if opts.verify_files {
            Verify::Full
        } else {
            Verify::Size
        };
        let mut installed = self
            .install_version_de(Some(&instance.id), &version_id, verify)
            .await?;
        let log_args = self.literal_log_classpath(&mut installed.classpath).await?;

        let game_dir = self.create_game_dir(&instance.id).await?;
        self.map_assets_to_resources_with(&installed.assets, &game_dir, verify)
            .await?;

        let asked = installed.version.java_major();
        let own = match &instance.java.path {
            Some(p) => self.own_java_major(p).await,
            None => None,
        };
        let missing = match &instance.java.path {
            // A Java of Shard's own from when the instance had an older Minecraft: this one cannot
            // open with it.
            Some(_) if own.is_some_and(|major| major < asked) => Some(asked),
            // One that is gone, because the data folder is not where it was or it was deleted: the
            // same version is looked for as if it had no path.
            Some(p) if !tokio::fs::try_exists(p).await.unwrap_or(false) => own,
            _ => None,
        };
        let java = match &instance.java.path {
            Some(p) if missing.is_none() => p.clone(),
            _ => {
                let major = missing.unwrap_or(asked);
                self.java_for_game(
                    instance.game.loader,
                    &instance.game.mc,
                    major,
                    Some(&instance.id),
                )
                .await?
                .path
            }
        };

        let mut server = opts.server.as_deref().map(parse_server).transpose()?;
        let quick_play = opts.server.as_deref().map(quick_play_address).transpose()?;
        // Up to 1.16.5 the game connects to `--server` and `--port` as they are, without looking up
        // the SRV record: it gets the place where the ping goes.
        if let Some(address) = &opts.server
            && !has_quick_play(&installed.version)
            && let Ok((host, port)) = split_address(address)
        {
            let host = ascii_host(host);
            server = Some(if self.http().is_offline() {
                (host, port.unwrap_or(DEFAULT_PORT))
            } else {
                resolve_endpoint(&host, port).await
            });
        }
        let mut jvm_args = instance
            .java
            .jvm_args
            .clone()
            .unwrap_or_else(|| settings.default_jvm_args.clone());
        jvm_args.extend(log_args);
        if let Some(base) = yggdrasil_base {
            let cache = self
                .paths()
                .http_cache_dir()
                .with_file_name("authlib-injector");
            let injector = crate::auth::yggdrasil::launch_args(self.http(), &base, &cache).await?;
            jvm_args.extend(injector);
        }
        let platform = Platform::current();
        let libraries_dir = self.paths().libraries_dir();
        let args = build_args(&ArgsInput {
            installed: &installed,
            instance: &instance,
            session: &session,
            game_dir: &game_dir,
            libraries_dir: &libraries_dir,
            memory_mb: instance.memory_mb(settings.default_memory_mb),
            jvm_args,
            server,
            quick_play,
            platform: &platform,
        });
        Ok(Prepared::Command(
            instance,
            LaunchCommand {
                program: java,
                args,
                cwd: game_dir,
                secret: session.access_token.expose().to_owned(),
                stdin: None,
                setup: None,
            },
            Some(account.id),
        ))
    }

    /// The instance's `game/`, created if missing. Never the folder of the instance: if it was
    /// deleted while the launch was being prepared, the worlds of the game would be left in one
    /// that is no longer an instance.
    async fn create_game_dir(&self, instance_id: &str) -> Result<PathBuf> {
        let dir = self.instance_game_dir(instance_id)?;
        match tokio::fs::create_dir(&dir).await {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(Error::InstanceNotFound(instance_id.to_owned()))
            }
            Err(e) if !dir.is_dir() => Err(Error::io(&dir, e)),
            _ => Ok(dir),
        }
    }

    /// Bedrock: the engine gives its own process (launched like Java, without account or
    /// secret) or a handoff.
    async fn prepare_bedrock_launch(&self, instance: Instance) -> Result<Prepared> {
        match self.bedrock_launch(&instance).await? {
            crate::bedrock::Launch::Process {
                program,
                args,
                setup,
            } => {
                let cwd = self.instance_dir(&instance.id)?;
                Ok(Prepared::Command(
                    instance,
                    LaunchCommand {
                        program,
                        args,
                        cwd,
                        secret: String::new(),
                        stdin: None,
                        setup,
                    },
                    None,
                ))
            }
            crate::bedrock::Launch::Handoff(h) => Ok(Prepared::Handoff(instance, h)),
        }
    }

    /// Opens a Bedrock handoff. For whoever listens it is a game that starts and ends right away
    /// (code 0, 0 s): Shard cannot follow it.
    async fn launch_handoff(
        &self,
        instance: Instance,
        handoff: crate::bedrock::Handoff,
    ) -> Result<GameInfo> {
        tracing::info!(%handoff, "opening Bedrock (handoff)");
        crate::bedrock::host::open(&handoff).await?;
        let game_id = next_task_id();
        let info = GameInfo {
            game_id,
            instance_id: instance.id.clone(),
            pid: None,
            started_at: crate::fsutil::now_secs(),
        };
        if let Err(e) = self.record_play_session(&instance.id, 0).await {
            tracing::warn!(error = %e, "could not record the game");
        }
        self.inner.events.emit(Event::GameStarted {
            game_id,
            instance_id: instance.id.clone(),
            pid: None,
        });
        self.inner.events.emit(Event::GameExited {
            game_id,
            instance_id: instance.id,
            code: Some(0),
            seconds_played: 0,
        });
        Ok(info)
    }

    /// Horizon: `horizon-client` with the session through stdin (Launch API).
    async fn prepare_horizon_launch(
        &self,
        instance: Instance,
        opts: &LaunchOptions,
    ) -> Result<(Instance, LaunchCommand, String)> {
        use crate::horizon::api;
        let account = self.resolve(opts.account.as_deref()).await?;
        // Before the session: signing in again would not make another account valid.
        if account.kind != AccountKind::Msa {
            return Err(AuthError::MicrosoftRequired.into());
        }
        let (session, _) = self.session_with_account(&account).await?;
        let session_json = api::session_json(&session)?;
        let build = self
            .horizon_ready_build(&instance, opts.account.as_deref())
            .await?;
        let game_dir = self.create_game_dir(&instance.id).await?;
        let prepared = self.horizon_prepared_dir(&build.tag)?;
        let server = opts.server.as_deref().map(quick_play_address).transpose()?;
        let args = api::client_args(&api::ClientArgs {
            info: &build.info,
            prepared: &prepared,
            game_dir: &game_dir,
            width: instance.window.width,
            height: instance.window.height,
            fullscreen: instance.window.fullscreen,
            server,
        });
        Ok((
            instance,
            LaunchCommand {
                program: build.dir.join(crate::horizon::exe("horizon-client")),
                args,
                cwd: game_dir,
                secret: session.access_token.expose().to_owned(),
                stdin: Some(session_json),
                setup: None,
            },
            account.id,
        ))
    }

    /// Java for a major version: finds it or, with network, installs it.
    ///
    /// `owner` is the instance that asks for it, for the download progress.
    pub(crate) async fn java_for(&self, major: u32, owner: Option<&str>) -> Result<PathBuf> {
        if let Some(found) = self.find_java(major).await? {
            return Ok(found.path);
        }
        if self.http().is_offline() {
            return Err(Error::JavaRequired { major });
        }
        Ok(self.install_java_para(owner, major).await?.path)
    }

    pub async fn running_games(&self) -> Vec<GameInfo> {
        self.inner.games.lock().await.values().cloned().collect()
    }

    /// Launches the instance. Returns when the process starts; the end of the game arrives as
    /// `Event::GameExited`.
    pub async fn launch(&self, instance_id: &str, opts: LaunchOptions) -> Result<GameInfo> {
        // If the instance already has a live game (e.g. the test game of a bisection whose owner
        // died), restoring mods and `options.txt` under that live game is worse than refusing: it
        // is checked before touching anything.
        self.check_instance_free(instance_id).await?;
        // An interrupted upgrade leaves files of two versions.
        self.content().recover_upgrade(instance_id).await?;
        // An interrupted bisection leaves mods disabled: playing a world like that takes its blocks
        // away. It is undone first.
        crate::doctor::bisect::warn_restored(
            instance_id,
            self.restore_pending_bisect(instance_id).await?,
        );
        self.launch_now(instance_id, opts).await
    }

    /// Neither another game if "varias partidas" (multiple games) is disabled, nor two on the
    /// same instance: two games on the same `game/` folder overwrite each other's `options.txt`,
    /// `config/` and logs, even if multiple games are allowed or another process opened it
    /// (`--detach`, another CLI, a previous session of the app).
    async fn check_instance_free(&self, instance_id: &str) -> Result<()> {
        // First its own game: allowing several, the advice of the other error, does not open it.
        if self.is_instance_running(instance_id).await {
            return Err(Error::InstanceRunning(instance_id.to_owned()));
        }
        let allow_multiple = self.settings().await.allow_multiple_games;
        if !allow_multiple && !self.inner.games.lock().await.is_empty() {
            return Err(Error::GameAlreadyRunning);
        }
        Ok(())
    }

    /// `launch` without touching the bisection snapshot (the bisection itself uses it).
    pub(crate) async fn launch_now(
        &self,
        instance_id: &str,
        opts: LaunchOptions,
    ) -> Result<GameInfo> {
        let deletions = || {
            let all = self.inner.deletions.lock().unwrap();
            all.get(instance_id).copied()
        };
        let deleted_before = deletions();
        self.check_instance_free(instance_id).await?;
        let (instance, cmd, account_id) =
            match self.prepare_launch_with_account(instance_id, &opts).await? {
                Prepared::Command(instance, cmd, account) => (instance, cmd, account),
                Prepared::Handoff(instance, h) => return self.launch_handoff(instance, h).await,
            };
        if let Some(setup) = &cmd.setup {
            // It may download the game: outside the turn, but never under an open game.
            self.ensure_instance_stopped(&instance.id).await?;
            run_setup(&cmd.program, setup, &cmd.cwd, &self.bedrock_dir()).await?;
        }
        // Preparing can take minutes (session, downloads, Java): another process or this same one
        // could have opened the instance in the meantime, or deleted it, or this one could have
        // opened another game without multiple games allowed. It is checked again with the turn,
        // which is kept until the `.last_launch.json` below: of two launches that arrive here at
        // the same time, the second one sees the game of the first. If another Shard hangs with
        // the turn, the game opens all the same.
        let turn = self.sessions_turn().await;
        let now = self.get_instance(&instance.id).await?;
        self.check_instance_free(&instance.id).await?;
        // A deleted id is free: this one may be another instance, in which nobody pressed Play. Or
        // the same one, recovered from the trash: deleting it ended this launch. The date also
        // tells the deletions of another process.
        if deletions() != deleted_before || now.created_at != instance.created_at {
            return Err(Error::InstanceNotFound(instance.id));
        }
        // Nor with another version: restoring a backup may have just brought back both the worlds
        // and the older Minecraft they are from, and this one would convert them for good.
        if (&now.game.mc, now.game.loader) != (&instance.game.mc, instance.game.loader) {
            return Err(Error::InvalidInput(
                "the instance changed version or loader while it was being prepared: open it again"
                    .into(),
            ));
        }
        // A `running` record of an already dead process, whose watcher is still draining the logs,
        // is not overwritten without counting it: the watcher would see it replaced and would add
        // nothing. Only this instance: the others are closed by the app startup and `instance
        // list`, and the UI poll closes those it got to see alive, without making this launch wait.
        // It goes before opening the game: its new `latest.log` would falsify the estimated end.
        if let Err(e) = self
            .reconcile_in_turn(Some(std::slice::from_ref(&instance.id)))
            .await
        {
            tracing::warn!(error = %e, "could not close the previous game of the instance");
        }
        tracing::info!(program = %cmd.program.display(), args = ?cmd.masked_args(), "lanzando");

        let logs_dir = self.instance_dir(&instance.id)?.join("logs");
        let mut log_file = open_new_log(&logs_dir).await?;

        let mut command = Command::from(engine_command(&cmd.program));
        command
            .args(&cmd.args)
            .current_dir(&cmd.cwd)
            .stdin(if cmd.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        if opts.detached {
            // The relay reopens `latest.log` in append mode.
            drop(log_file.take());
            let (out, err) = match spawn_log_relay(&logs_dir.join("latest.log"), &cmd.secret) {
                Ok(writer) => {
                    let err = writer.try_clone().map_err(|e| Error::io(&logs_dir, e))?;
                    (Stdio::from(writer), Stdio::from(err))
                }
                Err(e) => {
                    tracing::warn!(error = %e, "could not open the log relay; the game output is discarded");
                    (Stdio::null(), Stdio::null())
                }
            };
            command.stdout(out).stderr(err);
        } else {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        }
        detach(&mut command);
        let mut child = command.spawn().map_err(|e| Error::io(&cmd.program, e))?;
        // Drops the copies of the write end: the relay finishes with the game.
        drop(command);
        if let (Some(text), Some(mut stdin)) = (&cmd.stdin, child.stdin.take()) {
            // Write and close: the game reads the session until the end of the input.
            if let Err(e) = stdin.write_all(text.as_bytes()).await {
                tracing::warn!(error = %e, "could not hand the session to the game");
            }
            drop(stdin);
        }

        let game_id = next_task_id();
        let info = GameInfo {
            game_id,
            instance_id: instance.id.clone(),
            pid: child.id(),
            started_at: crate::fsutil::now_secs(),
        };
        self.inner.games.lock().await.insert(game_id, info.clone());
        self.write_launch_record(
            &instance.id,
            &crate::sessions::LaunchRecord {
                started_at: info.started_at,
                pid: info.pid,
                running: true,
                ended_at: None,
                stop_requested: false,
                game: Some(instance.game.clone()),
                ending: None,
            },
        )
        .await
        .unwrap_or_else(|e| tracing::warn!(error = %e, "could not save the game record"));
        drop(turn);
        self.inner.events.emit(Event::GameStarted {
            game_id,
            instance_id: instance.id.clone(),
            pid: info.pid,
        });

        let (tx, mut rx) = tokio::sync::mpsc::channel::<(LogStream, String)>(1024);
        if let Some(out) = child.stdout.take() {
            spawn_reader(out, LogStream::Stdout, tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            spawn_reader(err, LogStream::Stderr, tx.clone());
        }
        drop(tx);

        let core = self.clone();
        let pid = info.pid;
        let started_at = info.started_at;
        let secret = cmd.secret.clone();
        let instance_id = instance.id.clone();
        let mut xbox = XboxWatch {
            active: crate::bedrock::engine_of(&instance.game).ok()
                == Some(crate::bedrock::EngineId::BedrockOnLinux),
            ..Default::default()
        };
        tokio::spawn(async move {
            let started = Instant::now();
            let mut log_file = log_file;
            let mut crash_report = None;
            let mut lan = LanWatch::default();
            while let Some((stream, line)) = rx.recv().await {
                let line = mask(&line, &secret);
                if let Some(f) = log_file.as_mut() {
                    let _ = f.write_all(line.as_bytes()).await;
                    let _ = f.write_all(b"\n").await;
                }
                if let Some(path) = crate::logs::crash_report_path(&line) {
                    crash_report = Some(path);
                }
                let lan_event = lan.line(&line, game_id, &instance_id);
                let xbox_needed = xbox.line(&line);
                core.inner.events.emit(Event::GameLog {
                    game_id,
                    stream,
                    line,
                });
                if let Some(e) = lan_event {
                    core.inner.events.emit(e);
                }
                if let Some(needed) = xbox_needed {
                    if let Err(e) =
                        crate::bedrock::bol::set_sign_in_needed(&core.bedrock_dir(), needed).await
                    {
                        tracing::warn!(error = %e, "could not save the Xbox sign-in state");
                    }
                    core.inner.events.emit(Event::BedrockSignIn {
                        game_id,
                        instance_id: instance_id.clone(),
                        needed,
                    });
                }
            }
            if let Some(f) = log_file.as_mut() {
                let _ = f.flush().await;
            }
            let status = child.wait().await.ok();
            let code = status.as_ref().and_then(|s| s.code());
            let signal = status.as_ref().and_then(exit_signal);
            let asked_here = core.inner.stopped.lock().unwrap().remove(&game_id);
            // Shard also closes it from another process (`stop_instance`).
            let asked = asked_here || core.stop_requested(&instance_id, pid, started_at).await;
            // Detached, nobody reads its output: the real Java of a wrapper may still be saving.
            if asked && let (Some(pid), Ok(dir)) = (pid, core.instance_game_dir(&instance_id)) {
                while crate::sessions::game_in_group(pid, &dir) {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
            // The code of a game Shard closed (1 from taskkill, 143 from a JVM) is not a failure.
            let code = if asked {
                code.filter(|c| *c == 0)
            } else {
                code
            };
            let seconds = started.elapsed().as_secs();
            if !asked {
                let ending = crate::sessions::Ending {
                    code,
                    signal,
                    froze: false,
                };
                core.record_ending(&instance_id, pid, started_at, ending)
                    .await
                    .unwrap_or_else(|e| tracing::warn!(error = %e, "could not save how it ended"));
            }
            // The record is closed first: this way another process does not count it as well.
            core.end_watched_session(&instance_id, pid, started_at, seconds)
                .await;
            core.inner.games.lock().await.remove(&game_id);
            if let Some(e) = lan.end(game_id, &instance_id) {
                core.inner.events.emit(e);
            }
            if let Some(signal) = crash_of(crash_report.is_some(), code, signal, asked) {
                core.inner.events.emit(Event::GameCrashed {
                    game_id,
                    instance_id: instance_id.clone(),
                    crash_report,
                    signal,
                });
            }
            core.inner.events.emit(Event::GameExited {
                game_id,
                instance_id,
                code,
                seconds_played: seconds,
            });
        });
        // With the game already open: writing `accounts.json` (fsync) and notifying the UI before
        // would have delayed the start. If it fails, the game continues.
        if let Some(account_id) = account_id
            && let Err(e) = self.mark_account_used(&account_id).await
        {
            tracing::warn!(error = %e, "could not mark the account as used");
        }
        Ok(info)
    }
}

/// The e4mc link of a game, according to the lines that go by (`crate::lan::parse_log_line`).
/// It gives the appropriate event when it changes.
#[derive(Default)]
struct LanWatch {
    domain: Option<String>,
}

impl LanWatch {
    fn line(&mut self, line: &str, game_id: u64, instance_id: &str) -> Option<Event> {
        match crate::lan::parse_log_line(line)? {
            crate::lan::LanLogLine::Link(domain) => {
                if self.domain.as_deref() == Some(domain.as_str()) {
                    return None;
                }
                self.domain = Some(domain.clone());
                Some(Event::LanLink {
                    game_id,
                    instance_id: instance_id.to_owned(),
                    domain,
                })
            }
            crate::lan::LanLogLine::Ended => self.end(game_id, instance_id),
        }
    }

    /// End of publishing (or of the game): the event only if there was a link.
    fn end(&mut self, game_id: u64, instance_id: &str) -> Option<Event> {
        self.domain.take().map(|_| Event::LanLinkEnded {
            game_id,
            instance_id: instance_id.to_owned(),
        })
    }
}

/// BedrockOnLinux: whether its `play` says Xbox Live is signed out. The first line that says
/// anything decides (`bol::account_line`): BoL repeats the warning later in the same run.
#[derive(Default)]
struct XboxWatch {
    /// Only for BedrockOnLinux instances.
    active: bool,
    decided: bool,
}

impl XboxWatch {
    /// `Some(needed)` once per game, with the line that decides it.
    fn line(&mut self, line: &str) -> Option<bool> {
        use crate::bedrock::bol::{AccountLine, account_line};
        if !self.active || self.decided {
            return None;
        }
        let needed = match account_line(line)? {
            AccountLine::SignedOut => true,
            AccountLine::Started => false,
        };
        self.decided = true;
        Some(needed)
    }
}

/// Whether the game's exit is a failure: `Some(señal)` (the signal that killed it, if there
/// was one and Shard did not ask for it) when there is a crash report, a non-zero code or a
/// signal that Shard did not ask for; `None`, a normal exit.
fn crash_of(
    has_report: bool,
    code: Option<i32>,
    signal: Option<i32>,
    asked: bool,
) -> Option<Option<i32>> {
    let signal = signal.filter(|_| !asked);
    (has_report || code.is_some_and(|c| c != 0) || signal.is_some()).then_some(signal)
}

/// The Unix signal that killed the process (`None` if it exited by itself, and always on
/// Windows).
fn exit_signal(status: &std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

/// Name of a Unix signal (`11` → `SIGSEGV`); `None` if it is not a common one.
pub fn signal_name(signal: i32) -> Option<&'static str> {
    #[cfg(unix)]
    {
        Some(match signal {
            libc::SIGHUP => "SIGHUP",
            libc::SIGINT => "SIGINT",
            libc::SIGQUIT => "SIGQUIT",
            libc::SIGILL => "SIGILL",
            libc::SIGTRAP => "SIGTRAP",
            libc::SIGABRT => "SIGABRT",
            libc::SIGBUS => "SIGBUS",
            libc::SIGFPE => "SIGFPE",
            libc::SIGKILL => "SIGKILL",
            libc::SIGUSR1 => "SIGUSR1",
            libc::SIGSEGV => "SIGSEGV",
            libc::SIGUSR2 => "SIGUSR2",
            libc::SIGPIPE => "SIGPIPE",
            libc::SIGALRM => "SIGALRM",
            libc::SIGTERM => "SIGTERM",
            _ => return None,
        })
    }
    #[cfg(not(unix))]
    {
        let _ = signal;
        None
    }
}

impl Core {
    /// Kills the game `game_id` (and its process group) at once, without letting it save, and
    /// records it as requested by Shard: dying from the signal is not reported as a failure.
    /// `false` if that game is not running. For the test games of a bisection; a real one is
    /// closed with `stop_instance`.
    pub async fn stop_game(&self, game_id: u64) -> bool {
        let Some(pid) = self
            .inner
            .games
            .lock()
            .await
            .get(&game_id)
            .and_then(|g| g.pid)
        else {
            return false;
        };
        // Before the signal: the watcher looks at the mark when it learns how it died.
        self.inner.stopped.lock().unwrap().insert(game_id);
        kill_group(pid);
        true
    }
}

/// `false` if the system did not let it: there is no such process, or it is of someone else.
pub(crate) fn kill_group(pid: u32) -> bool {
    // 0 and 1 are not a game: `kill(0)` would close this process's group.
    if pid <= 1 {
        return false;
    }
    #[cfg(unix)]
    return signal_group(pid, libc::SIGKILL);
    #[cfg(windows)]
    taskkill(pid, &["/T", "/F"])
}

/// Asks a game to save and close.
///
/// Unix: SIGTERM to its group, once per game (Horizon takes a second signal as "now").
/// Windows: `taskkill` without `/F`, which closes its window. With no window yet it reaches
/// nobody; asking again is harmless there.
pub(crate) fn ask_to_close(pid: u32) {
    // Like `kill_group`: 0 and 1 are not a game.
    if pid <= 1 {
        return;
    }
    #[cfg(unix)]
    signal_group(pid, libc::SIGTERM);
    #[cfg(windows)]
    {
        taskkill(pid, &[]);
        // Its children too: Oracle's `javapath\java.exe` opens the real Java as one. Not only
        // `/T`, which may refuse the parent if a child has no window (its conhost).
        taskkill(pid, &["/T"]);
    }
}

/// The game is launched in its own group: the signal goes to all of it. If it is not a group
/// leader (another program opened it), at least to the process. `false` if it reached nobody.
#[cfg(unix)]
fn signal_group(pid: u32, signal: i32) -> bool {
    let Some(pid) = signal_pid(pid) else {
        return false;
    };
    unsafe { libc::kill(-pid, signal) == 0 || libc::kill(pid, signal) == 0 }
}

/// `pid` as `kill` takes it. `None` if it is not one process: a damaged record may hold a number
/// that turns negative, and `kill(-1)` reaches every program of the person.
#[cfg(unix)]
fn signal_pid(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 1)
}

/// `false` if it says that it did not reach it. What it prints is dropped: stdout may be the
/// CLI's JSON or the MCP channel.
#[cfg(windows)]
fn taskkill(pid: u32, extra: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string()])
        .args(extra)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Byte limit of a line of the game output. Longer (a progress bar with `\r`, a mod that does
/// not write `\n`) is cut into pieces, without losing bytes, so that the memory of the
/// launcher and of the relay does not grow without limit.
const MAX_LINE: usize = 64 * 1024;

pub(crate) fn spawn_reader<R>(
    reader: R,
    stream: LogStream,
    tx: tokio::sync::mpsc::Sender<(LogStream, String)>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let read = async move {
        let mut reader = BufReader::new(reader);
        // Tail of a UTF-8 character cut by the limit, for the next line.
        let mut line = Vec::new();
        loop {
            let fin = match read_line_capped(&mut reader, &mut line, MAX_LINE).await {
                Ok(Lectura::Nada) => break,
                Ok(Lectura::Linea) => false,
                Ok(Lectura::Ultima) => true,
                Err(_) => break,
            };
            let mut tail = Vec::new();
            if line.last() == Some(&b'\n') {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
            } else if let Err(e) = std::str::from_utf8(&line)
                && e.error_len().is_none()
            {
                // Cut in the middle of a character: it moves on to the next line. At the end of the
                // input there is no next line: the piece is ignored.
                if fin {
                    break;
                }
                tail = line.split_off(e.valid_up_to());
            }
            // On Windows, Java 17 or older writes in the system's encoding: the letters that are
            // not UTF-8 arrive as U+FFFD, and the rest of the line can be read.
            let text = String::from_utf8_lossy(&line).into_owned();
            if tx.send((stream, text)).await.is_err() || fin {
                break;
            }
            line = tail;
        }
    };
    #[cfg(not(windows))]
    tokio::spawn(read);
    // On Windows, tokio reads a pipe with a blocking call that only returns when the game writes or
    // closes, and dropping a runtime waits for it. On a thread of its own, closing Shard with a
    // quiet game open does not wait, and what the runtime is writing still ends.
    #[cfg(windows)]
    std::thread::spawn(
        move || match tokio::runtime::Builder::new_current_thread().build() {
            Ok(rt) => rt.block_on(read),
            Err(e) => tracing::warn!(error = %e, "could not read the output of the game"),
        },
    );
}

/// What `read_line_capped` left in the buffer.
#[derive(Debug, PartialEq)]
enum Lectura {
    /// Nothing: the input had already ended.
    Nada,
    /// A line (with `\n`) or a piece of `cap` bytes; there may be more after it.
    Linea,
    /// The last of the input, without a trailing `\n`.
    Ultima,
}

/// Appends to `buf` up to the next `\n` (included) or until `buf` has `cap` bytes.
async fn read_line_capped<R>(
    reader: &mut BufReader<R>,
    buf: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Lectura>
where
    R: tokio::io::AsyncRead + Unpin,
{
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            return Ok(if buf.is_empty() {
                Lectura::Nada
            } else {
                Lectura::Ultima
            });
        }
        if buf.len() >= cap {
            // A line of exactly `cap` bytes does not leave an empty line behind it.
            if avail[0] == b'\n' {
                buf.push(b'\n');
                reader.consume(1);
            }
            return Ok(Lectura::Linea);
        }
        let room = (cap - buf.len()).min(avail.len());
        if let Some(i) = avail[..room].iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&avail[..=i]);
            reader.consume(i + 1);
            return Ok(Lectura::Linea);
        }
        buf.extend_from_slice(&avail[..room]);
        reader.consume(room);
    }
}

/// Starts the log relay (detached) and returns the write end of its input.
///
/// Inside the AppImage `current_exe` is in the mount `/tmp/.mount_*`, and it still works: the
/// runtime (type2) only unmounts when all the read ends of its keepalive pipe are closed,
/// which the CLI receives as fd 3 without `O_CLOEXEC`. `Command` does not close inherited
/// fds, so the relay (and the game) inherit it and the mount stays alive until the last of
/// them exits, not when the CLI exits.
fn spawn_log_relay(log: &Path, secret: &str) -> std::io::Result<std::io::PipeWriter> {
    let (reader, writer) = std::io::pipe()?;
    let mut relay = Command::new(crate::fsutil::own_exe()?);
    relay
        .arg(LOG_RELAY_ARG)
        .arg(log)
        .env(LOG_RELAY_SECRET_ENV, secret)
        .stdin(Stdio::from(reader))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut relay);
    relay.spawn()?;
    Ok(writer)
}

/// Relay for detached games: copies stdin to the end of `log` line by line, with the token
/// replaced by `***`, until the game closes its output.
pub fn run_log_relay(log: &Path) -> std::io::Result<()> {
    let secret = std::env::var(LOG_RELAY_SECRET_ENV).unwrap_or_default();
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?;
    relay_masked(
        std::io::stdin().lock(),
        std::io::LineWriter::new(file),
        &secret,
    )
}

fn relay_masked(
    mut input: impl std::io::BufRead,
    mut out: impl std::io::Write,
    secret: &str,
) -> std::io::Result<()> {
    use std::io::Read;
    let secret = secret.as_bytes();
    // What is pending: a half line and, after a cut by the limit, the tail that could be the
    // start of the token.
    let mut line = Vec::new();
    loop {
        let room = MAX_LINE.saturating_sub(line.len()).max(1) as u64;
        let n = std::io::BufRead::read_until(&mut (&mut input).take(room), b'\n', &mut line)?;
        if n == 0 {
            out.write_all(&mask_bytes(&line, secret))?;
            break;
        }
        if line.last() == Some(&b'\n') {
            out.write_all(&mask_bytes(&line, secret))?;
            line.clear();
        } else if line.len() >= MAX_LINE {
            // Cut by the limit: what could be a partial token waits.
            let keep = secret.len().saturating_sub(1).min(MAX_LINE / 2);
            let (head, used) = mask_prefix(&line, secret, keep);
            out.write_all(&head)?;
            line.drain(..used);
        }
    }
    out.flush()
}

/// Masks the start of `line`, leaving untouched an ending of at most `keep` bytes that could
/// still be the beginning of a token. Returns what was masked and how many bytes of `line`
/// were consumed.
fn mask_prefix(line: &[u8], secret: &[u8], keep: usize) -> (Vec<u8>, usize) {
    if secret.len() <= 1 {
        return (line.to_vec(), line.len());
    }
    let mut out = Vec::with_capacity(line.len());
    let mut i = 0;
    while i < line.len() {
        if line[i..].starts_with(secret) {
            out.extend_from_slice(b"***");
            i += secret.len();
        } else if line.len() - i <= keep && secret.starts_with(&line[i..]) {
            break;
        } else {
            out.push(line[i]);
            i += 1;
        }
    }
    (out, i)
}

/// Like `mask`, over bytes (the game output may not be UTF-8).
fn mask_bytes(line: &[u8], secret: &[u8]) -> Vec<u8> {
    mask_prefix(line, secret, 0).0
}

/// The game does not die if the launcher is closed or Ctrl+C is pressed in the CLI.
pub(crate) fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        keep_own_output();
    }
}

/// On Windows a child gets a copy of every inheritable handle, and the stdin, stdout and stderr
/// that Shard received are: whoever reads its output would not see the end until the game closes.
/// A child that is told to use them still can, `Command` makes it its own copy.
#[cfg(windows)]
fn keep_own_output() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        // SAFETY: it only changes a flag of the handle; a null one (no output) just fails.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// For a helper program Shard waits for: on Windows it opens no window over the app. Only
/// without a console of our own: from the CLI, it shares that one and Ctrl+C reaches both.
pub(crate) fn hide_console(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    // SAFETY: it takes no arguments; 0 means that this process has no console.
    if unsafe { windows_sys::Win32::System::Console::GetConsoleCP() } == 0 {
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// `(segundo, sufijo)` of a `launch-<dígitos>[-<dígitos>].log`; `None` if the name does not
/// fit.
fn launch_log_key(name: &str) -> Option<(u64, u64)> {
    let rest = name.strip_prefix("launch-")?.strip_suffix(".log")?;
    let (secs, n) = match rest.split_once('-') {
        Some((secs, n)) => (secs, n),
        None => (rest, "0"),
    };
    let num = |t: &str| {
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.parse().ok())
            .flatten()
    };
    Some((num(secs)?, num(n)?))
}

/// Rotates `logs/latest.log` and opens a new one; keeps the last `KEPT_LOGS`.
async fn open_new_log(dir: &Path) -> Result<Option<tokio::fs::File>> {
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| Error::io(dir, e))?;
    let latest = dir.join("latest.log");
    if latest.exists() {
        let stamp = crate::fsutil::now_secs();
        // Two launches in the same second must not overwrite the previous log: `rename` overwrites.
        let mut target = dir.join(format!("launch-{stamp}.log"));
        let mut n = 1;
        while target.exists() {
            target = dir.join(format!("launch-{stamp}-{n}.log"));
            n += 1;
        }
        let _ = tokio::fs::rename(&latest, target).await;
    }
    // Only `launch-<segundo>[-<n>].log`: what is foreign (`launch-notas.txt`) neither counts nor
    // is deleted.
    let mut old: Vec<((u64, u64), PathBuf)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter_map(|p| {
                    let key = launch_log_key(&p.file_name()?.to_string_lossy())?;
                    Some((key, p))
                })
                .collect()
        })
        .unwrap_or_default();
    // By number (second and suffix, absent = 0): `-2` goes before `-10`.
    old.sort();
    while old.len() > KEPT_LOGS {
        let _ = tokio::fs::remove_file(old.remove(0).1).await;
    }
    Ok(tokio::fs::File::create(&latest).await.ok())
}

impl Core {
    /// The version of `java` if Shard installed it. One of another program can be in a folder with
    /// the same shape (`~/.local/share/mise/installs/java/21/bin/java`): it was chosen by hand. If
    /// it is gone, the path is all there is.
    pub(crate) async fn own_java_major(&self, java: &Path) -> Option<u32> {
        let major = own_java_major(java)?;
        let Ok(java) = tokio::fs::canonicalize(java).await else {
            return Some(major);
        };
        let ours = tokio::fs::canonicalize(self.paths().java_dir()).await;
        ours.is_ok_and(|dir| java.starts_with(dir)).then_some(major)
    }
}

/// The version of a Java that Shard installed, from its path: `<data>/java/<major>/…/bin/java`, with
/// whatever that system puts in between. The data folder may be an old one.
fn own_java_major(java: &Path) -> Option<u32> {
    let bin = java.parent().filter(|d| d.ends_with("bin"))?;
    bin.ancestors().find_map(|home| {
        let major = home.file_name()?.to_str()?.parse().ok()?;
        home.parent()?.ends_with("java").then_some(major)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::UserType;
    use crate::install::AssetsLayout;
    use crate::instance::{GameVersion, LoaderKind};
    use crate::meta::VersionInfo;
    use crate::meta::rules::{Arch, Os};
    use crate::secrets::Secret;
    use crate::testutil::load;

    /// Only the conversion: with these numbers a real signal would close every program of the
    /// person who runs the tests.
    #[cfg(unix)]
    #[test]
    fn a_pid_that_is_not_one_process_never_gets_a_signal() {
        const LARGEST: u32 = i32::MAX as u32;
        for pid in [0, 1, LARGEST + 1, LARGEST + 2, u32::MAX - 1, u32::MAX] {
            assert_eq!(signal_pid(pid), None, "{pid}");
        }
        for pid in [2, 4242, LARGEST] {
            assert_eq!(signal_pid(pid), Some(pid as i32), "{pid}");
        }
    }

    fn instance() -> Instance {
        serde_json::from_value(serde_json::json!({
            "schema": 1, "id": "prueba", "name": "Prueba",
            "game": { "mc": "26.2", "loader": "fabric", "loader_version": "0.19.3" },
            "created_at": 0
        }))
        .unwrap()
    }

    fn installed(version: VersionInfo, virtual_assets: bool) -> Installed {
        Installed {
            client_jar: PathBuf::from("/d/versions/x/x.jar"),
            classpath: vec![
                PathBuf::from("/d/libraries/a.jar"),
                PathBuf::from("/d/libraries/b.jar"),
            ],
            natives_dir: PathBuf::from(format!("/d/natives/{}", version.id)),
            assets: AssetsLayout {
                index_name: version.asset_index.as_ref().unwrap().id.clone(),
                root: PathBuf::from("/d/assets"),
                game_assets: PathBuf::from(if virtual_assets {
                    "/d/assets/virtual/legacy"
                } else {
                    "/d/assets"
                }),
                map_to_resources: false,
            },
            version,
        }
    }

    fn session(offline: bool) -> Session {
        Session {
            uuid: "5627dd98e6be3c21b8a8e92344183641".into(),
            name: "Steve".into(),
            access_token: Secret::new(if offline { "0" } else { "TOKEN_SECRETO" }),
            user_type: if offline {
                UserType::Legacy
            } else {
                UserType::Msa
            },
        }
    }

    fn args_for(
        version: VersionInfo,
        inst: &Instance,
        server: Option<&str>,
        os: Os,
    ) -> Vec<String> {
        let inst_val = installed(version, false);
        let platform = Platform::new(os, Arch::X86_64);
        build_args(&ArgsInput {
            installed: &inst_val,
            instance: inst,
            session: &session(false),
            game_dir: Path::new("/d/instances/prueba/game"),
            libraries_dir: Path::new("/d/libraries"),
            memory_mb: 8192,
            jvm_args: vec!["-XX:+UseG1GC".into()],
            server: server.map(|s| parse_server(s).unwrap()),
            quick_play: server.map(|s| quick_play_address(s).unwrap()),
            platform: &platform,
        })
    }

    #[test]
    fn fabric_26_2_linux() {
        let v = load("fabric/fabric-loader-0.19.3-26.2.json").merge_onto(load("mojang/26.2.json"));
        let mut inst = instance();
        inst.window.width = Some(1600);
        inst.window.height = Some(900);
        let args = args_for(v, &inst, Some("mc.example.org:25565"), Os::Linux);
        let joined = args.join(" ");
        assert_eq!(&args[..2], ["-Xmx8192M", "-Xms512M"]);
        assert!(joined.contains(
            "-Dorg.lwjgl.system.SharedLibraryExtractPath=/d/natives/fabric-loader-0.19.3-26.2/lwjgl"
        ));
        assert!(joined.contains("-cp /d/libraries/a.jar:/d/libraries/b.jar:/d/versions/x/x.jar"));
        assert!(!joined.contains("-XstartOnFirstThread"));
        // User after those from the JSON; Fabric class; resolution and quickPlay.
        let main = args
            .iter()
            .position(|a| a == "net.fabricmc.loader.impl.launch.knot.KnotClient")
            .unwrap();
        assert_eq!(args[main - 1], "-XX:+UseG1GC");
        assert!(joined.contains("--width 1600 --height 900"));
        assert!(joined.contains("--quickPlayMultiplayer mc.example.org:25565"));
        assert!(!joined.contains("--server"));
        assert!(!joined.contains("--demo"));
        assert!(!joined.contains("${"), "{joined}");
        assert!(joined.contains("--accessToken TOKEN_SECRETO"));
    }

    #[test]
    fn shard_jvm_args_precede_main_class_and_use_yggdrasil_session() {
        let installed = installed(load("mojang/1.8.9.json"), false);
        let mut session = session(false);
        session.user_type = UserType::Mojang;
        let agent = "-javaagent:/d/cache with spaces/authlib-injector.jar=https://auth.example.org";
        let prefetched = "-Dauthlibinjector.yggdrasil.prefetched=e30=";
        let args = build_args(&ArgsInput {
            installed: &installed,
            instance: &instance(),
            session: &session,
            game_dir: Path::new("/d/game"),
            libraries_dir: Path::new("/d/libraries"),
            memory_mb: 8192,
            jvm_args: vec![agent.into(), prefetched.into()],
            server: None,
            quick_play: None,
            platform: &Platform::new(Os::Linux, Arch::X86_64),
        });
        let main = args
            .iter()
            .position(|arg| arg == "net.minecraft.client.main.Main")
            .unwrap();
        assert_eq!(&args[main - 2..main], [agent, prefetched]);
        for (flag, value) in [
            ("--uuid", session.uuid.as_str()),
            ("--accessToken", session.access_token.expose()),
            ("--userType", "mojang"),
        ] {
            assert!(
                args[main + 1..]
                    .windows(2)
                    .any(|pair| pair[0] == flag && pair[1] == value)
            );
        }
    }

    #[test]
    fn legacy_1_8_9_windows() {
        let v = load("mojang/1.8.9.json");
        let inst = instance();
        let args = args_for(v, &inst, Some("play.example.org:25570"), Os::Windows);
        let joined = args.join(" ");
        assert!(joined.contains("-Djava.library.path=/d/natives/1.8.9"));
        assert!(joined.contains("/d/libraries/a.jar;/d/libraries/b.jar;/d/versions/x/x.jar"));
        assert!(joined.contains("net.minecraft.client.main.Main --username Steve"));
        assert!(joined.contains("--userType msa"));
        assert!(joined.contains("--server play.example.org --port 25570"));
        assert!(!joined.contains("--width"));
        assert!(!joined.contains("${"), "{joined}");
    }

    #[test]
    fn the_java_of_shard_is_known_by_its_path() {
        for (path, major) in [
            ("/home/ana/shard/java/21/bin/java", Some(21)),
            ("D:/Shard/java/8/bin/java.exe", Some(8)),
            ("/d/java/21/Contents/Home/bin/java", Some(21)),
            ("/d/java/21/zulu-21.jre/Contents/Home/bin/java", Some(21)),
            ("/usr/lib/jvm/java-21-openjdk/bin/java", None),
            ("/opt/java/openjdk/bin/java", None),
            ("/opt/21/bin/java", None),
            ("/d/java/21/java", None),
            ("java", None),
        ] {
            assert_eq!(own_java_major(Path::new(path)), major, "{path}");
        }
    }

    /// Leaves on the disk each `(Minecraft, Java it asks for)` and the Javas of Shard: opening them
    /// needs no network.
    #[cfg(unix)]
    async fn seed_versions(core: &Core, versions: &[(&str, u32)], javas: &[u32]) {
        use crate::testutil::sha1_hex;
        const URL: &str = "http://127.0.0.1:9/nothing";
        let write = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let file = |t: &str| serde_json::json!({"url": URL, "sha1": sha1_hex(t.as_bytes()), "size": t.len()});
        let index = r#"{"objects": {}}"#;
        write(core.paths().assets_dir().join("indexes/i.json"), index);
        let mut assets = file(index);
        assets["id"] = "i".into();
        let mut listed = Vec::new();
        for (mc, java) in versions {
            let version = serde_json::json!({
                "id": mc, "type": "release", "mainClass": "x", "libraries": [],
                "arguments": {"game": [], "jvm": []},
                "assetIndex": assets, "downloads": {"client": file("client")},
                "javaVersion": {"component": "java-runtime", "majorVersion": java},
            })
            .to_string();
            listed.push(serde_json::json!({"id": mc, "type": "release", "url": URL, "sha1": sha1_hex(version.as_bytes())}));
            let dir = core.paths().versions_dir().join(mc);
            write(dir.join(format!("{mc}.json")), &version);
            write(dir.join(format!("{mc}.jar")), "client");
        }
        let latest = versions[0].0;
        let manifest = serde_json::json!({
            "latest": {"release": latest, "snapshot": latest}, "versions": listed,
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;
        for major in javas.iter().map(u32::to_string) {
            // Written by another process: a program that this one still has open to write, or a
            // child of another test, cannot be run.
            let made = std::process::Command::new("sh")
                .args(["-c", r#"mkdir -p "$1" && cd "$1" && printf '#!/bin/sh\necho java.version = %s.0.1 >&2\n' "$2" > java && chmod +x java"#, "sh"])
                .arg(core.paths().java_dir().join(&major).join("bin"))
                .arg(&major)
                .status()
                .unwrap();
            assert!(made.success());
        }
    }

    /// Another computer, user name or drive letter: the data folder is somewhere else, with its
    /// Java inside. The instance keeps the old path of the one that Doctor gave it.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_java_of_shard_is_found_after_the_data_folder_moves() {
        use crate::testutil::core_un_intento;
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));

        // A Minecraft that asks for Java 17 and the Java 17 and 21 of Shard, all on the disk.
        let core = core_un_intento(&old, true).await;
        seed_versions(&core, &[("1.20.4", 17)], &[17, 21]).await;
        core.add_offline_account("Steve").await.unwrap();
        let id = crate::testutil::instance(&core, "Mods").await;
        let java_21 = core.paths().java_dir().join("21/bin/java");
        core.update_instance(&id, |i| {
            i.game.mc = "1.20.4".into();
            i.java.path = Some(java_21.clone());
        })
        .await
        .unwrap();
        let program = async |core: &Core| {
            let opts = LaunchOptions::default();
            core.prepare_launch(&id, &opts).await.unwrap().1.program
        };
        assert_eq!(program(&core).await, java_21);
        drop(core);

        std::fs::rename(&old, &new).unwrap();
        let core = core_un_intento(&new, true).await;
        let java_21 = core.paths().java_dir().join("21/bin/java");
        assert_eq!(program(&core).await, java_21);

        // One that is not in a `java/<version>/` folder is never changed for another.
        let chosen = dir.path().join("jdk-21/bin/java");
        core.update_instance(&id, |i| i.java.path = Some(chosen.clone()))
            .await
            .unwrap();
        assert_eq!(program(&core).await, chosen);
    }

    /// A mod of 1.20.4 asked for Java 21 and Doctor gave it to the instance: a newer Minecraft that
    /// asks for Java 25 cannot open with it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_java_of_shard_older_than_the_new_version_needs_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), true).await;
        seed_versions(&core, &[("1.20.4", 17), ("26.1", 25)], &[17, 21, 25]).await;
        core.add_offline_account("Steve").await.unwrap();
        let id = crate::testutil::instance(&core, "Mods").await;
        let game = |mc: &str| GameVersion {
            mc: mc.into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        };
        let program = async || {
            let opts = LaunchOptions::default();
            core.prepare_launch(&id, &opts).await.unwrap().1.program
        };
        let java = |major: &str| core.paths().java_dir().join(major).join("bin/java");
        core.change_instance_version(&id, game("1.20.4"), None)
            .await
            .unwrap();
        let fix = crate::doctor::FixAction::InstallJava { major: 21 };
        core.apply_fix(&id, &fix).await.unwrap();
        assert_eq!(program().await, java("21"));

        core.change_instance_version(&id, game("26.1"), None)
            .await
            .unwrap();
        assert_eq!(program().await, java("25"));

        // One that is not in a `java/<version>/` folder is never changed for another. Neither is one
        // of another program in a folder with that shape, as the ones of mise.
        let chosen = dir.path().join("jdk-21/bin/java");
        let of_mise = dir.path().join("mise/installs/java/21/bin/java");
        std::fs::create_dir_all(of_mise.parent().unwrap()).unwrap();
        std::fs::write(&of_mise, "").unwrap();
        for chosen in [chosen, of_mise] {
            core.update_instance(&id, |i| i.java.path = Some(chosen.clone()))
                .await
                .unwrap();
            assert_eq!(program().await, chosen);
        }
    }

    /// Leaves Forge `build` of `mc` installed, as its installer does: its jar in `installers/` and
    /// its version, which inherits the Java from Minecraft.
    #[cfg(unix)]
    fn seed_forge(core: &Core, mc: &str, build: &str) {
        use std::io::Write;
        let id = format!("{mc}-forge-{build}");
        let version = serde_json::json!({
            "id": id, "inheritsFrom": mc, "type": "release", "mainClass": "y", "libraries": [],
            "arguments": {"game": [], "jvm": []},
        })
        .to_string();
        let dir = core.paths().versions_dir().join(&id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{id}.json")), &version).unwrap();
        let installers = core.paths().installers_dir();
        std::fs::create_dir_all(&installers).unwrap();
        let jar = installers.join(format!("forge-{mc}-{build}-installer.jar"));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(jar).unwrap());
        for name in ["install_profile.json", "version.json"] {
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file(name, options).unwrap();
            zip.write_all(version.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    /// A mod of 1.20.1 asked for Java 21 and Doctor gave it to the instance: the Forge of an older
    /// Minecraft does not start with it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_java_given_for_a_mod_is_not_used_with_the_forge_of_an_older_version() {
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), true).await;
        let versions = [("1.20.1", 17), ("1.20.4", 17), ("1.16.5", 8)];
        seed_versions(&core, &versions, &[8, 17, 21]).await;
        core.add_offline_account("Steve").await.unwrap();
        let forge = |mc: &str, build: &str| {
            seed_forge(&core, mc, build);
            GameVersion {
                mc: mc.into(),
                loader: LoaderKind::Forge,
                loader_version: Some(build.into()),
                extra: Default::default(),
            }
        };
        let (new, old) = (forge("1.20.1", "47.4.0"), forge("1.16.5", "36.2.42"));
        let program = async |id: &str| {
            let opts = LaunchOptions::default();
            core.prepare_launch(id, &opts).await.unwrap().1.program
        };
        let java = |major: &str| core.paths().java_dir().join(major).join("bin/java");

        // One that was always of 1.16.5.
        let other = crate::testutil::instance(&core, "Old").await;
        core.change_instance_version(&other, old.clone(), None)
            .await
            .unwrap();
        assert_eq!(program(&other).await, java("8"));

        let id = crate::testutil::instance(&core, "Mods").await;
        core.change_instance_version(&id, new, None).await.unwrap();
        assert_eq!(program(&id).await, java("17"));
        let fix = crate::doctor::FixAction::InstallJava { major: 21 };
        core.apply_fix(&id, &fix).await.unwrap();
        assert_eq!(program(&id).await, java("21"));

        // The mods of a version that asks for the same Java may still need it.
        let same = forge("1.20.4", "49.2.0");
        core.change_instance_version(&id, same.clone(), None)
            .await
            .unwrap();
        assert_eq!(program(&id).await, java("21"));

        core.change_instance_version(&id, old.clone(), None)
            .await
            .unwrap();
        assert_eq!(program(&id).await, java("8"));

        // One that is not in a `java/<version>/` folder stays.
        core.change_instance_version(&id, same, None).await.unwrap();
        let chosen = dir.path().join("jdk-21/bin/java");
        core.update_instance(&id, |i| i.java.path = Some(chosen.clone()))
            .await
            .unwrap();
        core.change_instance_version(&id, old, None).await.unwrap();
        assert_eq!(program(&id).await, chosen);
    }

    #[test]
    fn mac_pone_xstartonfirstthread() {
        let args = args_for(load("mojang/1.20.1.json"), &instance(), None, Os::Osx);
        assert!(args.contains(&"-XstartOnFirstThread".to_owned()));
    }

    /// Up to 1.12.2 the game uses LWJGL 2, which needs the AWT event loop on the first thread.
    /// Only LWJGL 3 wants the game there, and its versions ask for it in their JSON.
    #[test]
    fn mac_does_not_start_lwjgl_2_on_the_first_thread() {
        for version in ["1.8.9", "1.12.2"] {
            let args = args_for(
                load(&format!("mojang/{version}.json")),
                &instance(),
                None,
                Os::Osx,
            );
            assert!(
                !args.contains(&"-XstartOnFirstThread".to_owned()),
                "{version}: {args:?}"
            );
        }
    }

    /// The game reads `--quickPlayMultiplayer` as `host:port`: an IPv6 address needs its brackets,
    /// or the port is taken as part of the address.
    #[test]
    fn quick_play_keeps_the_brackets_of_an_ipv6_server() {
        let args = args_for(
            load("mojang/1.20.1.json"),
            &instance(),
            Some("[2001:db8::1]:25565"),
            Os::Linux,
        );
        let at = args
            .iter()
            .position(|a| a == "--quickPlayMultiplayer")
            .unwrap();
        assert_eq!(args[at + 1], "[2001:db8::1]:25565");
    }

    #[test]
    fn servidores() {
        assert_eq!(parse_server("mc.org").unwrap(), ("mc.org".into(), 25565));
        assert_eq!(
            parse_server("mc.org:1234").unwrap(),
            ("mc.org".into(), 1234)
        );
        assert_eq!(parse_server("[::1]:7").unwrap(), ("::1".into(), 7));
        assert!(parse_server("mc.org:x").is_err());
        assert!(parse_server("").is_err());
    }

    #[test]
    fn quick_play_gets_the_address_as_it_was_written() {
        for (written, expected) in [
            ("mc.example.org", "mc.example.org"),
            (" mc.example.org ", "mc.example.org"),
            ("mc.example.org:25565", "mc.example.org:25565"),
            ("mc.example.org:25570", "mc.example.org:25570"),
            ("müller.example", "müller.example"),
            ("2001:db8::1", "2001:db8::1"),
            ("[2001:db8::1]", "[2001:db8::1]"),
            ("[2001:db8::1]:25565", "[2001:db8::1]:25565"),
            // The game does not take these as they are written.
            ("[mc.example.org]", "mc.example.org:25565"),
            ("mc.example.org:+25570", "mc.example.org:25570"),
        ] {
            assert_eq!(quick_play_address(written).unwrap(), expected, "{written}");
        }
        assert!(quick_play_address("mc.example.org:x").is_err());
    }

    #[test]
    fn mascara_y_crash() {
        assert_eq!(mask("--accessToken abc123", "abc123"), "--accessToken ***");
        assert_eq!(mask("x 0 y", "0"), "x 0 y");
        assert_eq!(
            crate::logs::crash_report_path(
                "#@!@# Game crashed! Crash report saved to: #@!@# /g/crash-reports/c.txt"
            ),
            Some(PathBuf::from("/g/crash-reports/c.txt"))
        );
        let _ = GameVersion {
            mc: "1".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        };
    }

    #[test]
    fn rele_oculta_el_token_en_cada_linea() {
        let input: &[u8] =
            b"arranca --accessToken tok123 ok\n\xff binario tok123tok123\nsin salto tok123";
        let mut out = Vec::new();
        relay_masked(input, &mut out, "tok123").unwrap();
        assert_eq!(
            out,
            b"arranca --accessToken *** ok\n\xff binario ******\nsin salto ***".to_vec()
        );
        let mut same = Vec::new();
        relay_masked(&b"x\n"[..], &mut same, "").unwrap();
        assert_eq!(same, b"x\n");
    }

    #[test]
    fn substitute_casos_borde() {
        let vars: HashMap<&str, String> = [
            ("a", "1".to_owned()),
            ("b", "2".to_owned()),
            ("vacia", String::new()),
        ]
        .into();
        // Adjacent and empty.
        assert_eq!(substitute("${a}${b}", &vars), "12");
        assert_eq!(substitute("x${vacia}y", &vars), "xy");
        // Unknown ones (including the empty name) are left as they are and do not cut the following
        // ones.
        assert_eq!(substitute("${nada}-${a}", &vars), "${nada}-1");
        assert_eq!(substitute("${}${a}", &vars), "${}1");
        // `${` unclosed: the rest is copied untouched.
        assert_eq!(substitute("pre ${a", &vars), "pre ${a");
        assert_eq!(substitute("${a} ${", &vars), "1 ${");
        // Un `$` o `{` sueltos no son variables.
        assert_eq!(substitute("$a {b} $", &vars), "$a {b} $");
    }

    #[test]
    fn mask_bytes_casos_borde() {
        // Empty or 1-byte secret: it is not masked (it would cover almost the whole log).
        assert_eq!(mask_bytes(b"abc", b""), b"abc");
        assert_eq!(mask_bytes(b"a0b0", b"0"), b"a0b0");
        // At the end of the line, with and without a line break.
        assert_eq!(mask_bytes(b"clave tok\n", b"tok"), b"clave ***\n");
        assert_eq!(mask_bytes(b"x tok", b"tok"), b"x ***");
        // Repeated and overlapping: no text is lost or duplicated.
        assert_eq!(mask_bytes(b"tok tok", b"tok"), b"*** ***");
        assert_eq!(mask_bytes(b"aaaa", b"aa"), b"******");
        assert_eq!(mask_bytes(b"aaa", b"aa"), b"***a");
        // Line shorter than the secret.
        assert_eq!(mask_bytes(b"to", b"tok"), b"to");
    }

    fn launch_logs(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("launch-"))
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn open_new_log_no_pierde_logs_en_el_mismo_segundo() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Three launches in a row: the first two `latest.log` must be archived even if both renames
        // fall in the same second.
        for contenido in ["primero", "segundo", ""] {
            let file = open_new_log(dir).await.unwrap();
            assert!(file.is_some());
            std::fs::write(dir.join("latest.log"), contenido).unwrap();
        }
        let mut archivados: Vec<String> = launch_logs(dir)
            .iter()
            .map(|n| std::fs::read_to_string(dir.join(n)).unwrap())
            .collect();
        archivados.sort();
        assert_eq!(archivados, ["primero", "segundo"]);
    }

    #[tokio::test]
    async fn open_new_log_conserva_los_ultimos_kept_logs() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for i in 0..12 {
            std::fs::write(dir.join(format!("launch-10000000{i:02}.log")), "").unwrap();
        }
        std::fs::write(dir.join("otro.txt"), "").unwrap();
        std::fs::write(dir.join("latest.log"), "último").unwrap();
        open_new_log(dir).await.unwrap();
        let quedan = launch_logs(dir);
        assert_eq!(quedan.len(), KEPT_LOGS);
        // The oldest are deleted and the newly archived one is kept.
        assert!(!quedan.contains(&"launch-1000000000.log".to_owned()));
        assert!(!quedan.contains(&"launch-1000000002.log".to_owned()));
        assert!(quedan.contains(&"launch-1000000011.log".to_owned()));
        assert!(
            quedan
                .iter()
                .any(|n| std::fs::read_to_string(dir.join(n)).unwrap() == "último")
        );
        assert!(dir.join("otro.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("latest.log")).unwrap(), "");
    }

    #[tokio::test]
    async fn open_new_log_ordena_los_sufijos_por_numero() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Twelve archived from the same second (`S`, `S-1` … `S-11`) and the `latest.log` that is
        // archived now: three are in excess, and they are those with the lowest number (not `-10`
        // and `-11`, which are newer).
        std::fs::write(dir.join("launch-1000000000.log"), "").unwrap();
        for n in 1..=11 {
            std::fs::write(dir.join(format!("launch-1000000000-{n}.log")), "").unwrap();
        }
        std::fs::write(dir.join("latest.log"), "nuevo").unwrap();
        open_new_log(dir).await.unwrap();
        let quedan = launch_logs(dir);
        assert_eq!(quedan.len(), KEPT_LOGS);
        for n in ["", "-1", "-2"] {
            assert!(
                !quedan.contains(&format!("launch-1000000000{n}.log")),
                "{n} debía borrarse"
            );
        }
        for n in 3..=11 {
            assert!(
                quedan.contains(&format!("launch-1000000000-{n}.log")),
                "-{n} debía quedarse"
            );
        }
    }

    #[tokio::test]
    async fn open_new_log_ignora_lo_que_no_es_un_log_de_lanzamiento() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for i in 0..KEPT_LOGS - 1 {
            std::fs::write(dir.join(format!("launch-10000000{i:02}.log")), "").unwrap();
        }
        // With the archiving there are exactly `KEPT_LOGS`: foreign ones must not push the deletion
        // of a real log.
        for ajeno in ["launch-notas.txt", "launch-x.log"] {
            std::fs::write(dir.join(ajeno), "ajeno").unwrap();
        }
        std::fs::write(dir.join("latest.log"), "").unwrap();
        open_new_log(dir).await.unwrap();
        assert_eq!(launch_logs(dir).len(), KEPT_LOGS + 2);
        assert!(dir.join("launch-1000000000.log").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("launch-notas.txt")).unwrap(),
            "ajeno"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("launch-x.log")).unwrap(),
            "ajeno"
        );
    }

    #[tokio::test]
    async fn open_new_log_rota_primero_el_sin_sufijo() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // `launch-S.log` is earlier than `launch-S-1.log` (same second, archived later).
        std::fs::write(dir.join("launch-1000000000.log"), "").unwrap();
        std::fs::write(dir.join("launch-1000000000-1.log"), "").unwrap();
        for i in 1..KEPT_LOGS - 1 {
            std::fs::write(dir.join(format!("launch-10000000{i:02}.log")), "").unwrap();
        }
        std::fs::write(dir.join("latest.log"), "").unwrap();
        open_new_log(dir).await.unwrap();
        let quedan = launch_logs(dir);
        assert_eq!(quedan.len(), KEPT_LOGS);
        assert!(!quedan.contains(&"launch-1000000000.log".to_owned()));
        assert!(quedan.contains(&"launch-1000000000-1.log".to_owned()));
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, weird_string};

    /// Names that start with `launch-` but are not a launch log.
    const AJENOS: [&str; 7] = [
        "launch-notas.txt",
        "launch-x.log",
        "launch-.log",
        "launch--1.log",
        "launch-1000000000-a.log",
        "launch-1000000000-1-2.log",
        "launch-1000000000.log.bak",
    ];

    /// Delivers the bytes in pieces of the given sizes (rotating), like a pipe.
    struct Chunked<'a> {
        data: &'a [u8],
        pos: usize,
        sizes: &'a [usize],
        turn: usize,
    }

    impl std::io::Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let size = self.sizes[self.turn % self.sizes.len()];
            self.turn += 1;
            let n = size.min(buf.len()).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    /// Piece of the game output: the whole token, a prefix or a suffix of its own, characters
    /// taken from it (whether or not they form the token) or any bytes. The indexes are resolved
    /// against the token in `armar`.
    #[derive(Debug, Clone)]
    enum Pieza {
        Token,
        Prefijo(prop::sample::Index),
        Sufijo(prop::sample::Index),
        DelToken(Vec<prop::sample::Index>),
        Bytes(Vec<u8>),
    }

    impl Arbitrary for Pieza {
        type Parameters = ();
        type Strategy = BoxedStrategy<Pieza>;

        fn arbitrary_with((): ()) -> Self::Strategy {
            prop_oneof![
                3 => Just(Pieza::Token),
                3 => any::<prop::sample::Index>().prop_map(Pieza::Prefijo),
                1 => any::<prop::sample::Index>().prop_map(Pieza::Sufijo),
                3 => prop::collection::vec(any::<prop::sample::Index>(), 0..8).prop_map(Pieza::DelToken),
                2 => prop::collection::vec(any::<u8>(), 0..12).prop_map(Pieza::Bytes),
            ]
            .boxed()
        }
    }

    /// Tokens: short hexadecimals (with repetitions that are easy to paste together), of the JWT
    /// alphabet (base64url and `.`) and sometimes as long as a real JWT, which no fixed-size
    /// window or carry-over covers.
    fn token() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => "[0-9a-f]{6,40}",
            3 => "[A-Za-z0-9._-]{6,40}",
            1 => "[A-Za-z0-9._-]{300,1500}",
        ]
    }

    fn armar(pieces: &[Pieza], secret: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for p in pieces {
            match p {
                Pieza::Token => out.extend_from_slice(secret),
                // Propios: de 1 a len-1 bytes.
                Pieza::Prefijo(i) => {
                    out.extend_from_slice(&secret[..1 + i.index(secret.len() - 1)]);
                }
                Pieza::Sufijo(i) => {
                    out.extend_from_slice(&secret[1 + i.index(secret.len() - 1)..]);
                }
                Pieza::DelToken(ix) => {
                    out.extend(ix.iter().map(|i| secret[i.index(secret.len())]));
                }
                Pieza::Bytes(b) => out.extend_from_slice(b),
            }
        }
        out
    }

    /// Oracle: each occurrence of the token, from left to right and without overlaps, becomes
    /// `***`. Since the token has no `\n`, it makes no difference to do it by lines.
    fn reemplazar(input: &[u8], secret: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = input;
        while let Some(at) = rest.windows(secret.len()).position(|w| w == secret) {
            out.extend_from_slice(&rest[..at]);
            out.extend_from_slice(b"***");
            rest = &rest[at + secret.len()..];
        }
        out.extend_from_slice(rest);
        out
    }

    /// Nombres `launch-*` de `dir`, ordenados.
    fn launch_logs(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("launch-"))
            .collect();
        names.sort();
        names
    }

    /// `AsyncRead` that delivers the bytes in pieces of the given sizes (rotating).
    struct ChunkedAsync {
        data: Vec<u8>,
        pos: usize,
        sizes: Vec<usize>,
        turn: usize,
    }

    impl tokio::io::AsyncRead for ChunkedAsync {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let size = self.sizes[self.turn % self.sizes.len()];
            self.turn += 1;
            let n = size.min(buf.remaining()).min(self.data.len() - self.pos);
            buf.put_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// Output without line breaks (or with few): pieces of characters of 1, 2 and 4 bytes
    /// repeated up to about 400 KiB, so that the limit falls anywhere, also inside a character.
    fn texto_largo() -> impl Strategy<Value = String> {
        let pieza = (
            prop::sample::select(&['a', 'é', '€', '😀', '\n'][..]),
            1usize..60_000,
        )
            .prop_map(|(c, n)| {
                if c == '\n' {
                    "\n".to_owned()
                } else {
                    c.to_string().repeat(n)
                }
            });
        prop::collection::vec(pieza, 1..8).prop_map(|v| v.concat())
    }

    /// What `spawn_reader` emits with that input, in order.
    fn lineas_del_juego(data: Vec<u8>, sizes: Vec<usize>) -> Vec<String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
            spawn_reader(
                ChunkedAsync {
                    data,
                    pos: 0,
                    sizes,
                    turn: 0,
                },
                LogStream::Stdout,
                tx,
            );
            let mut lines = Vec::new();
            while let Some((_, line)) = rx.recv().await {
                lines.push(line);
                // A reader that does not finish would fill this endlessly.
                assert!(lines.len() < 10_000, "el lector no termina");
            }
            lines
        })
    }

    /// An input that ends in the middle of a UTF-8 character (the game dies mid-write) ends the
    /// reader, without invented lines.
    #[test]
    fn el_lector_termina_si_la_entrada_acaba_en_medio_de_un_caracter() {
        for data in [&b"hola\xc3"[..], b"\xe2\x82", b"\xf0"] {
            assert!(
                lineas_del_juego(data.to_vec(), vec![3]).is_empty(),
                "{data:?}"
            );
        }
        // The complete lines from before do arrive.
        let lines = lineas_del_juego(b"uno\ndos\r\nhola\xc3".to_vec(), vec![2]);
        assert_eq!(lines, ["uno", "dos"]);
    }

    /// Each write that the relay makes.
    #[derive(Default)]
    struct Escrituras(Vec<Vec<u8>>);

    impl std::io::Write for Escrituras {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.push(buf.to_vec());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    proptest! {
        #![proptest_config(config(24))]

        /// A line without `\n` (or with very few) does not reach the console whole: each line has
        /// at most `MAX_LINE` bytes, nothing is lost or invented (except the `\n`) and no character
        /// is split.
        #[test]
        fn el_lector_acota_las_lineas(
            text in texto_largo(),
            sizes in prop::collection::vec(1usize..70_000, 1..5),
        ) {
            let lines = lineas_del_juego(text.clone().into_bytes(), sizes);
            prop_assert!(lines.iter().all(|l| l.len() <= MAX_LINE));
            prop_assert_eq!(lines.concat(), text.replace('\n', ""));
        }

        /// The relay writes at most `MAX_LINE` bytes at once, even if the token falls exactly on
        /// the edge of a cut, and only changes the token to `***`.
        #[test]
        fn el_rele_acota_las_lineas_y_enmascara_en_el_corte(
            secret in "[A-Za-z0-9._-]{6,40}",
            before in (MAX_LINE - 45)..(MAX_LINE + 45),
            filler in prop::sample::select(&[b'a', b'\r', 0xffu8][..]),
            extra in 0usize..3 * MAX_LINE,
            read_sizes in prop::collection::vec(1usize..70_000, 1..5),
        ) {
            let mut input = vec![filler; before];
            input.extend_from_slice(secret.as_bytes());
            input.extend(std::iter::repeat_n(filler, extra));
            input.extend_from_slice(secret.as_bytes());
            let reader = std::io::BufReader::with_capacity(
                8 * 1024,
                Chunked { data: &input, pos: 0, sizes: &read_sizes, turn: 0 },
            );
            let mut out = Escrituras::default();
            relay_masked(reader, &mut out, &secret).unwrap();
            prop_assert!(out.0.iter().all(|w| w.len() <= MAX_LINE));
            prop_assert_eq!(out.0.concat(), reemplazar(&input, secret.as_bytes()));
        }
    }

    proptest! {
        #![proptest_config(config(256))]

        /// Without known variables the argument stays the same; a known one is substituted and what
        /// is around it does not change.
        #[test]
        fn sustituciones(
            arg in "([a-z${}_]|\\PC){0,40}",
            pre in "[^$]{0,10}",
            post in "[^$]{0,10}",
            value in "\\PC{0,10}",
        ) {
            prop_assert_eq!(substitute(&arg, &HashMap::new()), arg.clone());
            let vars = HashMap::from([("auth_token", value.clone())]);
            let _ = substitute(&arg, &vars);
            let out = substitute(&format!("{pre}${{auth_token}}{post}"), &vars);
            prop_assert_eq!(out, format!("{pre}{value}{post}"));
        }

        /// The secret (a token: no `*`) never remains in what is written.
        #[test]
        fn el_secreto_no_se_escapa(
            line in prop::collection::vec(prop::sample::select(&[b'a', b'b', b'c', b'*', 0xff][..]), 0..40),
            secret in "[abc]{2,4}",
        ) {
            let masked = mask_bytes(&line, secret.as_bytes());
            prop_assert!(!masked.windows(secret.len()).any(|w| w == secret.as_bytes()));
            let text = String::from_utf8_lossy(&line).into_owned();
            prop_assert!(!mask(&text, &secret).contains(&secret));
        }

        /// The relay of detached games writes the game output with the token replaced by `***` and
        /// nothing else, whatever the chunking of the reads, whether there are non-UTF-8 bytes or
        /// the final line break is missing. The result is compared with a left-to-right
        /// replacement, without overlaps, over the whole input; in between there are prefixes and
        /// suffixes of the token and noise with the same characters (`aaab123` with `aab123`).
        #[test]
        fn el_rele_solo_cambia_el_token(
            secret in token(),
            pieces in prop::collection::vec(any::<Pieza>(), 0..24),
            cap in 1usize..9,
            read_sizes in prop::collection::vec(1usize..9, 1..6),
        ) {
            let input = armar(&pieces, secret.as_bytes());
            let reader = std::io::BufReader::with_capacity(cap, Chunked { data: &input, pos: 0, sizes: &read_sizes, turn: 0 });
            let mut out = Vec::new();
            relay_masked(reader, &mut out, &secret).unwrap();
            prop_assert!(!out.windows(secret.len()).any(|w| w == secret.as_bytes()));
            prop_assert_eq!(out, reemplazar(&input, secret.as_bytes()));
        }

        /// `launch-<stamp>[-<n>].log` that already existed (also those of the same second, `now`)
        /// plus several launches in a row: no earlier log is lost as long as it is not rotated
        /// (fewer than `KEPT_LOGS`). The names use the real clock (`now_secs`): if the second
        /// changes in the middle of the case the property still holds, but that case does not
        /// exercise the collisions created beforehand.
        #[test]
        fn los_lanzamientos_seguidos_no_pierden_logs(
            had_latest in any::<bool>(),
            same_second in prop::collection::btree_set(0u32..6, 0..6),
            launches in 1usize..5,
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let now = crate::fsutil::now_secs();
            let mut expected = Vec::new();
            for n in &same_second {
                let name = if *n == 0 { format!("launch-{now}.log") } else { format!("launch-{now}-{n}.log") };
                std::fs::write(dir.join(name), format!("previo-{n}")).unwrap();
                expected.push(format!("previo-{n}"));
            }
            if had_latest {
                std::fs::write(dir.join("latest.log"), "inicial").unwrap();
                expected.push("inicial".to_owned());
            }
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            for i in 0..launches {
                prop_assert!(rt.block_on(open_new_log(dir)).unwrap().is_some());
                // The new `latest.log` starts empty.
                prop_assert_eq!(std::fs::read(dir.join("latest.log")).unwrap(), b"");
                std::fs::write(dir.join("latest.log"), format!("lanzamiento-{i}")).unwrap();
                if i + 1 < launches {
                    expected.push(format!("lanzamiento-{i}"));
                }
            }
            let mut archived: Vec<String> = launch_logs(dir)
                .iter()
                .map(|n| std::fs::read_to_string(dir.join(n)).unwrap())
                .collect();
            archived.sort();
            expected.sort();
            prop_assert_eq!(archived, expected);
        }

        /// With more than `KEPT_LOGS` archived, the oldest are deleted according to the real order
        /// (second, and within the second the one without suffix first and then `-1`, `-2`… as
        /// numbers); the newly archived one and what does not fit `launch-<segundo>[-<n>].log`
        /// (even if it starts with `launch-`) neither counts nor is deleted.
        #[test]
        fn la_rotacion_borra_los_mas_antiguos(
            // (second, suffix): 0 = no suffix. Few seconds and suffixes up to 40 so that there are
            // more than 10 files in the same second.
            old in prop::collection::btree_set((0u32..4, 0u32..40), 0..45),
            ajenos in prop::collection::btree_set(0usize..AJENOS.len(), 0..AJENOS.len()),
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let name = |(s, n): (u32, u32)| {
                let stamp = 1_000_000_000 + s;
                if n == 0 { format!("launch-{stamp}.log") } else { format!("launch-{stamp}-{n}.log") }
            };
            for key in &old {
                std::fs::write(dir.join(name(*key)), "").unwrap();
            }
            std::fs::write(dir.join("otro.txt"), "ajeno").unwrap();
            for i in &ajenos {
                std::fs::write(dir.join(AJENOS[*i]), "ajeno").unwrap();
            }
            std::fs::write(dir.join("latest.log"), "nuevo").unwrap();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(open_new_log(dir)).unwrap();

            // The archive is from now: newer than any of `old`.
            let keep = (KEPT_LOGS - 1).min(old.len());
            let mut expected: Vec<String> = old.iter().rev().take(keep).map(|k| name(*k)).collect();
            let archived: Vec<String> = launch_logs(dir)
                .into_iter()
                .filter(|n| std::fs::read_to_string(dir.join(n)).unwrap() == "nuevo")
                .collect();
            prop_assert_eq!(archived.len(), 1, "el recién archivado debe sobrevivir");
            expected.extend(archived);
            expected.extend(ajenos.iter().map(|i| AJENOS[*i].to_owned()));
            expected.sort();
            prop_assert_eq!(launch_logs(dir), expected);
            prop_assert_eq!(std::fs::read_to_string(dir.join("otro.txt")).unwrap(), "ajeno");
        }

        #[test]
        fn servidores_cualquiera(s in prop_oneof![weird_string(), "\\[?[a-z0-9.:]{0,12}\\]?(:[0-9]{0,6})?"]) {
            if let Ok((host, _)) = parse_server(&s) {
                prop_assert!(!host.is_empty() || s.trim().starts_with('['));
            }
        }
    }

    proptest! {
        #![proptest_config(config(256))]

        /// An exit is a failure if there is a crash report, a code ≠ 0 or a signal that Shard did
        /// not ask for; the signal that is reported is the one that killed the game, and none if
        /// Shard asked for it.
        #[test]
        fn el_cierre_por_senal_es_un_fallo_salvo_si_lo_pidio_shard(
            has_report in any::<bool>(),
            code in proptest::option::of(any::<i32>()),
            signal in proptest::option::of(1i32..65),
            asked in any::<bool>(),
        ) {
            let fallo = crash_of(has_report, code, signal, asked);
            let por_senal = signal.is_some() && !asked;
            prop_assert_eq!(
                fallo.is_some(),
                has_report || code.is_some_and(|c| c != 0) || por_senal
            );
            if let Some(avisada) = fallo {
                prop_assert_eq!(avisada, signal.filter(|_| !asked));
            }
        }
    }

    /// BoL prints the sign-out warning twice per `play` (cli.py, then launch.py) and always
    /// before `Starting Minecraft …`: one decision per game, from the first line.
    #[test]
    fn xbox_la_primera_linea_de_sesion_decide() {
        let fuera = "warn   Signed out by this update: Xbox Live now signs in another way.";
        let pide = "info   Sign in with:  bedrock-on-linux login";
        let otra = "warn   No Microsoft account is linked, so Minecraft starts in offline mode.";
        let empieza = "info   Starting Minecraft \u{2026}";
        let mut w = XboxWatch {
            active: true,
            ..Default::default()
        };
        let vistas: Vec<bool> = [
            "info   Checking for an update \u{2026}",
            fuera,
            pide,
            otra,
            empieza,
        ]
        .iter()
        .filter_map(|l| w.line(l))
        .collect();
        assert_eq!(vistas, [true]);
        let mut w = XboxWatch {
            active: true,
            ..Default::default()
        };
        assert_eq!(w.line(empieza), Some(false));
        assert_eq!(w.line(fuera), None, "ya decidió");
        // Java, Horizon and the other engines: nothing.
        let mut w = XboxWatch::default();
        for l in [fuera, pide, empieza] {
            assert_eq!(w.line(l), None, "{l}");
        }
    }

    #[test]
    fn el_cierre_normal_no_es_un_fallo() {
        assert_eq!(crash_of(false, Some(0), None, false), None);
        assert_eq!(crash_of(false, Some(0), None, true), None);
        assert_eq!(crash_of(false, None, None, false), None);
    }

    #[cfg(unix)]
    #[test]
    fn nombres_de_las_senales_comunes() {
        assert_eq!(signal_name(libc::SIGSEGV), Some("SIGSEGV"));
        assert_eq!(signal_name(libc::SIGABRT), Some("SIGABRT"));
        assert_eq!(signal_name(libc::SIGKILL), Some("SIGKILL"));
        assert_eq!(signal_name(0), None);
        assert_eq!(signal_name(1000), None);
    }
}
