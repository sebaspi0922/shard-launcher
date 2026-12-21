//! Tests: hand-made HTTP server for what wiremock cannot do (half bodies, connection
//! cuts, paused bodies) and for counting requests. One request per connection
//! (`connection: close`).
//!
//! Routes: `/hex/<hex>` answers 200 with those bytes; `/corta/<hex>` promises a
//! thousand bytes more than it sends and closes; `/pausa/<hex>` sends half, waits 60
//! ms and sends the rest; `/lento` sends a few bytes and hangs; `/malo` answers 200
//! with another body; `/404` and `/500` answer that status; `/infinito/<n>` sends
//! zeros until the client closes (`n` is the `content-length` it announces, 0 if it
//! announces none) and cuts itself off at `TOPE_INFINITO` bytes so a client without a
//! cap fails instead of hanging; `Servidor::max_servidos` says how many it sent on the
//! connection that sent the most; `/relleno/<n>` sends a JSON of `n` bytes (`[`,
//! spaces, `]`) without `content-length`: the client only knows the size by reading
//! the body. With `servidor_esperando(dir, n)`, `/malo`, `/404`, `/500` and `/corta`
//! do not answer until there are `n` `.part` files under `dir`: this way the other
//! downloads are already writing when this one fails.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The most that `/infinito` serves on one connection (64 MiB).
pub(crate) const TOPE_INFINITO: u64 = 64 << 20;

pub(crate) struct Servidor {
    pub base: String,
    /// Requests received (one per connection).
    pub peticiones: Arc<AtomicUsize>,
    /// Bytes of `/infinito` that a single connection has sent at most.
    pub servidos: Arc<AtomicU64>,
}

impl Servidor {
    pub fn url(&self, ruta: &str) -> String {
        format!("{}{ruta}", self.base)
    }

    pub fn peticiones(&self) -> usize {
        self.peticiones.load(Ordering::SeqCst)
    }

    pub fn max_servidos(&self) -> u64 {
        self.servidos.load(Ordering::SeqCst)
    }
}

/// A local port where nobody listens: a connection to it is refused at once. On Linux and
/// Windows it is held, for as long as the returned value lives, by a socket bound without
/// `listen`, so no other server of the test process can take it (a freed port's number
/// was once reused by a mock started in between, which answered 418). macOS drops a
/// connection to such a socket instead of refusing it, and the request ends in a timeout;
/// there the port is freed, and since macOS picks ephemeral ports at random another server
/// is unlikely to take that number in the meantime.
pub(crate) fn puerto_cerrado() -> (PuertoCerrado, u16) {
    #[cfg(not(target_os = "macos"))]
    {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
        let port = socket.local_addr().unwrap().port();
        (PuertoCerrado(Some(socket)), port)
    }
    #[cfg(target_os = "macos")]
    {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        (PuertoCerrado(None), port)
    }
}

/// What holds the port of [`puerto_cerrado`], if anything does.
pub(crate) struct PuertoCerrado(#[allow(dead_code)] Option<tokio::net::TcpSocket>);

pub(crate) async fn servidor() -> Servidor {
    servidor_con(None).await
}

pub(crate) async fn servidor_esperando(dir: &Path, n: usize) -> Servidor {
    servidor_con(Some((dir.to_path_buf(), n))).await
}

type Espera = Option<(PathBuf, usize)>;

async fn servidor_con(espera: Espera) -> Servidor {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let peticiones = Arc::new(AtomicUsize::new(0));
    let contador = peticiones.clone();
    let servidos = Arc::new(AtomicU64::new(0));
    let servidos_srv = servidos.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(atender(
                sock,
                contador.clone(),
                servidos_srv.clone(),
                espera.clone(),
            ));
        }
    });
    Servidor {
        base: format!("http://127.0.0.1:{port}"),
        peticiones,
        servidos,
    }
}

async fn leer_ruta(sock: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut trozo = [0u8; 4096];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = sock.read(&mut trozo).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&trozo[..n]);
    }
    let linea = String::from_utf8_lossy(&buf).lines().next()?.to_owned();
    linea.split(' ').nth(1).map(str::to_owned)
}

fn cabecera(estado: &str, largo: usize) -> Vec<u8> {
    cabecera_u64(estado, largo as u64)
}

fn cabecera_u64(estado: &str, largo: u64) -> Vec<u8> {
    format!("HTTP/1.1 {estado}\r\ncontent-length: {largo}\r\nconnection: close\r\n\r\n")
        .into_bytes()
}

fn contar_partes(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() {
                contar_partes(&p)
            } else {
                usize::from(p.extension().is_some_and(|x| x == "part"))
            }
        })
        .sum()
}

async fn esperar_partes(espera: &Espera) {
    let Some((dir, n)) = espera else {
        return;
    };
    for _ in 0..1000 {
        if contar_partes(dir) >= *n {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

async fn atender(
    mut sock: tokio::net::TcpStream,
    contador: Arc<AtomicUsize>,
    servidos: Arc<AtomicU64>,
    espera: Espera,
) {
    let Some(ruta) = leer_ruta(&mut sock).await else {
        return;
    };
    contador.fetch_add(1, Ordering::SeqCst);
    let ruta = ruta.split('?').next().unwrap_or("").to_owned();
    let cuerpo = |hex: &str| hex::decode(hex).unwrap_or_default();
    if let Some(h) = ruta.strip_prefix("/hex/") {
        let c = cuerpo(h);
        let _ = sock.write_all(&cabecera("200 OK", c.len())).await;
        let _ = sock.write_all(&c).await;
    } else if let Some(h) = ruta.strip_prefix("/corta/") {
        esperar_partes(&espera).await;
        let c = cuerpo(h);
        let _ = sock.write_all(&cabecera("200 OK", c.len() + 1000)).await;
        let _ = sock.write_all(&c).await;
    } else if let Some(h) = ruta.strip_prefix("/pausa/") {
        let c = cuerpo(h);
        let (a, b) = c.split_at(c.len() / 2);
        let _ = sock.write_all(&cabecera("200 OK", c.len())).await;
        let _ = sock.write_all(a).await;
        let _ = sock.flush().await;
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        let _ = sock.write_all(b).await;
    } else if let Some(n) = ruta.strip_prefix("/infinito/") {
        let cabeza = match n.parse::<u64>() {
            Ok(n) if n > 0 => cabecera_u64("200 OK", n),
            _ => b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_vec(),
        };
        let _ = sock.write_all(&cabeza).await;
        let bloque = [0u8; 16 * 1024];
        let mut mandados = 0u64;
        while mandados < TOPE_INFINITO && sock.write_all(&bloque).await.is_ok() {
            mandados += bloque.len() as u64;
            servidos.fetch_max(mandados, Ordering::SeqCst);
        }
    } else if let Some(n) = ruta.strip_prefix("/relleno/") {
        let n = n.parse::<usize>().unwrap_or(0).max(2);
        let _ = sock
            .write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n")
            .await;
        let mut resto = n;
        let mut bloque = vec![b' '; 16 * 1024];
        let mut primero = true;
        while resto > 0 {
            let largo = resto.min(bloque.len());
            if primero {
                bloque[0] = b'[';
                primero = false;
            } else {
                bloque[0] = b' ';
            }
            bloque[largo - 1] = if largo == resto { b']' } else { b' ' };
            if sock.write_all(&bloque[..largo]).await.is_err() {
                break;
            }
            resto -= largo;
        }
    } else if ruta == "/lento" {
        let _ = sock.write_all(&cabecera("200 OK", 1_000_000)).await;
        let _ = sock.write_all(b"abc").await;
        let _ = sock.flush().await;
        std::future::pending::<()>().await;
    } else if ruta == "/malo" {
        esperar_partes(&espera).await;
        let _ = sock.write_all(&cabecera("200 OK", 10)).await;
        let _ = sock.write_all(b"otra cosa.").await;
    } else {
        esperar_partes(&espera).await;
        let estado = ruta.trim_start_matches('/');
        let estado = match estado {
            "404" => "404 Not Found",
            "500" => "500 Internal Server Error",
            _ => "418 I'm a teapot",
        };
        let _ = sock.write_all(&cabecera(estado, 0)).await;
    }
    let _ = sock.shutdown().await;
}
