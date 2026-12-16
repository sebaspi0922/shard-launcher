//! Pruebas: servidor HTTP a mano para lo que wiremock no sabe hacer (cuerpos
//! a medias, cortes de conexión, cuerpos pausados) y para contar peticiones.
//! Una petición por conexión (`connection: close`).
//!
//! Rutas: `/hex/<hex>` responde 200 con esos bytes; `/corta/<hex>` promete
//! mil bytes más de los que manda y cierra; `/pausa/<hex>` manda la mitad,
//! espera 60 ms y manda el resto; `/lento` manda unos bytes y se cuelga;
//! `/malo` responde 200 con otro cuerpo; `/404` y `/500` responden ese estado;
//! `/infinito/<n>` manda ceros hasta que el cliente cierra (`n` es el
//! `content-length` que anuncia, 0 si no anuncia ninguno) y se corta solo a
//! los `TOPE_INFINITO` bytes para que un cliente sin tope falle en vez de
//! colgarse; `Servidor::max_servidos` dice cuántos mandó en la conexión que
//! más mandó; `/relleno/<n>` manda un JSON de `n` bytes (`[`, espacios, `]`)
//! sin `content-length`: el cliente solo sabe el tamaño leyendo el cuerpo.
//! Con `servidor_esperando(dir, n)`, `/malo`, `/404`, `/500` y `/corta` no
//! responden hasta que haya `n` archivos `.part` bajo `dir`: así las demás
//! descargas ya están escribiendo cuando esta falla.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Lo máximo que sirve `/infinito` en una conexión (64 MiB).
pub(crate) const TOPE_INFINITO: u64 = 64 << 20;

pub(crate) struct Servidor {
    pub base: String,
    /// Peticiones recibidas (una por conexión).
    pub peticiones: Arc<AtomicUsize>,
    /// Bytes de `/infinito` que más ha mandado una sola conexión.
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
