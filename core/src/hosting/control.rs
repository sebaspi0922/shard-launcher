//! Canal de control del supervisor: órdenes tipadas, una por conexión, en una línea
//! de JSON con su respuesta en otra. Nunca texto libre para la consola del servidor.
//!
//! En Unix es un socket en la carpeta del servidor (`control.sock`, 0600, dentro de una
//! carpeta 0700); en Windows, una tubería con nombre que solo acepta clientes locales.
//! El nombre sale de la carpeta del servidor, así que quien quiera hablar con el
//! supervisor no necesita leer nada antes.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use super::process::{HostState, Players};

/// Tope de una línea del canal: las respuestas son cortas.
const MAX_MESSAGE: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(super) enum Request {
    Status,
    /// `list` por la consola: quién está conectado.
    List,
    /// Parada ordenada: `stop` por la consola y, si no sale en `timeout_ms`, se cierra.
    Stop {
        timeout_ms: u64,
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
    Error {
        message: String,
    },
}

pub(super) trait Conn: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Conn for T {}

/// Dirección del canal de control del servidor de la carpeta `dir`.
pub(super) fn endpoint(dir: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        dir.join("control.sock")
    }
    #[cfg(windows)]
    {
        use sha2::Digest;
        let hash = sha2::Sha256::digest(dir.as_os_str().as_encoded_bytes());
        PathBuf::from(format!(r"\\.\pipe\shard-host-{}", &hex::encode(hash)[..16]))
    }
}

/// Manda una orden y espera su respuesta, con un plazo para todo.
pub(super) async fn ask(dir: &Path, request: &Request, limit: Duration) -> io::Result<Reply> {
    let exchange = async {
        let mut conn = connect(&endpoint(dir)).await?;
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

/// Una línea de JSON; `None` si la conexión se cerró sin mandar nada.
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

/// Lee una orden de una conexión con el tope de tamaño.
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
    /// Lo llama solo el supervisor con `.run.lock` tomado: un `control.sock` que ya
    /// esté ahí es de un supervisor muerto.
    pub(super) fn bind(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::PermissionsExt;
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
        // `first_pipe_instance`: si otro proceso ya creó esa tubería, falla en vez de
        // compartirla.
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
    /// Todas las instancias de la tubería están ocupadas: se reintenta.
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
