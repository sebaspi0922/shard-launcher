//! Properties of downloads: a `.part` is never left, offline mode touches neither the
//! network nor the disk, and the destination folder is created on its own.

use std::path::Path;
use std::time::Duration;

use proptest::prelude::*;

use super::*;
use crate::net::RetryPolicy;
use crate::net::servidor::{TOPE_INFINITO, servidor, servidor_esperando};
use crate::proptest_util::{config, weird_string};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Without `Http` retries: those of `download_one` already count.
fn http(dir: &Path, offline: bool) -> Http {
    Http::new(dir.join("cache"), offline).with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
    })
}

fn cuerpo(n: usize) -> Vec<u8> {
    format!("cuerpo del archivo {n}").into_bytes()
}

fn sha1_de(data: &[u8]) -> String {
    hex::encode(Sha1::digest(data))
}

/// All the files under `dir`, recursively.
fn archivos(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            archivos(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The files under `dir` that are not one of the `permitidos` (the destinations).
/// If the temporary file changed its extension, it would still count.
fn sobrantes(dir: &Path, permitidos: &[PathBuf]) -> Vec<PathBuf> {
    let mut todos = Vec::new();
    archivos(dir, &mut todos);
    todos.retain(|p| !permitidos.contains(p));
    todos
}

/// What is expected at most from `download_all`: if exceeded, it hung (e.g. it does not
/// abort the pending downloads) and the test fails instead of waiting forever.
const LIMITE: Duration = Duration::from_secs(20);

/// What the server may have left in the socket buffers (its own and the client's) without
/// the client having read it. Far below the server's limit.
const HOLGURA_SOCKET: u64 = 24 << 20;

fn partes(dir: &Path) -> Vec<PathBuf> {
    let mut todos = Vec::new();
    archivos(dir, &mut todos);
    todos
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "part"))
        .collect()
}

/// What the server responds to each task.
#[derive(Debug, Clone, Copy)]
enum Resp {
    Bien,
    /// Whole body but in two steps (gives a chance to abort it halfway).
    Pausa,
    HashMalo,
    NoExiste,
    Roto,
    /// Connection cut in the middle of the body.
    Corta,
}

impl Resp {
    fn falla(self) -> bool {
        !matches!(self, Resp::Bien | Resp::Pausa)
    }
}

fn resp() -> impl Strategy<Value = Resp> {
    prop_oneof![
        3 => Just(Resp::Bien),
        2 => Just(Resp::Pausa),
        1 => Just(Resp::HashMalo),
        1 => Just(Resp::NoExiste),
        1 => Just(Resp::Roto),
        1 => Just(Resp::Corta),
    ]
}

/// A folder or file name with nothing that changes between systems.
fn nombre() -> impl Strategy<Value = String> {
    "[a-z0-9ñ]{1,3}( [a-z0-9ñ]{1,3})?"
}

proptest! {
    #![proptest_config(config(256))]

    /// Only the transient is retried: 5xx and hashes that do not match. Other statuses,
    /// permanent errors (the client that could not be prepared, TLS), the disk and the rest,
    /// are not.
    #[test]
    fn solo_se_reintenta_lo_transitorio(
        status in any::<u16>(),
        url in weird_string(),
        ruta in "[a-z/]{0,8}",
    ) {
        prop_assert_eq!(
            is_retryable(&Error::HttpStatus { status, url: url.clone() }),
            status >= 500
        );
        let hash = Error::HashMismatch { url: url.clone(), expected: "a".into(), actual: "b".into() };
        prop_assert!(is_retryable(&hash));
        static CLIENTE: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
        let builder = CLIENTE
            .get_or_init(reqwest::Client::new)
            .get("no es una url")
            .build()
            .unwrap_err();
        prop_assert!(builder.is_builder());
        let red = Error::Network(builder);
        prop_assert!(!is_retryable(&red));
        let sin_conexion = Error::Offline { url };
        prop_assert!(!is_retryable(&sin_conexion));
        let disco = Error::io(ruta, std::io::Error::other("x"));
        prop_assert!(!is_retryable(&disco));
    }
}

proptest! {
    #![proptest_config(config(24))]

    /// Whatever happens with each file (bad hash, 404, 500, cut), when `download_all` returns
    /// there is no `.part` or other file that is not a destination, and every destination that
    /// exists is valid. If something fails it goes one at a time: the abort of the others is
    /// covered by `abortar_las_colgadas_no_deja_part`.
    #[test]
    fn download_all_no_deja_part(
        resps in prop::collection::vec(resp(), 1..7),
        concurrencia in 1usize..5,
    ) {
        let concurrencia = if resps.iter().any(|r| r.falla()) { 1 } else { concurrencia };
        let (res, dir, tasks) = rt().block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let srv = servidor().await;
            let tasks: Vec<DownloadTask> = resps
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let c = cuerpo(i);
                    let h = hex::encode(&c);
                    let url = match r {
                        Resp::Bien => srv.url(&format!("/hex/{h}")),
                        Resp::Pausa => srv.url(&format!("/pausa/{h}")),
                        Resp::HashMalo => srv.url("/malo"),
                        Resp::NoExiste => srv.url("/404"),
                        Resp::Roto => srv.url("/500"),
                        Resp::Corta => srv.url(&format!("/corta/{h}")),
                    };
                    DownloadTask {
                        url,
                        dest: dir.path().join(format!("out/c{i}/f{i}.jar")),
                        sha1: Some(sha1_de(&c)),
                        size: Some(c.len() as u64),
                    }
                })
                .collect();
            let res = tokio::time::timeout(
                LIMITE,
                download_all(&http(dir.path(), false), tasks.clone(), concurrencia, Verify::Full, |_, _| {}),
            )
            .await;
            (res, dir, tasks)
        });
        prop_assert!(res.is_ok(), "download_all se colgó");
        let res = res.unwrap();
        let dests: Vec<PathBuf> = tasks.iter().map(|t| t.dest.clone()).collect();
        prop_assert_eq!(partes(dir.path()), Vec::<PathBuf>::new());
        prop_assert_eq!(sobrantes(dir.path(), &dests), Vec::<PathBuf>::new());
        let hay_fallo = resps.iter().any(|r| r.falla());
        prop_assert_eq!(res.is_err(), hay_fallo, "{:?}", res);
        let validos = rt().block_on(async {
            let mut v = Vec::new();
            for t in &tasks {
                v.push((t.dest.exists(), is_valid(t, Verify::Full).await));
            }
            v
        });
        for (existe, valido) in validos {
            prop_assert!(!existe || valido);
        }
        if !hay_fallo {
            prop_assert_eq!(res.unwrap(), resps.len());
        }
    }

    /// With 1 to 4 downloads hanging halfway (already writing their `.part`), when another one
    /// fails (404, 500, bad hash, cut) `download_all` aborts them and no `.part` is left.
    #[test]
    fn abortar_las_colgadas_no_deja_part(
        colgadas in 1usize..5,
        fallo in prop::sample::select(&[Resp::HashMalo, Resp::NoExiste, Resp::Roto, Resp::Corta][..]),
        puesto in 0usize..5,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let res = rt().block_on(async {
            // It fails when the hanging ones already have their `.part`.
            let srv = servidor_esperando(dir.path(), colgadas).await;
            let c = cuerpo(0);
            let mut urls = vec![srv.url("/lento"); colgadas];
            urls.insert(
                puesto.min(colgadas),
                match fallo {
                    Resp::HashMalo => srv.url("/malo"),
                    Resp::NoExiste => srv.url("/404"),
                    Resp::Roto => srv.url("/500"),
                    _ => srv.url(&format!("/corta/{}", hex::encode(&c))),
                },
            );
            let n = urls.len();
            let tasks: Vec<DownloadTask> = urls
                .into_iter()
                .enumerate()
                .map(|(i, url)| DownloadTask {
                    url,
                    dest: dir.path().join(format!("out/c{i}/f{i}.jar")),
                    sha1: Some(sha1_de(&c)),
                    size: None,
                })
                .collect();
            tokio::time::timeout(
                LIMITE,
                download_all(&http(dir.path(), false), tasks, n, Verify::Size, |_, _| {}),
            )
            .await
        });
        prop_assert!(res.is_ok(), "download_all se colgó: no abortó las descargas colgadas");
        let res = res.unwrap();
        prop_assert!(res.is_err(), "{:?}", res);
        prop_assert_eq!(partes(dir.path()), Vec::<PathBuf>::new());
        let mut todos = Vec::new();
        archivos(dir.path(), &mut todos);
        prop_assert_eq!(todos, Vec::<PathBuf>::new());
    }

    /// Cancelling the download (timeout at any instant) leaves no `.part` either; if the
    /// destination came to exist, it is the whole file.
    #[test]
    fn descarga_cancelada_no_deja_part(
        con_sha256 in any::<bool>(),
        lenta in any::<bool>(),
        ms in 60u64..150,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a/b/f.bin");
        let c = cuerpo(7);
        rt().block_on(async {
            let srv = servidor().await;
            let url = if lenta {
                srv.url("/lento")
            } else {
                srv.url(&format!("/pausa/{}", hex::encode(&c)))
            };
            let http = http(dir.path(), false);
            let sha256 = hex::encode(sha2::Sha256::digest(&c));
            let sha1 = sha1_de(&c);
            let fut = async {
                if con_sha256 {
                    let file = Sha256File { url: &url, sha256: &sha256, size: None };
                    download_sha256(&http, &file, &dest, |_, _| {}).await
                } else {
                    let task = DownloadTask { url: url.clone(), dest: dest.clone(), sha1: Some(sha1), size: None };
                    download_one(&http, &task).await
                }
            };
            let _ = tokio::time::timeout(Duration::from_millis(ms), fut).await;
        });
        prop_assert_eq!(partes(dir.path()), Vec::<PathBuf>::new());
        prop_assert_eq!(sobrantes(dir.path(), std::slice::from_ref(&dest)), Vec::<PathBuf>::new());
        if dest.exists() {
            prop_assert_eq!(std::fs::read(&dest).unwrap(), c);
        }
    }

    /// Offline, `download_one` and `download_sha256` return `Offline` with the requested URL,
    /// without opening a connection or creating a folder, destination or `.part`.
    #[test]
    fn sin_conexion_no_pide_ni_escribe(
        url in prop_oneof![weird_string().prop_map(Some), Just(None)],
        niveles in prop::collection::vec(nombre(), 0..4),
        sha in weird_string(),
        size in prop::option::of(any::<u64>()),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut dest = dir.path().join("out");
        for n in &niveles {
            dest.push(n);
        }
        dest.push("f.bin");
        let (e1, e2, url, pedidas) = rt().block_on(async {
            let srv = servidor().await;
            let url = url.unwrap_or_else(|| srv.url("/hex/61"));
            let http = http(dir.path(), true);
            let task = DownloadTask { url: url.clone(), dest: dest.clone(), sha1: None, size };
            let e1 = download_one(&http, &task).await;
            let file = Sha256File { url: &url, sha256: &sha, size };
            let e2 = download_sha256(&http, &file, &dest, |_, _| {}).await;
            (e1, e2, url, srv.peticiones())
        });
        for e in [e1, e2] {
            match e {
                Err(Error::Offline { url: u }) => prop_assert_eq!(&u, &url),
                otro => prop_assert!(false, "{otro:?}"),
            }
        }
        prop_assert_eq!(pedidas, 0);
        prop_assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// The destination may be in folders that do not exist yet (0 to 4 levels) and it is
    /// downloaded the same as if they existed: whole file in its place and no `.part`.
    #[test]
    fn crea_las_carpetas_del_destino(
        niveles in prop::collection::vec(nombre(), 0..5),
        datos in prop::collection::vec(any::<u8>(), 0..2048),
        con_sha256 in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut dest = dir.path().join("out");
        for n in &niveles {
            dest.push(n);
        }
        dest.push("f.bin");
        let res = rt().block_on(async {
            let srv = servidor().await;
            let url = srv.url(&format!("/hex/{}", hex::encode(&datos)));
            let http = http(dir.path(), false);
            if con_sha256 {
                let sha256 = hex::encode(sha2::Sha256::digest(&datos));
                let file = Sha256File { url: &url, sha256: &sha256, size: Some(datos.len() as u64) };
                download_sha256(&http, &file, &dest, |_, _| {}).await
            } else {
                let task = DownloadTask {
                    url,
                    dest: dest.clone(),
                    sha1: Some(sha1_de(&datos)),
                    size: Some(datos.len() as u64),
                };
                download_one(&http, &task).await
            }
        });
        prop_assert!(res.is_ok(), "{:?}", res);
        prop_assert_eq!(std::fs::read(&dest).unwrap(), datos);
        prop_assert_eq!(partes(dir.path()), Vec::<PathBuf>::new());
    }
}

/// What is announced about a file (hash or size) versus what the server serves.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Anuncio {
    Ninguno,
    Correcto,
    Incorrecto,
}

fn anuncio() -> impl Strategy<Value = Anuncio> {
    prop_oneof![
        Just(Anuncio::Ninguno),
        Just(Anuncio::Correcto),
        Just(Anuncio::Incorrecto)
    ]
}

/// The `bueno` hash as is, with another body, or none.
fn hash_anunciado(a: Anuncio, bueno: String) -> Option<String> {
    match a {
        Anuncio::Ninguno => None,
        Anuncio::Correcto => Some(bueno),
        Anuncio::Incorrecto => Some("0".repeat(bueno.len())),
    }
}

proptest! {
    #![proptest_config(config(48))]

    /// A file only appears at its destination if what was announced (SHA-1 or SHA-256 and size)
    /// matches what was received, and then it is the whole body. If it does not match (or the
    /// connection is cut) it fails and neither destination nor `.part` is left.
    #[test]
    fn solo_llega_al_destino_lo_verificado(
        datos in prop::collection::vec(any::<u8>(), 0..4096),
        hash in anuncio(),
        tamano in anuncio(),
        corta in any::<bool>(),
        con_sha256 in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a/f.jar");
        let size = match tamano {
            Anuncio::Ninguno => None,
            Anuncio::Correcto => Some(datos.len() as u64),
            Anuncio::Incorrecto => Some(datos.len() as u64 + 1),
        };
        // The SHA-256 of `download_sha256` is mandatory: without it there is no hash to announce.
        let hash = if con_sha256 && hash == Anuncio::Ninguno { Anuncio::Correcto } else { hash };
        let res = rt().block_on(async {
            let srv = servidor().await;
            let ruta = if corta { "corta" } else { "hex" };
            let url = srv.url(&format!("/{ruta}/{}", hex::encode(&datos)));
            let http = http(dir.path(), false);
            if con_sha256 {
                let sha256 = hash_anunciado(hash, hex::encode(sha2::Sha256::digest(&datos))).unwrap();
                let file = Sha256File { url: &url, sha256: &sha256, size };
                download_sha256(&http, &file, &dest, |_, _| {}).await
            } else {
                let task = DownloadTask {
                    url,
                    dest: dest.clone(),
                    sha1: hash_anunciado(hash, sha1_de(&datos)),
                    size,
                };
                download_one(&http, &task).await
            }
        });
        let debe_fallar = corta || hash == Anuncio::Incorrecto || tamano == Anuncio::Incorrecto;
        prop_assert_eq!(res.is_err(), debe_fallar, "{:?}", res);
        if debe_fallar {
            prop_assert!(!dest.exists());
        } else {
            prop_assert_eq!(std::fs::read(&dest).unwrap(), datos);
        }
        prop_assert_eq!(partes(dir.path()), Vec::<PathBuf>::new());
    }
}

proptest! {
    // Each case reads a few MiB (at most three attempts).
    #![proptest_config(config(12))]

    /// An endless stream (with or without `content-length`, announcing more than declared or
    /// not) does not fill the disk: with a known `size` the download cuts off as soon as it is
    /// exceeded, fails, and the server does not get to send much more than `size` (the slack is
    /// the socket buffers, not the server's limit). Neither `.part` nor destination is left.
    #[test]
    fn flujo_infinito_se_corta_al_pasar_el_tamano(
        size in prop_oneof![Just(0u64), 1u64..(2 << 20)],
        anuncia in prop_oneof![Just(0u64), Just(1u64 << 40), Just(u64::MAX / 2)],
        con_sha256 in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a/f.jar");
        let (res, servidos) = rt().block_on(async {
            let srv = servidor().await;
            let url = srv.url(&format!("/infinito/{anuncia}"));
            let http = http(dir.path(), false);
            let res = tokio::time::timeout(LIMITE, async {
                if con_sha256 {
                    let sha256 = "0".repeat(64);
                    let file = Sha256File { url: &url, sha256: &sha256, size: Some(size) };
                    download_sha256(&http, &file, &dest, |_, _| {}).await
                } else {
                    let task = DownloadTask { url, dest: dest.clone(), sha1: None, size: Some(size) };
                    download_one(&http, &task).await
                }
            })
            .await
            .expect("la descarga no terminó");
            (res, srv.max_servidos())
        });
        prop_assert!(res.is_err(), "{:?}", res);
        prop_assert!(
            servidos <= size + HOLGURA_SOCKET,
            "el servidor mandó {servidos} bytes para un tamaño declarado de {size}"
        );
        prop_assert!(servidos < TOPE_INFINITO);
        prop_assert!(!dest.exists());
        prop_assert_eq!(partes(dir.path()), Vec::<PathBuf>::new());
    }
}

/// A size that is only a hint (`Verify::Hash`) still stops an endless stream, not far above it.
#[test]
fn flujo_infinito_se_corta_aunque_el_tamano_sea_una_pista() {
    for anuncia in [0u64, 1 << 40] {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("a/f.jar");
        let (res, servidos) = rt().block_on(async {
            let srv = servidor().await;
            let task = DownloadTask {
                url: srv.url(&format!("/infinito/{anuncia}")),
                dest: dest.clone(),
                sha1: Some("0".repeat(40)),
                size: Some(1000),
            };
            let http = http(dir.path(), false);
            let tarea = download_all(&http, vec![task], 1, Verify::Hash, |_, _| {});
            let res = tokio::time::timeout(LIMITE, tarea)
                .await
                .expect("la descarga no terminó");
            (res, srv.max_servidos())
        });
        let Err(Error::HashMismatch { expected, .. }) = &res else {
            panic!("{res:?}");
        };
        assert_eq!(
            *expected,
            format!("at most {} bytes", 2000 + MARGEN_DE_LA_PISTA)
        );
        assert!(servidos <= tope_holgado(Some(1000)) + HOLGURA_SOCKET);
        assert!(!dest.exists());
        assert_eq!(partes(dir.path()), Vec::<PathBuf>::new());
    }
}

/// Without a known size the same holds, with `MAX_SIN_TAMANO` as the size: an endless
/// stream (announcing a length or not) fails once it passes the cap, and leaves nothing.
#[test]
fn flujo_infinito_sin_tamano_se_corta_al_pasar_el_tope() {
    for anuncia in [0u64, 1 << 40] {
        for con_sha256 in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let dest = dir.path().join("a/f.jar");
            let (res, servidos) = rt().block_on(async {
                let srv = servidor().await;
                let url = srv.url(&format!("/infinito/{anuncia}"));
                let http = http(dir.path(), false);
                let res = tokio::time::timeout(LIMITE, async {
                    if con_sha256 {
                        let sha256 = "0".repeat(64);
                        let file = Sha256File {
                            url: &url,
                            sha256: &sha256,
                            size: None,
                        };
                        download_sha256(&http, &file, &dest, |_, _| {}).await
                    } else {
                        let task = DownloadTask {
                            url,
                            dest: dest.clone(),
                            sha1: None,
                            size: None,
                        };
                        download_one(&http, &task).await
                    }
                })
                .await
                .expect("la descarga no terminó");
                (res, srv.max_servidos())
            });
            let caso = format!("anuncia {anuncia}, sha256 {con_sha256}");
            assert!(res.is_err(), "{caso}: {res:?}");
            assert!(
                servidos <= MAX_SIN_TAMANO + HOLGURA_SOCKET,
                "{caso}: el servidor mandó {servidos} bytes sin tamaño declarado"
            );
            assert!(!dest.exists(), "{caso}");
            assert_eq!(partes(dir.path()), Vec::<PathBuf>::new(), "{caso}");
        }
    }
}

proptest! {
    // Each case is 40 batches (~0.5 s in debug).
    #![proptest_config(config(10))]

    /// Like `abortar_las_colgadas_no_deja_part` but without waiting for anything: one task
    /// fails right away (404, 500, bad hash) and the others respond with or without a delay of
    /// 0 to 5 ms, so the abort arrives at any instant, also while the blocking pool is creating
    /// its `.part`. Each batch is repeated and, before looking at the folder, it waits for the
    /// pool to finish what is pending.
    #[test]
    fn abortar_en_cualquier_instante_no_deja_part(
        n in 2usize..9,
        fallo in prop::sample::select(&[Resp::NoExiste, Resp::Roto, Resp::HashMalo][..]),
        puesto in 0usize..8,
        retrasos in prop::collection::vec(prop::option::of(0u64..6), 8),
        concurrencia in 1usize..9,
    ) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        const VECES: usize = 40;
        let puesto = puesto % n;
        let dir = tempfile::tempdir().unwrap();
        // A single blocking thread: what is queued is done in order, so an empty
        // `spawn_blocking` waits for everything before it.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let lotes = rt.block_on(async {
            let srv = MockServer::start().await;
            for (i, retraso) in retrasos.iter().take(n).enumerate() {
                let r = if i == puesto {
                    match fallo {
                        Resp::NoExiste => ResponseTemplate::new(404),
                        Resp::Roto => ResponseTemplate::new(500),
                        _ => ResponseTemplate::new(200).set_body_bytes("malo"),
                    }
                } else {
                    let r = ResponseTemplate::new(200).set_body_bytes(cuerpo(i));
                    match retraso {
                        Some(ms) => r.set_delay(Duration::from_millis(*ms)),
                        None => r,
                    }
                };
                Mock::given(method("GET"))
                    .and(path(format!("/f{i}")))
                    .respond_with(r)
                    .mount(&srv)
                    .await;
            }
            let http = http(dir.path(), false);
            let mut lotes = Vec::new();
            for vez in 0..VECES {
                let out = dir.path().join(format!("out{vez}"));
                let tasks: Vec<DownloadTask> = (0..n)
                    .map(|i| DownloadTask {
                        url: format!("{}/f{i}", srv.uri()),
                        dest: out.join(format!("c{i}/f{i}.jar")),
                        sha1: Some(sha1_de(&cuerpo(i))),
                        size: None,
                    })
                    .collect();
                // Slow disk (antivirus, network): each pool operation waits a little, so the abort
                // may arrive with a `create` in the queue.
                let lento = tokio::spawn(async {
                    loop {
                        let us = fastrand::u64(0..1000);
                        let _ = tokio::task::spawn_blocking(move || {
                            std::thread::sleep(Duration::from_micros(us))
                        })
                        .await;
                    }
                });
                let res = tokio::time::timeout(
                    LIMITE,
                    download_all(&http, tasks, concurrencia, Verify::Size, |_, _| {}),
                )
                .await;
                lento.abort();
                tokio::task::spawn_blocking(|| ()).await.unwrap();
                lotes.push((res, partes(&out)));
            }
            lotes
        });
        let mut con_part = 0;
        for (res, p) in &lotes {
            prop_assert!(res.is_ok(), "download_all se colgó");
            prop_assert!(res.as_ref().unwrap().is_err(), "{:?}", res);
            if !p.is_empty() {
                con_part += 1;
            }
        }
        let ejemplo = lotes.iter().map(|(_, p)| p).find(|p| !p.is_empty());
        prop_assert_eq!(con_part, 0, "{} de {} lotes dejaron un .part, p. ej. {:?}", con_part, VECES, ejemplo);
    }
}

/// What the destination of a task is like on disk before the `stat` pass.
#[derive(Debug, Clone, Copy)]
enum EnDisco {
    Falta,
    OtroTam,
    Carpeta,
    Bien,
}

proptest! {
    #![proptest_config(config(48))]

    /// Spread among however many threads there are, the `stat` pass leaves pending exactly what
    /// is missing, has another size or is not a file, in input order; and its progress notices
    /// add up those that were already fine. With `Verify::Full` and something to hash it leaves
    /// everything (`is_valid` decides, as before).
    #[test]
    fn la_pasada_de_stat_deja_los_pendientes_en_orden(
        estados in prop::collection::vec(
            (
                prop_oneof![
                    1 => Just(EnDisco::Falta),
                    1 => Just(EnDisco::OtroTam),
                    1 => Just(EnDisco::Carpeta),
                    3 => Just(EnDisco::Bien),
                ],
                any::<bool>(),
                any::<bool>(),
            ),
            0..300,
        ),
        concurrencia in 0usize..40,
        completo in any::<bool>(),
    ) {
        let verify = if completo { Verify::Full } else { Verify::Size };
        let dir = tempfile::tempdir().unwrap();
        let hashear = completo && estados.iter().any(|&(_, _, con_sha1)| con_sha1);
        let mut tasks = Vec::new();
        let mut esperadas = Vec::new();
        for (i, &(estado, con_tam, con_sha1)) in estados.iter().enumerate() {
            let dest = dir.path().join(format!("o/{:02}/f{i}", i % 7));
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            match estado {
                EnDisco::Falta => {}
                EnDisco::OtroTam => std::fs::write(&dest, b"demasiado largo").unwrap(),
                EnDisco::Carpeta => std::fs::create_dir_all(&dest).unwrap(),
                EnDisco::Bien => std::fs::write(&dest, b"xxxxx").unwrap(),
            }
            let task = DownloadTask {
                url: format!("http://127.0.0.1:9/f{i}"),
                dest,
                sha1: con_sha1.then(|| sha1_de(b"xxxxx")),
                size: con_tam.then_some(5),
            };
            // Without a known size, a file of another size is valid.
            let por_stat = match estado {
                EnDisco::Bien => true,
                EnDisco::OtroTam => !con_tam,
                EnDisco::Falta | EnDisco::Carpeta => false,
            };
            if !por_stat || hashear {
                esperadas.push(task.clone());
            }
            tasks.push(task);
        }
        let mut avisos = Vec::new();
        let pendientes = rt()
            .block_on(pendientes_por_stat(tasks.clone(), concurrencia, verify, |n| avisos.push(n)))
            .unwrap();
        prop_assert_eq!(&pendientes, &esperadas);
        prop_assert!(avisos.iter().all(|&n| n > 0), "{:?}", avisos);
        prop_assert_eq!(
            avisos.iter().sum::<u64>(),
            (tasks.len() - esperadas.len()) as u64
        );
    }
}

/// The usual order and duplicates: `sort_by` by `Path::cmp` and `dedup_by`.
fn ordenadas_de_siempre(mut tasks: Vec<DownloadTask>) -> Vec<DownloadTask> {
    tasks.sort_by(|a, b| a.dest.cmp(&b.dest));
    tasks.dedup_by(|a, b| a.dest == b.dest);
    tasks
}

/// One task per path; the URL says which one it is (among repeated destinations, which one
/// survives).
fn tareas_en(rutas: &[String]) -> Vec<DownloadTask> {
    rutas
        .iter()
        .enumerate()
        .map(|(i, r)| DownloadTask {
            url: format!("http://127.0.0.1:9/{i}"),
            dest: PathBuf::from(r),
            sha1: None,
            size: Some(i as u64),
        })
        .collect()
}

/// A normal name: few characters so that there are ties, prefixes of other names and `-`
/// and `_` (which come before and after `/` in the bytes).
fn nombre_normal_corto() -> impl Strategy<Value = String> {
    "[a-c\\-_ ][a-c.\\-_ ]{0,2}"
}

/// Any piece of a path: also empty, `.` and `..`.
fn trozo_cualquiera() -> impl Strategy<Value = String> {
    "[a-c.\\-]{0,3}"
}

fn raiz() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        Just("/"),
        Just("/x/"),
        Just("/x/y/"),
        Just("/.o/"),
        Just("/x/./"),
        Just("/x//"),
        Just("x/y/"),
    ]
}

proptest! {
    #![proptest_config(config(64))]

    /// With normal paths (those of the assets) the order by key is that of `Path::cmp`, with the
    /// same duplicates discarded, and it is the path taken (on Unix).
    #[test]
    fn ordenar_por_destino_es_el_de_path_cmp(
        raiz in raiz(),
        hijos in prop::collection::vec(prop::collection::vec(nombre_normal_corto(), 1..5), 64..220),
    ) {
        let rutas: Vec<String> = hijos.iter().map(|h| format!("{raiz}{}", h.join("/"))).collect();
        let tasks = tareas_en(&rutas);
        let esperadas = ordenadas_de_siempre(tasks.clone());
        #[cfg(unix)]
        {
            let mut por_clave = tasks.clone();
            prop_assert!(ordenar_por_clave(&mut por_clave), "no tomó el camino por clave");
        }
        let mut tasks = tasks;
        ordenar_por_destino(&mut tasks);
        prop_assert_eq!(tasks, esperadas);
    }

    /// With odd pieces (`.`, `..`, `//`, trailing `/`, empty) or paths with no common root, the
    /// usual result still comes out.
    #[test]
    fn ordenar_por_destino_con_rutas_raras_es_el_de_siempre(
        raiz in raiz(),
        hijos in prop::collection::vec(prop::collection::vec(trozo_cualquiera(), 0..5), 0..220),
        sin_raiz in any::<bool>(),
    ) {
        let rutas: Vec<String> = hijos
            .iter()
            .map(|h| format!("{}{}", if sin_raiz { "" } else { raiz }, h.join("/")))
            .collect();
        let tasks = tareas_en(&rutas);
        let esperadas = ordenadas_de_siempre(tasks.clone());
        let mut tasks = tasks;
        ordenar_por_destino(&mut tasks);
        prop_assert_eq!(tasks, esperadas);
    }

    /// A single odd path among hundreds of normal paths does not change the order.
    #[test]
    fn una_ruta_rara_entre_normales_no_cambia_el_orden(
        hijos in prop::collection::vec(prop::collection::vec(nombre_normal_corto(), 1..4), 64..150),
        rara in prop_oneof![
            Just("/x/./a"), Just("/x/../a"), Just("/x//a"), Just("/x/a/"), Just("/x"),
            Just("/x/a\0b"), Just("/x/a/\0"), Just("x/a"), Just(""), Just("/"),
        ],
        donde in any::<prop::sample::Index>(),
    ) {
        let mut rutas: Vec<String> = hijos.iter().map(|h| format!("/x/{}", h.join("/"))).collect();
        rutas.insert(donde.index(rutas.len() + 1), rara.to_owned());
        let tasks = tareas_en(&rutas);
        let esperadas = ordenadas_de_siempre(tasks.clone());
        let mut tasks = tasks;
        ordenar_por_destino(&mut tasks);
        prop_assert_eq!(tasks, esperadas);
    }
}

/// What is on disk for an assets object.
#[derive(Debug, Clone, Copy)]
enum Objeto {
    Falta,
    /// A file of this size.
    Con(u64),
    Carpeta,
}

proptest! {
    #![proptest_config(config(24))]

    /// With any assets index (hashes that repeat with different sizes, files that are missing,
    /// of another size or that are folders), `download_all` without network accepts as good and
    /// sends to download exactly what it always did: with one download at a time it fails with
    /// the URL of the first pending one in `Path` order; if none remains, it returns 0 and the
    /// progress ends at the total of distinct destinations.
    #[test]
    fn los_assets_pendientes_son_los_de_siempre(
        objetos in prop::collection::vec((0u8..40, 0u64..4), 0..150),
        en_disco in prop::collection::vec(
            prop_oneof![
                2 => Just(Objeto::Falta),
                6 => (0u64..4).prop_map(Objeto::Con),
                1 => Just(Objeto::Carpeta),
            ],
            40..=40,
        ),
        concurrencia in 1usize..4,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let raiz = dir.path().join("objects");
        let hash = |k: u8| format!("{:02x}{k:038x}", k % 9);
        for (k, objeto) in en_disco.iter().enumerate() {
            let dest = raiz.join(&hash(k as u8)[..2]).join(hash(k as u8));
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            match *objeto {
                Objeto::Falta => {}
                Objeto::Con(n) => std::fs::write(&dest, vec![b'x'; n as usize]).unwrap(),
                Objeto::Carpeta => std::fs::create_dir_all(&dest).unwrap(),
            }
        }
        let tasks: Vec<DownloadTask> = objetos
            .iter()
            .enumerate()
            .map(|(i, &(k, size))| DownloadTask {
                url: format!("https://resources.download.minecraft.net/{}/{}?{i}", &hash(k)[..2], hash(k)),
                dest: raiz.join(&hash(k)[..2]).join(hash(k)),
                sha1: Some(hash(k)),
                size: Some(size),
            })
            .collect();
        let distintas = ordenadas_de_siempre(tasks.clone());
        let pendientes: Vec<&DownloadTask> = distintas
            .iter()
            .filter(|t| {
                !std::fs::metadata(&t.dest)
                    .is_ok_and(|m| m.is_file() && Some(m.len()) == t.size)
            })
            .collect();

        let vistos = Arc::new(std::sync::Mutex::new(Vec::new()));
        let anotar = vistos.clone();
        let res = rt().block_on(download_all(
            &http(dir.path(), true),
            tasks,
            concurrencia,
            Verify::Size,
            move |hechas, total| anotar.lock().unwrap().push((hechas, total)),
        ));
        match (&res, pendientes.first()) {
            (Ok(bajados), None) => {
                prop_assert_eq!(*bajados, 0);
                let vistos = vistos.lock().unwrap();
                let total = distintas.len() as u64;
                prop_assert!(vistos.iter().all(|&(_, t)| t == total), "{:?}", vistos);
                prop_assert_eq!(vistos.last().map(|&(h, _)| h), (total > 0).then_some(total));
            }
            (Err(Error::Offline { url }), Some(primera)) => {
                if concurrencia == 1 {
                    prop_assert_eq!(url, &primera.url);
                } else {
                    prop_assert!(pendientes.iter().any(|t| t.url == *url), "{url}");
                }
            }
            _ => prop_assert!(false, "pendientes {:?}, resultado {:?}", pendientes.len(), res),
        }
    }
}
