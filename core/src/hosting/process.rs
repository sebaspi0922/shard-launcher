//! Process of an own server: the `__host-run` supervisor, the orderly stop and the
//! cross-process record (`.run.json`). See docs/jugar-con-amigos.md, «Procesos».
//!
//! The server does not depend on the window or the CLI that starts it:
//! `Core::start_hosted_server` launches the own executable detached with [`HOST_RUN_ARG`], like
//! the log relay of `launch --detach`. That supervisor opens the server with piped input and
//! keeps it open, copies its output to `server/logs/shard-console.log` and serves typed
//! commands over the control channel (`control.rs`). With `stop` it writes `stop` to the
//! console, waits for the deadline and, if the server did not exit, kills its process group.
//!
//! While it lives, the supervisor holds `.run.lock`. The system releases the lock when the
//! process dies, so knowing whether it is still alive does not depend on a pid that may have
//! been reused, and two supervisors of the same server cannot coexist. It is also the only one
//! that writes `.run.json`: there are no two writes of the record at once. If the supervisor
//! dies suddenly and the server stays alive, the record keeps the server's pid with its start
//! time and its executable, which are compared with the system's before treating it as alive or
//! killing it.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::{ChildStdin, Command};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::Instant;

use super::WORK_DIR;
use super::consent::write_eula_txt;
use super::control::{self, Reply, Request};
use crate::events::LogStream;
use crate::fsutil::{now_secs, read_json, write_json};
use crate::launch::{ask_to_close, detach, kill_group, spawn_reader};
use crate::launcher::Core;
use crate::{Error, Result};

/// First argument of supervisor mode: `<exe> __host-run <carpeta> -- <programa> [args…]`. Every
/// executable that calls `Core::start_hosted_server` must handle it in its `main`, before
/// reading its arguments, with [`run_host_supervisor`].
pub const HOST_RUN_ARG: &str = "__host-run";
/// Deadline of the orderly stop before the server is killed.
pub const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(60);

const RUN_FILE: &str = ".run.json";
const LOCK_FILE: &str = ".run.lock";
/// Server output, inside its working folder.
const CONSOLE_LOG: &str = "logs/shard-console.log";
const CONSOLE_LOG_PREVIOUS: &str = "logs/shard-console.1.log";
/// Size at which the console log moves to `.1` and starts again: a server left on for
/// days keeps at most twice this on disk.
const CONSOLE_LOG_MAX: u64 = 16 << 20;
/// Supervisor exit code when another one already holds the lock.
const EXIT_ALREADY_RUNNING: i32 = 3;
/// How long to wait for the supervisor to open the server.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long to wait for the response to `list` and `status`.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// Margin over the stop deadline for the response to `stop`.
const STOP_MARGIN: Duration = Duration::from_secs(15);

/// What is run as the server, with the working folder as the current directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Stopping,
    Stopped,
    /// The server never started (`error`).
    Failed,
}

/// `.run.json`: only the supervisor writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub supervisor_pid: u32,
    pub started_at: i64,
    #[serde(default)]
    pub server_pid: Option<u32>,
    /// Start time of the server process according to the system (Unix seconds).
    #[serde(default)]
    pub server_started_at: Option<i64>,
    #[serde(default)]
    pub server_exe: Option<PathBuf>,
    /// Socket or pipe of the control channel.
    pub control: PathBuf,
    pub state: RunState,
    /// The server already said it is ready.
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub ended_at: Option<i64>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// Whether somebody asked for the stop; if not, the server closed by itself. `None` in the
    /// record of a version that did not save it.
    #[serde(default)]
    pub stop_asked: Option<bool>,
    /// It had to be killed: it did not exit with `stop` within the deadline.
    #[serde(default)]
    pub forced: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub os_error: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostState {
    Stopped,
    Running,
    /// It received `stop` and has not exited yet.
    Stopping,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostStatus {
    pub server_id: String,
    pub state: HostState,
    /// The server already said it is ready: `Done (…)! For help, type "help"` on Java, `Server
    /// started.` on Bedrock [VERIFICAR both with a real server].
    pub ready: bool,
    pub pid: Option<u32>,
    pub started_at: Option<i64>,
    /// `false` with the server alive: its supervisor died suddenly, so there is no console and
    /// `stop` can only signal it.
    pub supervised: bool,
    /// When the server closed by itself in its last run. `None` if it is on, if it was asked to
    /// stop or if it is not known.
    pub ended_at: Option<i64>,
    /// With `ended_at`: its exit code, if it had one (a signal gives none).
    pub exit_code: Option<i32>,
}

/// Respuesta de `list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Players {
    pub online: u32,
    pub max: u32,
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StopOutcome {
    pub server_id: String,
    /// Killed: it did not exit within the deadline or, on Windows, it had no supervisor.
    pub forced: bool,
    pub exit_code: Option<i32>,
}

impl Core {
    /// Starts the server with `launch` under a detached supervisor and returns its state as soon as
    /// the process is open (without waiting for it to be ready).
    ///
    /// Without the EULA accepted by the person it fails with `consent_required` without touching
    /// anything; with the server already running, with `server_running`. On Java servers it writes
    /// `eula=true` to `eula.txt` right before starting.
    pub async fn start_hosted_server(&self, id: &str, launch: ServerLaunch) -> Result<HostStatus> {
        let server = self.hosted_server(id).await?;
        let Some(consent) = &server.eula else {
            return Err(Error::ConsentRequired(server.id));
        };
        let dir = self.hosted_server_dir(&server.id)?;
        if supervisor_alive(&dir) || orphan_server(&dir).await.is_some() {
            return Err(Error::ServerRunning(server.id));
        }
        let work = dir.join(WORK_DIR);
        tokio::fs::create_dir_all(&work)
            .await
            .map_err(|e| Error::io(&work, e))?;
        if server.kind.is_java() {
            write_eula_txt(&work, consent).await?;
        }
        let exe = crate::fsutil::own_exe().map_err(|e| Error::io("current_exe", e))?;
        let mut command = Command::new(&exe);
        command
            .arg(HOST_RUN_ARG)
            .arg(&dir)
            .arg("--")
            .arg(&launch.program)
            .args(&launch.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        detach(&mut command);
        let spawned_at = now_secs();
        let mut supervisor = command.spawn().map_err(|e| Error::io(&exe, e))?;
        let supervisor_pid = supervisor.id();
        let limit = Instant::now() + START_TIMEOUT;
        let this_run =
            |r: &RunRecord| Some(r.supervisor_pid) == supervisor_pid && r.started_at >= spawned_at;
        loop {
            // First whether it exited: that way the record read afterwards is already the last one.
            if let Some(status) = supervisor.try_wait().map_err(|e| Error::io(&exe, e))? {
                if status.code() == Some(EXIT_ALREADY_RUNNING) {
                    return Err(Error::ServerRunning(server.id));
                }
                let record = read_record(&dir).await.filter(this_run);
                return Err(start_error(record, &launch.program));
            }
            let record = read_record(&dir).await.filter(this_run);
            if record.is_some_and(|r| r.server_pid.is_some()) {
                return self.hosted_server_status(&server.id).await;
            }
            if Instant::now() >= limit {
                // The caller hears that the start failed: nothing it started stays up.
                let _ = supervisor.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(5), supervisor.wait()).await;
                if let Some(r) = read_record(&dir).await.filter(this_run)
                    && let Some(pid) = r.server_pid
                    && r.server_alive()
                {
                    kill_group(pid);
                }
                return Err(Error::io(
                    &exe,
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        "the server supervisor did not start the server in time",
                    ),
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// State of the server, whether this process or another started it (the app, the CLI, an
    /// earlier launcher session).
    pub async fn hosted_server_status(&self, id: &str) -> Result<HostStatus> {
        let server = self.hosted_server(id).await?;
        let dir = self.hosted_server_dir(&server.id)?;
        let mut status = HostStatus {
            server_id: server.id,
            state: HostState::Stopped,
            ready: false,
            pid: None,
            started_at: None,
            supervised: false,
            ended_at: None,
            exit_code: None,
        };
        if supervisor_alive(&dir) {
            status.supervised = true;
            let control = control_address(&dir).await;
            match control::ask(&control, &Request::Status, ANSWER_TIMEOUT).await {
                Ok(Reply::Status {
                    state,
                    ready,
                    pid,
                    started_at,
                }) => {
                    status.state = state;
                    status.ready = ready;
                    status.pid = pid;
                    status.started_at = Some(started_at);
                }
                // No response (it is starting or shutting down): what its record says, which it
                // writes when taking the lock and when finishing.
                _ => match read_record(&dir).await {
                    Some(r) => {
                        status.state = r.state.into();
                        status.supervised = status.state != HostState::Stopped;
                        status.ready = r.ready;
                        status.pid = r.server_pid;
                        status.started_at = Some(r.started_at);
                    }
                    None => status.state = HostState::Running,
                },
            }
        } else if let Some(record) = orphan_server(&dir).await {
            status.state = HostState::Running;
            status.ready = record.ready;
            status.pid = record.server_pid;
            status.started_at = Some(record.started_at);
        }
        if status.state == HostState::Stopped
            && let Some(record) = read_record(&dir).await
            && record.state == RunState::Stopped
            && record.stop_asked == Some(false)
        {
            status.ended_at = record.ended_at;
            status.exit_code = record.exit_code;
        }
        Ok(status)
    }

    /// Orderly stop: `stop` through the console and, if after `timeout` the server is still open,
    /// its process group is killed. Without a supervisor (it died suddenly) there is no console:
    /// after checking that the pid is still the server's, it gets SIGTERM and the same deadline
    /// before being killed (Windows: killed at once). If it cannot be killed, `server_running`.
    /// `server_not_running` if it is off.
    pub async fn stop_hosted_server(&self, id: &str, timeout: Duration) -> Result<StopOutcome> {
        let server = self.hosted_server(id).await?;
        let dir = self.hosted_server_dir(&server.id)?;
        if supervisor_alive(&dir) {
            let control = control_address(&dir).await;
            let request = Request::Stop {
                timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            };
            let answer = control::ask(&control, &request, timeout + STOP_MARGIN).await;
            return match answer {
                Ok(Reply::Stopped { forced, exit_code }) => Ok(StopOutcome {
                    server_id: server.id,
                    forced,
                    exit_code,
                }),
                Ok(Reply::Error { message }) => {
                    Err(control_error(&control, io::Error::other(message)))
                }
                Ok(_) => Err(control_error(&control, io::ErrorKind::InvalidData.into())),
                Err(_) if closing(&dir).await => Err(Error::ServerNotRunning(server.id)),
                Err(e) => Err(control_error(&control, e)),
            };
        }
        let Some(record) = orphan_server(&dir).await else {
            return Err(Error::ServerNotRunning(server.id));
        };
        let Some(pid) = record.server_pid else {
            return Err(Error::ServerNotRunning(server.id));
        };
        // Nobody holds its console to type `stop`, but on SIGTERM it saves its world and exits. On
        // Windows nothing asks a program without a window to close: waiting would be for nothing.
        if cfg!(unix) {
            ask_to_close(pid);
            let limit = Instant::now() + timeout;
            while record.server_alive() && Instant::now() < limit {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        let forced = record.server_alive();
        if forced {
            kill_group(pid);
        }
        let limit = Instant::now() + Duration::from_secs(5);
        while record.server_alive() {
            if Instant::now() >= limit {
                return Err(Error::ServerRunning(server.id));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(StopOutcome {
            server_id: server.id,
            forced,
            exit_code: None,
        })
    }

    /// Who is connected, with `list` through the console [VERIFICAR the format in each version; on
    /// Bedrock the names go on the next line, as up to Java 1.12.2].
    pub async fn hosted_server_players(&self, id: &str) -> Result<Players> {
        let server = self.hosted_server(id).await?;
        let dir = self.hosted_server_dir(&server.id)?;
        if !supervisor_alive(&dir) {
            return Err(Error::ServerNotRunning(server.id));
        }
        let control = control_address(&dir).await;
        match control::ask(&control, &Request::List, ANSWER_TIMEOUT * 2).await {
            Ok(Reply::Players(players)) => Ok(players),
            Ok(Reply::Error { message }) => Err(control_error(&control, io::Error::other(message))),
            Ok(_) => Err(control_error(&control, io::ErrorKind::InvalidData.into())),
            Err(_) if closing(&dir).await => Err(Error::ServerNotRunning(server.id)),
            Err(e) => Err(control_error(&control, e)),
        }
    }
}

/// `invite_to_server`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Invitation {
    pub server_id: String,
    pub player: String,
    /// `false`: the player was already on the allowlist.
    pub added: bool,
    /// Where friends join: the public address while the server is published.
    pub address: Option<String>,
}

/// The end of the server's console log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServerLog {
    pub server_id: String,
    /// `None` until the server has started once.
    pub path: Option<PathBuf>,
    pub lines: Vec<String>,
    /// There were more lines before these.
    pub truncated: bool,
}

impl Core {
    /// Adds `player` to the allowlist of the running server (`whitelist add`) and
    /// returns where to join. With the server off it fails with `server_not_running`;
    /// while it is still starting, with `io`, and nobody is added;
    /// a name that is not a Minecraft name, or that has no account, with
    /// `invalid_input`.
    pub async fn invite_to_server(&self, id: &str, player: &str) -> Result<Invitation> {
        let server = self.hosted_server(id).await?;
        let player = player.trim();
        if !valid_player_name(player) {
            return Err(Error::InvalidInput(format!(
                "{player:?} is not a Minecraft name (1 to 16 letters, digits or _)"
            )));
        }
        let dir = self.hosted_server_dir(&server.id)?;
        if !supervisor_alive(&dir) {
            return Err(Error::ServerNotRunning(server.id));
        }
        let control = control_address(&dir).await;
        let request = Request::Allow {
            player: player.to_owned(),
        };
        let added = match control::ask(&control, &request, ANSWER_TIMEOUT * 2).await {
            Ok(Reply::Allowed { added }) => added,
            Ok(Reply::NoSuchPlayer) => {
                return Err(Error::InvalidInput(format!(
                    "there is no Minecraft account named {player}"
                )));
            }
            Ok(Reply::Error { message }) => {
                return Err(control_error(&control, io::Error::other(message)));
            }
            Ok(_) => return Err(control_error(&control, io::ErrorKind::InvalidData.into())),
            Err(_) if closing(&dir).await => return Err(Error::ServerNotRunning(server.id)),
            Err(e) => return Err(control_error(&control, e)),
        };
        Ok(Invitation {
            server_id: server.id,
            player: player.to_owned(),
            added,
            address: server.tunnel.filter(|_| server.publish).map(|t| t.address),
        })
    }

    /// The last `tail` lines of the server's console (`logs/shard-console.log`).
    pub async fn hosted_server_log(&self, id: &str, tail: usize) -> Result<ServerLog> {
        let server = self.hosted_server(id).await?;
        let path = self
            .hosted_server_dir(&server.id)?
            .join(super::WORK_DIR)
            .join(CONSOLE_LOG);
        let text = match tokio::fs::read(&path).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(ServerLog {
                    server_id: server.id,
                    path: None,
                    lines: Vec::new(),
                    truncated: false,
                });
            }
            Err(e) => return Err(Error::io(&path, e)),
        };
        let all: Vec<&str> = text.lines().collect();
        let start = all.len().saturating_sub(tail);
        Ok(ServerLog {
            server_id: server.id,
            lines: all[start..].iter().map(|l| (*l).to_owned()).collect(),
            truncated: start > 0,
            path: Some(path),
        })
    }
}

impl From<RunState> for HostState {
    fn from(state: RunState) -> Self {
        match state {
            RunState::Running => HostState::Running,
            RunState::Stopping => HostState::Stopping,
            RunState::Stopped | RunState::Failed => HostState::Stopped,
        }
    }
}

impl RunRecord {
    /// The server process of this record is still alive: same pid, same start time (with one second
    /// of margin) and same executable. A pid reused by another program does not pass.
    fn server_alive(&self) -> bool {
        let (Some(pid), Some(started_at)) = (self.server_pid, self.server_started_at) else {
            return false;
        };
        // A broken record with the pid of init or the scheduler is not a server.
        if pid <= 1 {
            return false;
        }
        let Some((start, exe)) = process_identity(pid) else {
            return false;
        };
        let same_exe = match (&self.server_exe, exe) {
            (Some(expected), Some(actual)) => *expected == actual,
            // If its executable cannot be read (another user), it is not ours.
            (Some(_), None) => false,
            (None, _) => true,
        };
        (start - started_at).abs() <= 1 && same_exe
    }
}

/// The error of a failed start, with what the supervisor left in the record.
fn start_error(record: Option<RunRecord>, program: &Path) -> Error {
    let source = match record {
        Some(RunRecord {
            os_error: Some(code),
            ..
        }) => io::Error::from_raw_os_error(code),
        Some(RunRecord {
            error: Some(message),
            ..
        }) => io::Error::other(message),
        _ => io::Error::other("the server supervisor exited before starting the server"),
    };
    Error::io(program, source)
}

fn control_error(address: &Path, e: io::Error) -> Error {
    Error::io(address, e)
}

/// Where the live supervisor of `dir` listens: what it wrote in its record, because it may have
/// been started with another spelling of the folder.
async fn control_address(dir: &Path) -> PathBuf {
    match read_record(dir).await {
        Some(record) => record.control,
        None => control::endpoint(dir),
    }
}

async fn read_record(dir: &Path) -> Option<RunRecord> {
    match read_json(&dir.join(RUN_FILE)).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "unreadable server run record");
            None
        }
    }
}

/// The supervisor already left the server off and is finishing (or never opened it).
async fn closing(dir: &Path) -> bool {
    read_record(dir)
        .await
        .is_some_and(|r| matches!(r.state, RunState::Stopped | RunState::Failed))
}

/// Record of a live server whose supervisor is gone.
async fn orphan_server(dir: &Path) -> Option<RunRecord> {
    let record = read_record(dir).await?;
    let alive =
        matches!(record.state, RunState::Running | RunState::Stopping) && record.server_alive();
    alive.then_some(record)
}

/// There is a live supervisor for the folder `dir`: it holds `.run.lock`.
fn supervisor_alive(dir: &Path) -> bool {
    let Ok(file) = std::fs::File::open(dir.join(LOCK_FILE)) else {
        return false;
    };
    // Taking it for an instant in shared mode does not bother the supervisor, which retries.
    matches!(
        file.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}

/// Takes `.run.lock` for this supervisor. `None`: another one has it (retries a little, in case
/// it is just the check in `supervisor_alive`).
async fn take_lock(dir: &Path) -> io::Result<Option<std::fs::File>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))?;
    for _ in 0..40 {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    Ok(None)
}

/// Hora de arranque (segundos Unix) y ejecutable de un proceso vivo.
fn process_identity(pid: u32) -> Option<(i64, Option<PathBuf>)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};
    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let process = sys.process(pid)?;
    if process.status() == ProcessStatus::Zombie {
        return None;
    }
    Some((
        i64::try_from(process.start_time()).unwrap_or(i64::MAX),
        process.exe().map(Path::to_path_buf),
    ))
}

/// What a Java server says in a line of its console: the text right after the first `]: ` (after
/// `[time] [Server thread/INFO]`, Paper's `[time INFO]` or Forge's extra `[logger]`) or, before
/// Minecraft 1.7, after `date time [INFO] `. A player's chat line has `<name>` there.
fn java_message(line: &str) -> Option<&str> {
    static OLD_PREFIX: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d \[[A-Z]+\] ").expect("old prefix regex")
    });
    match OLD_PREFIX.find(line) {
        Some(prefix) => Some(&line[prefix.end()..]),
        None => line.split_once("]: ").map(|(_, message)| message),
    }
}

/// Line with which the server says it already accepts players. The text has to be the server's
/// own message: in Java what `java_message` gives, in Bedrock what follows `[… INFO] `.
pub(super) fn is_ready_line(line: &str) -> bool {
    let java = java_message(line).unwrap_or(line);
    if java.starts_with("Done (") && java.contains("For help, type") {
        return true;
    }
    let bedrock = line.split_once("] ").map_or(line, |(_, message)| message);
    bedrock.trim_end() == "Server started."
}

/// The response to `list`: `There are 1 of a max of 20 players online: Ana` (Java 1.16+; from 1.13
/// to 1.15.2, `of a max 20`), `There are 1/20 players online:` (old Java and Bedrock). It has to
/// come from the server (`java_message` or the whole line): a player who types that in the chat
/// comes out as `]: <Beto> There are…` and does not count.
pub(super) fn parse_list(line: &str) -> Option<Players> {
    static LIST: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^There are (\d+)(?: of a max (?:of )?|/)(\d+) players online:(.*)$")
            .expect("regex de list")
    });
    let caps = LIST.captures(java_message(line).unwrap_or(line))?;
    Some(Players {
        online: caps[1].parse().ok()?,
        max: caps[2].parse().ok()?,
        names: caps[3]
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

/// The line that follows `There are 2/20 players online:` up to Minecraft 1.12.2: `Ana, Beto`. As
/// many names as players there are: any other message in between is not one.
fn parse_names(line: &str, online: u32) -> Option<Vec<String>> {
    let names: Vec<&str> = java_message(line)?.trim_end().split(", ").collect();
    (names.len() == online as usize && names.iter().all(|n| valid_player_name(n)))
        .then(|| names.into_iter().map(str::to_owned).collect())
}

/// Supervisor mode: `args` are those that follow [`HOST_RUN_ARG`] (`<carpeta> -- <programa>
/// [args…]`). Returns the process's exit code.
pub async fn run_host_supervisor(args: impl IntoIterator<Item = OsString>) -> i32 {
    let mut args = args.into_iter();
    let (Some(dir), Some(separator), Some(program)) = (args.next(), args.next(), args.next())
    else {
        return 2;
    };
    let Ok(rest) = args
        .map(OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
    else {
        return 2;
    };
    if separator != "--" {
        return 2;
    }
    let launch = ServerLaunch {
        program: program.into(),
        args: rest,
    };
    let dir = PathBuf::from(dir);
    let lock = match take_lock(&dir).await {
        Ok(Some(lock)) => lock,
        Ok(None) => return EXIT_ALREADY_RUNNING,
        Err(_) => return 1,
    };
    Supervisor::new(dir, lock).run(launch).await
}

/// A control channel command with its pending response.
struct Order {
    request: Request,
    reply: oneshot::Sender<Reply>,
}

struct Supervisor {
    dir: PathBuf,
    record: RunRecord,
    /// `.run.lock`, held while this supervisor answers for the server.
    lock: Option<std::fs::File>,
}

impl Supervisor {
    fn new(dir: PathBuf, lock: std::fs::File) -> Self {
        let record = RunRecord {
            supervisor_pid: std::process::id(),
            started_at: now_secs(),
            server_pid: None,
            server_started_at: None,
            server_exe: None,
            control: control::endpoint(&dir),
            state: RunState::Running,
            ready: false,
            ended_at: None,
            exit_code: None,
            stop_asked: Some(false),
            forced: false,
            error: None,
            os_error: None,
        };
        Self {
            dir,
            record,
            lock: Some(lock),
        }
    }

    async fn save(&self) {
        if let Err(e) = write_json(&self.dir.join(RUN_FILE), &self.record).await {
            tracing::warn!(error = %e, "could not save the server run record");
        }
    }

    async fn fail(&mut self, e: &io::Error) -> i32 {
        self.record.state = RunState::Failed;
        self.record.error = Some(e.to_string());
        self.record.os_error = e.raw_os_error();
        self.record.ended_at = Some(now_secs());
        self.save().await;
        1
    }

    async fn run(mut self, launch: ServerLaunch) -> i32 {
        // First thing: whatever record exists is from the previous run.
        self.save().await;
        let listener = match control::Listener::bind(&self.record.control) {
            Ok(l) => l,
            Err(e) => return self.fail(&e).await,
        };
        let work = self.dir.join(WORK_DIR);
        let mut console = Console::open(&work, CONSOLE_LOG_MAX).await;
        let mut command = Command::new(&launch.program);
        command
            .args(&launch.args)
            .current_dir(&work)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // In its own group: `kill_group` kills it along with whatever it has open.
        detach(&mut command);
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => return self.fail(&e).await,
        };
        let pid = child.id();
        self.record.server_pid = pid;
        if let Some((started_at, exe)) = pid.and_then(process_identity) {
            self.record.server_started_at = Some(started_at);
            self.record.server_exe = exe;
        }
        self.save().await;

        let mut stdin = child.stdin.take();
        let (line_tx, mut lines) = mpsc::channel(1024);
        if let Some(out) = child.stdout.take() {
            spawn_reader(out, LogStream::Stdout, line_tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            spawn_reader(err, LogStream::Stderr, line_tx);
        }
        // The lines, for whoever waits for a console response (`list`).
        let (seen, _) = broadcast::channel::<String>(256);
        let (order_tx, mut orders) = mpsc::channel::<Order>(16);
        // Each connection carries a copy: when all are closed, they have already answered.
        let (alive_tx, mut alive_rx) = mpsc::channel::<()>(1);
        let accept = tokio::spawn(accept_loop(listener, order_tx, alive_tx));

        let mut deadline: Option<Instant> = None;
        let mut waiting: Vec<oneshot::Sender<Reply>> = Vec::new();
        let mut forced = false;
        let mut lines_open = true;
        let status = loop {
            tokio::select! {
                line = lines.recv(), if lines_open => match line {
                    Some((_, line)) => {
                        console.write(&line).await;
                        if !self.record.ready && is_ready_line(&line) {
                            self.record.ready = true;
                            self.save().await;
                        }
                        let _ = seen.send(line);
                    }
                    None => lines_open = false,
                },
                Some(order) = orders.recv() => match order.request {
                    Request::Status => {
                        let _ = order.reply.send(self.status_reply());
                    }
                    Request::List => {
                        let answers = seen.subscribe();
                        send_line(&mut stdin, "list").await;
                        tokio::spawn(answer_list(answers, order.reply));
                    }
                    Request::Allow { player } => {
                        if !self.record.ready {
                            // The console would run it once the world loads, long after whoever
                            // asks was told that it failed.
                            let _ = order.reply.send(Reply::Error {
                                message: "the server is still starting: invite when it is ready"
                                    .into(),
                            });
                        } else if valid_player_name(&player) {
                            let answers = seen.subscribe();
                            send_line(&mut stdin, &format!("whitelist add {player}")).await;
                            tokio::spawn(answer_allow(answers, player, order.reply));
                        } else {
                            let _ = order.reply.send(Reply::Error {
                                message: format!("{player:?} is not a Minecraft name"),
                            });
                        }
                    }
                    Request::Stop { timeout_ms } => {
                        waiting.push(order.reply);
                        let new = Instant::now() + Duration::from_millis(timeout_ms);
                        if deadline.is_none() {
                            send_line(&mut stdin, "stop").await;
                            self.record.state = RunState::Stopping;
                            self.record.stop_asked = Some(true);
                            self.save().await;
                        }
                        // With two stops at once, the shorter deadline wins.
                        deadline = Some(deadline.map_or(new, |d| d.min(new)));
                    }
                },
                () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)),
                    if deadline.is_some() && !forced =>
                {
                    if let Some(pid) = pid {
                        kill_group(pid);
                    }
                    forced = true;
                }
                status = child.wait() => break status,
            }
        };
        let exit_code = status.ok().and_then(|s| s.code());
        // The last thing it wrote, if it arrives right away.
        if lines_open {
            let _ = tokio::time::timeout(Duration::from_secs(1), async {
                while let Some((_, line)) = lines.recv().await {
                    console.write(&line).await;
                }
            })
            .await;
        }
        console.flush().await;
        self.record.state = RunState::Stopped;
        self.record.ended_at = Some(now_secs());
        self.record.exit_code = exit_code;
        self.record.forced = forced;
        self.save().await;

        // First it stops accepting connections (the socket is deleted) and releases the lock:
        // whoever receives the `stop` response already sees the server off and can start it again.
        accept.abort();
        let _ = accept.await;
        drop(self.lock.take());

        let stopped = Reply::Stopped { forced, exit_code };
        for reply in waiting {
            let _ = reply.send(stopped.clone());
        }
        // What arrived in the meantime.
        orders.close();
        while let Ok(order) = orders.try_recv() {
            let _ = order.reply.send(match order.request {
                Request::Stop { .. } => stopped.clone(),
                Request::Status => self.status_reply(),
                Request::List | Request::Allow { .. } => Reply::Error {
                    message: "the server is not running".into(),
                },
            });
        }
        // Open connections finish responding.
        let _ = tokio::time::timeout(Duration::from_secs(2), alive_rx.recv()).await;
        0
    }

    fn status_reply(&self) -> Reply {
        Reply::Status {
            state: self.record.state.into(),
            ready: self.record.ready,
            pid: self.record.server_pid,
            started_at: self.record.started_at,
        }
    }
}

async fn accept_loop(
    mut listener: control::Listener,
    orders: mpsc::Sender<Order>,
    alive: mpsc::Sender<()>,
) {
    loop {
        let Ok(conn) = listener.accept().await else {
            // A one-off failure (no free descriptors…) does not bring the supervisor down.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        tokio::spawn(serve(conn, orders.clone(), alive.clone()));
    }
}

/// A connection: one command and its response.
async fn serve(
    conn: Box<dyn control::Conn>,
    orders: mpsc::Sender<Order>,
    _alive: mpsc::Sender<()>,
) {
    let (read, mut write) = tokio::io::split(conn);
    let request = tokio::time::timeout(ANSWER_TIMEOUT, control::read_request(read)).await;
    let reply = match request {
        Ok(Ok(Some(request))) => {
            let (tx, rx) = oneshot::channel();
            if orders.send(Order { request, reply: tx }).await.is_err() {
                return;
            }
            let Ok(reply) = rx.await else {
                return;
            };
            reply
        }
        Ok(Err(e)) => Reply::Error {
            message: format!("invalid request: {e}"),
        },
        Ok(Ok(None)) | Err(_) => return,
    };
    let _ = control::write_message(&mut write, &reply).await;
    let _ = write.shutdown().await;
}

/// Waits for the `list` line that follows the command and, up to Minecraft 1.12.2, for the next one,
/// with the names. If those do not come, the count alone is the answer.
async fn answer_list(mut lines: broadcast::Receiver<String>, reply: oneshot::Sender<Reply>) {
    let mut found: Option<Players> = None;
    let _ = tokio::time::timeout(ANSWER_TIMEOUT, async {
        loop {
            let line = match lines.recv().await {
                Ok(line) => line,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return,
            };
            if let Some(players) = &mut found {
                if let Some(names) = parse_names(&line, players.online) {
                    players.names = names;
                    return;
                }
            } else {
                found = parse_list(&line);
                if found
                    .as_ref()
                    .is_some_and(|p| p.online == 0 || !p.names.is_empty())
                {
                    return;
                }
            }
        }
    })
    .await;
    let _ = reply.send(match found {
        Some(players) => Reply::Players(players),
        None => Reply::Error {
            message: "the server did not answer the list command".into(),
        },
    });
}

async fn answer_allow(
    mut lines: broadcast::Receiver<String>,
    player: String,
    reply: oneshot::Sender<Reply>,
) {
    let found = tokio::time::timeout(ANSWER_TIMEOUT, async {
        loop {
            match lines.recv().await {
                Ok(line) => {
                    if let Some(answer) = parse_allow(&line, &player) {
                        return Some(answer);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
    .await;
    let _ = reply.send(match found {
        Ok(Some(answer)) => answer,
        _ => Reply::Error {
            message: "the server did not answer the whitelist command".into(),
        },
    });
}

/// A Java account name: 1 to 16 letters, digits or `_`. Nothing else reaches the
/// console, so a name cannot carry a second command.
pub(super) fn valid_player_name(name: &str) -> bool {
    (1..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The server's answer to `whitelist add <player>`, read only from the server's own
/// messages (`java_message`), so a player cannot fake it in the
/// chat [VERIFICAR the texts with a real server; they are the game's en_us strings].
pub(super) fn parse_allow(line: &str, player: &str) -> Option<Reply> {
    let message = java_message(line)?.trim_end();
    if let Some(name) = message
        .strip_prefix("Added ")
        .and_then(|m| m.strip_suffix(" to the whitelist"))
    {
        return name
            .eq_ignore_ascii_case(player)
            .then_some(Reply::Allowed { added: true });
    }
    // Up to 1.12.2; since 1.13, `That player does not exist`.
    if let Some(name) = message
        .strip_prefix("Could not add ")
        .and_then(|m| m.strip_suffix(" to the whitelist"))
    {
        return name
            .eq_ignore_ascii_case(player)
            .then_some(Reply::NoSuchPlayer);
    }
    match message {
        "Player is already whitelisted" => Some(Reply::Allowed { added: false }),
        "That player does not exist" => Some(Reply::NoSuchPlayer),
        _ => None,
    }
}

/// A command through the server console. If it does not read it (it is shutting down), it does
/// not matter: the stop deadline covers that case.
async fn send_line(stdin: &mut Option<ChildStdin>, line: &str) {
    let Some(pipe) = stdin.as_mut() else {
        return;
    };
    let write = async {
        pipe.write_all(line.as_bytes()).await?;
        pipe.write_all(b"\n").await?;
        pipe.flush().await
    };
    if !matches!(
        tokio::time::timeout(Duration::from_secs(2), write).await,
        Ok(Ok(()))
    ) {
        *stdin = None;
    }
}

/// The server's output in `logs/shard-console.log`. Each start, and each time the file
/// reaches `max` bytes, the current one moves to `.1` (replacing the older one).
/// Write errors are ignored: a full disk does not stop the supervisor.
pub(super) struct Console {
    work: PathBuf,
    file: Option<tokio::fs::File>,
    written: u64,
    max: u64,
}

impl Console {
    pub(super) async fn open(work: &Path, max: u64) -> Self {
        let mut console = Self {
            work: work.to_path_buf(),
            file: None,
            written: 0,
            max,
        };
        console.rotate().await;
        console
    }

    async fn rotate(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush().await;
        }
        self.written = 0;
        let path = self.work.join(CONSOLE_LOG);
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let _ = tokio::fs::rename(&path, self.work.join(CONSOLE_LOG_PREVIOUS)).await;
        self.file = tokio::fs::File::create(&path).await.ok();
    }

    pub(super) async fn write(&mut self, line: &str) {
        let len = line.len() as u64 + 1;
        if self.written > 0 && self.written + len > self.max {
            self.rotate().await;
        }
        if let Some(f) = self.file.as_mut() {
            let _ = f.write_all(line.as_bytes()).await;
            let _ = f.write_all(b"\n").await;
            self.written += len;
        }
    }

    pub(super) async fn flush(&mut self) {
        if let Some(f) = self.file.as_mut() {
            let _ = f.flush().await;
        }
    }
}
