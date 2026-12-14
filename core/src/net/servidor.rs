//! Pruebas: servidor HTTP a mano para lo que wiremock no sabe hacer (cuerpos
//! a medias, cortes de conexión, cuerpos pausados) y para contar peticiones.
//! Una petición por conexión (`connection: close`).
//!
//! Rutas: `/hex/<hex>` responde 200 con esos bytes; `/corta/<hex>` promete
//! mil bytes más de los que manda y cierra; `/pausa/<hex>` manda la mitad,
//! espera 60 ms y manda el resto; `/lento` manda unos bytes y se cuelga;
//! `/malo` responde 200 con otro cuerpo; `/404` y `/500` responden ese estado.
//! Con `servidor_esperando(dir, n)`, `/malo`, `/404`, `/500` y `/corta` no
//! responden hasta que haya `n` archivos `.part` bajo `dir`: así las demás
//! descargas ya están escribiendo cuando esta falla.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(crate) struct Servidor {
    pub base: String,
    /// Peticiones recibidas (una por conexión).
    pub peticiones: Arc<AtomicUsize>,
}

impl Servidor {
    pub fn url(&self, ruta: &str) -> String {
        format!("{}{ruta}", self.base)
    }

    pub fn peticiones(&self) -> usize {
        self.peticiones.load(Ordering::SeqCst)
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
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(atender(sock, contador.clone(), espera.clone()));
        }
    });
    Servidor {
        base: format!("http://127.0.0.1:{port}"),
        peticiones,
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

async fn atender(mut sock: tokio::net::TcpStream, contador: Arc<AtomicUsize>, espera: Espera) {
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
