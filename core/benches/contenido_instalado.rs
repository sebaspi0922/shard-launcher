//! Content tab of an instance with 50 and 300 mods: what runs when it is opened (icons and
//! search for new versions, which the interface launches at the same time) against a
//! mocked Modrinth (wiremock), no network. A third of the jars are not in `content.json`
//! (they are recognized by SHA-1) and the rest are (Modrinth).
//! `primera` = freshly opened core, with no icon cache and no SHA-1 cache;
//! `reapertura` = the same core with everything already queried once.
//! `iconos_en_abrir_primera` measures only how long the icons take when the tab is opened
//! (with `check_updates` running at the same time). `lista` measures only
//! `Content::list` (the disk scan). `abrir_primera_hashes` is the first open of a new
//! session (new core, no icon cache) with the same jars and the SHA-1 cache that a
//! previous session left on disk, if the core saves it. The `_frio` variants first drop
//! the jars from the system page cache (Unix only; you do not need to be root, but the
//! jars must already be written to disk).
//!
//! The `contenido_instalado_red` group repeats `iconos_en_abrir_primera` and
//! `abrir_primera` with 300 mods against a mocked Modrinth that takes `RETARDO` per
//! request and answers with real projects and versions (like the real network): this shows
//! whether the requests go in series or in parallel.
//!
//! The jars (from 0.25 to 2.75 MB) are written to `$SHARD_BENCH_DIR` if it exists (they
//! may not fit in `/tmp`) or to the temporary directory.

mod comun;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use lcore::content::{Content, ContentEndpoints, ContentFile, ContentIndex};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// Fixed latency per request of the `contenido_instalado_red` group.
const RETARDO: Duration = Duration::from_millis(50);

/// Reproducible content, different in each jar (xorshift seeded with `i`).
fn jar(i: usize) -> Vec<u8> {
    let largo = 256 * 1024 + (i * 977_311) % (2_560 * 1024);
    let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ (i as u64 + 1).wrapping_mul(0xD6E8_FEB8_6659_FD93);
    let mut datos = Vec::with_capacity(largo);
    while datos.len() < largo {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        datos.extend_from_slice(&x.to_le_bytes());
    }
    datos.truncate(largo);
    datos
}

/// Writes `n` mods to the instance: two out of three with a Modrinth entry.
fn crear_mods(core: &lcore::Core, id: &str, n: usize) {
    let dir = core.instance_game_dir(id).unwrap().join("mods");
    std::fs::create_dir_all(&dir).unwrap();
    let mut index = ContentIndex::default();
    for i in 0..n {
        let nombre = format!("mod-de-prueba-{i:04}.jar");
        std::fs::write(dir.join(&nombre), jar(i)).unwrap();
        if i % 3 != 0 {
            index.files.push(ContentFile {
                kind: "mod".into(),
                file: nombre,
                enabled: true,
                source: "modrinth".into(),
                project_id: Some(format!("P{i:07}")),
                project_name: Some(format!("Mod de prueba {i}")),
                version_id: Some(format!("V{i:07}")),
                version_number: Some("1.0.0".into()),
                sha1: None,
                url: None,
                category: None,
            });
        }
    }
    let ruta = core.instance_dir(id).unwrap().join("content.json");
    std::fs::write(ruta, serde_json::to_vec(&index).unwrap()).unwrap();
}

/// Drops the instances' jars from the page cache (what is left of reading them cold after
/// booting the machine). Unix only.
#[cfg(unix)]
fn enfriar(mods: &Path) {
    use std::os::fd::AsRawFd;
    for e in std::fs::read_dir(mods).unwrap() {
        let f = std::fs::File::open(e.unwrap().path()).unwrap();
        f.sync_all().unwrap();
        // SAFETY: valid descriptor, open for the duration of the call.
        unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
}

/// The SHA-1 cache is written in the background: we wait for it to appear and to finish
/// (with a core that does not save it, it never appears: cap of 3 s).
fn esperar_hashes(archivo: &Path) {
    for _ in 0..300 {
        if archivo.is_file() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(200));
}

fn raiz() -> tempfile::TempDir {
    match std::env::var_os("SHARD_BENCH_DIR") {
        Some(base) => {
            std::fs::create_dir_all(&base).unwrap();
            tempfile::tempdir_in(base).unwrap()
        }
        None => tempfile::tempdir().unwrap(),
    }
}

async fn contenido(dir: &Path, uri: &str) -> Content {
    // Online (towards the local server): offline it would not request anything.
    let core = comun::core_en(dir, false).await;
    Content::new(
        core,
        ContentEndpoints {
            modrinth: uri.into(),
            curseforge: "http://sin-red.invalid".into(),
        },
    )
}

/// What the interface does when opening the tab: both at the same time.
async fn abrir(c: &Content, id: &str) -> (usize, usize) {
    let (iconos, nuevas) = tokio::join!(c.icons(id), c.check_updates(id));
    (iconos.unwrap().len(), nuevas.unwrap().len())
}

/// The same, measuring how long `icons` takes inside the open (what the interface waits
/// for to paint the icons while `check_updates` also runs).
async fn abrir_midiendo_iconos(c: &Content, id: &str) -> Duration {
    let inicio = Instant::now();
    let iconos = async {
        c.icons(id).await.unwrap();
        inicio.elapsed()
    };
    let (t, nuevas) = tokio::join!(iconos, c.check_updates(id));
    nuevas.unwrap();
    t
}

fn contenido_instalado(c: &mut Criterion) {
    let rt = comun::runtime();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        // Modrinth does not know any SHA-1: no icons and no new versions.
        for ruta in ["/version_files", "/version_files/update"] {
            Mock::given(method("POST"))
                .and(path(ruta))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
                .mount(&server)
                .await;
        }
        server
    });

    for n in [50usize, 300] {
        let dir = raiz();
        let (id, abierto, mods) = rt.block_on(async {
            let core = comun::core_en(dir.path(), false).await;
            let ids = comun::crear_instancias(&core, 1).await;
            crear_mods(&core, &ids[0], n);
            let mods = core.instance_game_dir(&ids[0]).unwrap().join("mods");
            (
                ids[0].clone(),
                contenido(dir.path(), &server.uri()).await,
                mods,
            )
        });
        let cache_iconos: PathBuf = dir.path().join("cache").join("content-icons.json");
        let cache_hashes: PathBuf = dir.path().join("cache").join("content-hashes.json");
        #[cfg(not(unix))]
        let _ = &mods;
        // A jar touched less than 2 s ago is not remembered (margin of the SHA-1 cache): we let
        // that time pass before measuring anything.
        std::thread::sleep(Duration::from_millis(2_500));

        let mut group = c.benchmark_group("contenido_instalado");
        group.sample_size(10);
        // New core with no icon cache: it is prepared outside the measurement.
        let nuevo = || {
            let _ = std::fs::remove_file(&cache_iconos);
            rt.block_on(contenido(dir.path(), &server.uri()))
        };
        // Also with no SHA-1 cache on disk. The previous iteration may still be writing it in the
        // background: we wait and delete it.
        let nuevo_sin_hashes = || {
            std::thread::sleep(Duration::from_millis(100));
            let _ = std::fs::remove_file(&cache_hashes);
            nuevo()
        };
        group.bench_function(BenchmarkId::new("iconos_primera", n), |b| {
            b.iter_batched(
                nuevo_sin_hashes,
                |c| rt.block_on(c.icons(&id)).unwrap(),
                BatchSize::PerIteration,
            );
        });
        group.bench_function(BenchmarkId::new("updates_primera", n), |b| {
            b.iter_batched(
                nuevo_sin_hashes,
                |c| rt.block_on(c.check_updates(&id)).unwrap(),
                BatchSize::PerIteration,
            );
        });
        group.bench_function(BenchmarkId::new("abrir_primera", n), |b| {
            b.iter_batched(
                nuevo_sin_hashes,
                |c| rt.block_on(abrir(&c, &id)),
                BatchSize::PerIteration,
            );
        });
        // How long `icons` takes inside `abrir_primera` (only that time counts).
        group.bench_function(BenchmarkId::new("iconos_en_abrir_primera", n), |b| {
            b.iter_custom(|veces| {
                (0..veces)
                    .map(|_| {
                        let c = nuevo_sin_hashes();
                        rt.block_on(abrir_midiendo_iconos(&c, &id))
                    })
                    .sum()
            });
        });

        // Reopen: it was already opened once (icon cache written).
        let _ = std::fs::remove_file(&cache_iconos);
        rt.block_on(abrir(&abierto, &id));
        assert!(cache_iconos.is_file(), "la primera apertura deja la caché");
        // New session with the SHA-1 cache that the previous one left on disk (it is written in
        // the background: we wait for it to appear).
        esperar_hashes(&cache_hashes);
        group.bench_function(BenchmarkId::new("abrir_primera_hashes", n), |b| {
            b.iter_batched(
                nuevo,
                |c| rt.block_on(abrir(&c, &id)),
                BatchSize::PerIteration,
            );
        });
        #[cfg(unix)]
        {
            group.bench_function(BenchmarkId::new("abrir_primera_frio", n), |b| {
                b.iter_batched(
                    || {
                        let c = nuevo_sin_hashes();
                        enfriar(&mods);
                        c
                    },
                    |c| rt.block_on(abrir(&c, &id)),
                    BatchSize::PerIteration,
                );
            });
            // `nuevo_sin_hashes` deleted the SHA-1 cache: it is left in place again.
            rt.block_on(abrir(&nuevo(), &id));
            esperar_hashes(&cache_hashes);
            group.bench_function(BenchmarkId::new("abrir_primera_hashes_frio", n), |b| {
                b.iter_batched(
                    || {
                        let c = nuevo();
                        enfriar(&mods);
                        c
                    },
                    |c| rt.block_on(abrir(&c, &id)),
                    BatchSize::PerIteration,
                );
            });
        }
        group.bench_function(BenchmarkId::new("iconos_reapertura", n), |b| {
            b.iter(|| rt.block_on(abierto.icons(&id)).unwrap());
        });
        group.bench_function(BenchmarkId::new("updates_reapertura", n), |b| {
            b.iter(|| rt.block_on(abierto.check_updates(&id)).unwrap());
        });
        group.bench_function(BenchmarkId::new("abrir_reapertura", n), |b| {
            b.iter(|| rt.block_on(abrir(&abierto, &id)));
        });
        // Only the list (the scan of `mods/`): what icons, new versions and the tab itself repeat
        // when opening.
        group.bench_function(BenchmarkId::new("lista", n), |b| {
            b.iter(|| rt.block_on(abierto.list(&id)).unwrap());
        });
        group.finish();
    }
}

/// Modrinth with fixed latency that does know the projects: `GET /projects` returns one
/// project with an icon per id, `POST /version_files` one version (of a different project
/// per SHA-1) and `POST /version_files/update` a newer one.
async fn modrinth_con_latencia() -> MockServer {
    fn hashes(req: &Request) -> Vec<String> {
        let cuerpo: Value = req.body_json().unwrap();
        cuerpo["hashes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h.as_str().unwrap().to_owned())
            .collect()
    }
    fn version(hash: &str, nueva: bool) -> Value {
        let prefijo = &hash[..10];
        json!({
            "id": if nueva { format!("N{prefijo}") } else { format!("V{prefijo}") },
            "project_id": format!("H{prefijo}"),
            "version_number": if nueva { "2.0.0" } else { "1.0.0" },
            "files": [{
                "hashes": { "sha1": if nueva { format!("{:0>40}", prefijo) } else { hash.to_owned() } },
                "url": "https://cdn.modrinth.test/mod.jar",
                "filename": "mod.jar",
                "primary": true,
                "size": 1,
            }],
        })
    }
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(|req: &Request| {
            let cuerpo: serde_json::Map<String, Value> = hashes(req)
                .into_iter()
                .map(|h| (h.clone(), version(&h, false)))
                .collect();
            ResponseTemplate::new(200)
                .set_body_json(cuerpo)
                .set_delay(RETARDO)
        })
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/version_files/update"))
        .respond_with(|req: &Request| {
            let cuerpo: serde_json::Map<String, Value> = hashes(req)
                .into_iter()
                .map(|h| (h.clone(), version(&h, true)))
                .collect();
            ResponseTemplate::new(200)
                .set_body_json(cuerpo)
                .set_delay(RETARDO)
        })
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/projects"))
        .respond_with(|req: &Request| {
            let ids = req
                .url
                .query_pairs()
                .find(|(k, _)| k == "ids")
                .map(|(_, v)| serde_json::from_str::<Vec<String>>(&v).unwrap())
                .unwrap_or_default();
            let proyectos: Vec<Value> = ids
                .iter()
                .map(|id| {
                    json!({
                        "id": id,
                        "slug": id.to_lowercase(),
                        "project_type": "mod",
                        "title": format!("Proyecto {id}"),
                        "icon_url": format!("https://cdn.modrinth.test/{id}.png"),
                    })
                })
                .collect();
            ResponseTemplate::new(200)
                .set_body_json(proyectos)
                .set_delay(RETARDO)
        })
        .mount(&server)
        .await;
    server
}

fn contenido_instalado_red(c: &mut Criterion) {
    let rt = comun::runtime();
    let server = rt.block_on(modrinth_con_latencia());
    let dir = raiz();
    let n = 300;
    let id = rt.block_on(async {
        let core = comun::core_en(dir.path(), false).await;
        let ids = comun::crear_instancias(&core, 1).await;
        crear_mods(&core, &ids[0], n);
        ids[0].clone()
    });
    let cache_iconos: PathBuf = dir.path().join("cache").join("content-icons.json");
    // New core, with no icon cache and no request cache: what the person opening the tab for
    // the first time sees.
    let nuevo = || {
        let _ = std::fs::remove_file(&cache_iconos);
        let _ = std::fs::remove_dir_all(dir.path().join("cache").join("http"));
        rt.block_on(contenido(dir.path(), &server.uri()))
    };

    let mut group = c.benchmark_group("contenido_instalado_red");
    group.sample_size(10);
    group.bench_function(BenchmarkId::new("iconos_en_abrir_primera", n), |b| {
        b.iter_custom(|veces| {
            (0..veces)
                .map(|_| {
                    let c = nuevo();
                    rt.block_on(abrir_midiendo_iconos(&c, &id))
                })
                .sum()
        });
    });
    group.bench_function(BenchmarkId::new("abrir_primera", n), |b| {
        b.iter_batched(
            nuevo,
            |c| rt.block_on(abrir(&c, &id)),
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(benches, contenido_instalado, contenido_instalado_red);
criterion_main!(benches);
