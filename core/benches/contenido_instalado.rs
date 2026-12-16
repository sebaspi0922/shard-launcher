//! Pestaña Contenido de una instancia con 50 y 300 mods: lo que corre al
//! abrirla (iconos y búsqueda de versiones nuevas, que la interfaz lanza a la
//! vez) contra Modrinth simulado (wiremock), sin red. Un tercio de los jars no
//! está en `content.json` (se reconocen por SHA-1) y el resto sí (Modrinth).
//! `primera` = núcleo recién abierto, sin caché de iconos ni de SHA-1;
//! `reapertura` = el mismo núcleo con todo ya consultado una vez.
//! `iconos_en_abrir_primera` mide solo lo que tardan los iconos cuando se abre
//! la pestaña (con `check_updates` corriendo a la vez). `lista` mide solo
//! `Content::list` (el escaneo del disco). `abrir_primera_hashes` es la primera
//! apertura de una sesión nueva (núcleo nuevo, sin caché de iconos) con los
//! mismos jars y la caché de SHA-1 que dejó una sesión anterior en disco, si el
//! núcleo la guarda. Las variantes `_frio` sacan antes los jars de la caché de
//! páginas del sistema (solo Unix; no hace falta ser root, pero sí que los jars
//! estén ya escritos a disco).
//!
//! El grupo `contenido_instalado_red` repite `iconos_en_abrir_primera` y
//! `abrir_primera` con 300 mods contra un Modrinth simulado que tarda
//! `RETARDO` por petición y responde con proyectos y versiones de verdad
//! (como la red real): ahí se ve si las peticiones van en serie o en paralelo.
//!
//! Los jars (de 0,25 a 2,75 MB) se escriben en `$SHARD_BENCH_DIR` si existe
//! (en `/tmp` pueden no caber) o en el directorio temporal.

mod comun;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use lcore::content::{Content, ContentEndpoints, ContentFile, ContentIndex};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// Latencia fija por petición del grupo `contenido_instalado_red`.
const RETARDO: Duration = Duration::from_millis(50);

/// Contenido reproducible y distinto en cada jar (xorshift con semilla `i`).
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

/// Escribe `n` mods en la instancia: dos de cada tres con entrada de Modrinth.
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

/// Saca de la caché de páginas los jars de las instancias (lo que queda de
/// leerlos en frío tras arrancar la máquina). Solo Unix.
#[cfg(unix)]
fn enfriar(mods: &Path) {
    use std::os::fd::AsRawFd;
    for e in std::fs::read_dir(mods).unwrap() {
        let f = std::fs::File::open(e.unwrap().path()).unwrap();
        f.sync_all().unwrap();
        // SAFETY: descriptor válido y abierto mientras dura la llamada.
        unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
}

/// La caché de SHA-1 se escribe en segundo plano: se espera a que aparezca y a
/// que termine (con un núcleo que no la guarda no aparece nunca: tope de 3 s).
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
    // En línea (hacia el servidor local): fuera de línea no pediría nada.
    let core = comun::core_en(dir, false).await;
    Content::new(
        core,
        ContentEndpoints {
            modrinth: uri.into(),
            curseforge: "http://sin-red.invalid".into(),
        },
    )
}

/// Lo que hace la interfaz al abrir la pestaña: las dos a la vez.
async fn abrir(c: &Content, id: &str) -> (usize, usize) {
    let (iconos, nuevas) = tokio::join!(c.icons(id), c.check_updates(id));
    (iconos.unwrap().len(), nuevas.unwrap().len())
}

/// Lo mismo, midiendo cuánto tarda `icons` dentro de la apertura (lo que la
/// interfaz espera para pintar los iconos mientras corre también `check_updates`).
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
        // Modrinth no conoce ningún SHA-1: sin iconos ni versiones nuevas.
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
        // Un jar tocado hace menos de 2 s no se recuerda (margen de la caché de
        // SHA-1): se deja pasar antes de medir nada.
        std::thread::sleep(Duration::from_millis(2_500));

        let mut group = c.benchmark_group("contenido_instalado");
        group.sample_size(10);
        // Núcleo nuevo y sin caché de iconos: se prepara fuera de la medición.
        let nuevo = || {
            let _ = std::fs::remove_file(&cache_iconos);
            rt.block_on(contenido(dir.path(), &server.uri()))
        };
        // Además sin caché de SHA-1 en disco. La anterior iteración puede estar
        // terminando de escribirla en segundo plano: se espera y se borra.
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
        // Lo que tarda `icons` dentro de `abrir_primera` (solo cuenta ese tiempo).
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

        // Reapertura: ya se abrió una vez (caché de iconos escrita).
        let _ = std::fs::remove_file(&cache_iconos);
        rt.block_on(abrir(&abierto, &id));
        assert!(cache_iconos.is_file(), "la primera apertura deja la caché");
        // Sesión nueva con la caché de SHA-1 que dejó la anterior en disco (se
        // escribe en segundo plano: se espera a que aparezca).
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
            // `nuevo_sin_hashes` borró la caché de SHA-1: se deja otra vez.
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
        // Solo la lista (el escaneo de `mods/`): lo que repiten iconos, versiones
        // nuevas y la propia pestaña al abrirla.
        group.bench_function(BenchmarkId::new("lista", n), |b| {
            b.iter(|| rt.block_on(abierto.list(&id)).unwrap());
        });
        group.finish();
    }
}

/// Modrinth con latencia fija que sí conoce los proyectos: `GET /projects`
/// devuelve un proyecto con icono por id, `POST /version_files` una versión (de
/// un proyecto distinto por SHA-1) y `POST /version_files/update` otra más nueva.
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
    // Núcleo nuevo, sin caché de iconos ni de peticiones: lo que ve quien abre
    // la pestaña por primera vez.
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
