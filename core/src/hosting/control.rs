//! Control channel of the supervisor: typed commands, one per connection, on a JSON line with
//! its response on another. Never free text for the server console.
//!
//! On Unix it is a socket (0600) in `<data>/hosting/.ctl/` (0700), named after a hash of the
//! server folder: a Unix socket path cannot pass ~104 bytes, and the server folder itself can
//! be longer than that. On Windows it is a named pipe that only takes local clients. Either way
//! the name comes from the path of the server folder as the supervisor got it. The same folder has
//! other spellings (a link, another case), so whoever wants to talk to the supervisor takes the
//! address from its record (`.run.json`).

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use super::process::{HostState, Players};

/// Cap on a channel line: responses are short.
const MAX_MESSAGE: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(super) enum Request {
    Status,
    /// `list` through the console: who is connected.
    List,
    /// Orderly stop: `stop` through the console and, if it does not exit within `timeout_ms`, it is
    /// killed.
    Stop {
        timeout_ms: u64,
    },
    /// `whitelist add <player>` by the console. The name was checked by whoever asks
    /// and again by the supervisor.
    Allow {
        player: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub(super) enum Reply {
    Status {
        state: HostState,
        ready: bool,
        pid: Option<u32>,
        started_at: i64,
    },
    Players(Players),
    Stopped {
        forced: bool,
        exit_code: Option<i32>,
    },
    /// The server added the player to its allowlist (`false`: it was already there).
    Allowed {
        added: bool,
    },
    /// The server found no Minecraft account with that name.
    NoSuchPlayer,
    Error {
        message: String,
    },
}

pub(super) trait Conn: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Conn for T {}

/// Folder of the control sockets, next to the server folders (`<data>/hosting`).
#[cfg(unix)]
const SOCKET_DIR: &str = ".ctl";

/// Longest socket path `bind` takes, without the final NUL: `sun_path` is 104 bytes on
/// macOS and the BSDs, 108 on Linux.
#[cfg(all(unix, any(target_os = "linux", target_os = "android")))]
const MAX_SOCKET_PATH: usize = 107;
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
const MAX_SOCKET_PATH: usize = 103;

/// Address of the control channel of the server in folder `dir` (`<data>/hosting/<id>`).
pub(super) fn endpoint(dir: &Path) -> PathBuf {
    use sha2::Digest;
    let hash = sha2::Sha256::digest(dir.as_os_str().as_encoded_bytes());
    let name = &hex::encode(hash)[..16];
    #[cfg(unix)]
    {
        let hosting = dir.parent().unwrap_or(dir);
        hosting.join(SOCKET_DIR).join(format!("{name}.sock"))
    }
    #[cfg(windows)]
    {
        PathBuf::from(format!(r"\\.\pipe\shard-host-{name}"))
    }
}

/// Sends a command and waits for its response, with one deadline for everything.
pub(super) async fn ask(address: &Path, request: &Request, limit: Duration) -> io::Result<Reply> {
    let exchange = async {
        let mut conn = connect(address).await?;
        write_message(&mut conn, request).await?;
        read_message(&mut BufReader::new(conn.take(MAX_MESSAGE)))
            .await?
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))
    };
    tokio::time::timeout(limit, exchange)
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

pub(super) async fn write_message<T: Serialize>(
    out: &mut (impl AsyncWrite + Unpin),
    message: &T,
) -> io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    out.write_all(&line).await?;
    out.flush().await
}

/// A line of JSON; `None` if the connection closed without sending anything.
pub(super) async fn read_message<T: for<'de> Deserialize<'de>>(
    input: &mut (impl tokio::io::AsyncBufRead + Unpin),
) -> io::Result<Option<T>> {
    let mut line = String::new();
    if input.read_line(&mut line).await? == 0 {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Reads a command from a connection with the size cap.
pub(super) async fn read_request(conn: impl AsyncRead + Unpin) -> io::Result<Option<Request>> {
    read_message(&mut BufReader::new(conn.take(MAX_MESSAGE))).await
}

#[cfg(unix)]
pub(super) struct Listener {
    inner: tokio::net::UnixListener,
    path: PathBuf,
}

#[cfg(unix)]
impl Listener {
    /// Only the supervisor calls it, with `.run.lock` held: a `control.sock` that is already there
    /// belongs to a dead supervisor.
    pub(super) fn bind(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let len = path.as_os_str().len();
        if len > MAX_SOCKET_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "the control socket path is {len} bytes and this system takes at most \
                     {MAX_SOCKET_PATH}: use a shorter data folder"
                ),
            ));
        }
        if let Some(parent) = path.parent() {
            // Only this user: whoever reaches the socket can stop the server.
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let inner = tokio::net::UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            inner,
            path: path.to_path_buf(),
        })
    }

    pub(super) async fn accept(&mut self) -> io::Result<Box<dyn Conn>> {
        let (stream, _) = self.inner.accept().await?;
        Ok(Box::new(stream))
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
async fn connect(path: &Path) -> io::Result<Box<dyn Conn>> {
    Ok(Box::new(tokio::net::UnixStream::connect(path).await?))
}

#[cfg(windows)]
pub(super) struct Listener {
    name: PathBuf,
    next: tokio::net::windows::named_pipe::NamedPipeServer,
}

#[cfg(windows)]
impl Listener {
    pub(super) fn bind(name: &Path) -> io::Result<Self> {
        use tokio::net::windows::named_pipe::ServerOptions;
        // `first_pipe_instance`: if another process already created that pipe, it fails instead of
        // sharing it.
        let next = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(name)?;
        Ok(Self {
            name: name.to_path_buf(),
            next,
        })
    }

    pub(super) async fn accept(&mut self) -> io::Result<Box<dyn Conn>> {
        use tokio::net::windows::named_pipe::ServerOptions;
        self.next.connect().await?;
        let next = ServerOptions::new()
            .reject_remote_clients(true)
            .create(&self.name)?;
        Ok(Box::new(std::mem::replace(&mut self.next, next)))
    }
}

#[cfg(windows)]
async fn connect(name: &Path) -> io::Result<Box<dyn Conn>> {
    use tokio::net::windows::named_pipe::ClientOptions;
    /// All instances of the pipe are busy: retry.
    const ERROR_PIPE_BUSY: i32 = 231;
    for _ in 0..40 {
        match ClientOptions::new().open(name) {
            Ok(client) => return Ok(Box::new(client)),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::TimedOut))
}
