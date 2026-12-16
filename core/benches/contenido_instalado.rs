//! Pestaña Contenido de una instancia con 50 y 300 mods: lo que corre al
//! abrirla (iconos y búsqueda de versiones nuevas, que la interfaz lanza a la
//! vez) contra Modrinth simulado (wiremock), sin red. Un tercio de los jars no
//! está en `content.json` (se reconocen por SHA-1) y el resto sí (Modrinth).
//! `primera` = núcleo recién abierto y sin caché de iconos; `reapertura` = el
//! mismo núcleo con todo ya consultado una vez. `iconos_en_abrir_primera` mide
//! solo lo que tardan los iconos cuando se abre la pestaña (con `check_updates`
//! corriendo a la vez). `lista` mide solo `Content::list` (el escaneo del disco).
//!
//! Los jars (de 0,25 a 2,75 MB) se escriben en `$SHARD_BENCH_DIR` si existe
//! (en `/tmp` pueden no caber) o en el directorio temporal.

mod comun;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use lcore::content::{Content, ContentEndpoints, ContentFile, ContentIndex};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
        let (id, abierto) = rt.block_on(async {
            let core = comun::core_en(dir.path(), false).await;
            let ids = comun::crear_instancias(&core, 1).await;
            crear_mods(&core, &ids[0], n);
            (ids[0].clone(), contenido(dir.path(), &server.uri()).await)
        });
        let cache_iconos: PathBuf = dir.path().join("cache").join("content-icons.json");

        let mut group = c.benchmark_group("contenido_instalado");
        group.sample_size(10);
        // Núcleo nuevo y sin caché de iconos: se prepara fuera de la medición.
        let nuevo = || {
            let _ = std::fs::remove_file(&cache_iconos);
            rt.block_on(contenido(dir.path(), &server.uri()))
        };
        group.bench_function(BenchmarkId::new("iconos_primera", n), |b| {
            b.iter_batched(
                nuevo,
                |c| rt.block_on(c.icons(&id)).unwrap(),
                BatchSize::PerIteration,
            );
        });
        group.bench_function(BenchmarkId::new("updates_primera", n), |b| {
            b.iter_batched(
                nuevo,
                |c| rt.block_on(c.check_updates(&id)).unwrap(),
                BatchSize::PerIteration,
            );
        });
        group.bench_function(BenchmarkId::new("abrir_primera", n), |b| {
            b.iter_batched(
                nuevo,
                |c| rt.block_on(abrir(&c, &id)),
                BatchSize::PerIteration,
            );
        });
        // Lo que tarda `icons` dentro de `abrir_primera` (solo cuenta ese tiempo).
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

        // Reapertura: ya se abrió una vez (caché de iconos escrita).
        let _ = std::fs::remove_file(&cache_iconos);
        rt.block_on(abrir(&abierto, &id));
        assert!(cache_iconos.is_file(), "la primera apertura deja la caché");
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

criterion_group!(benches, contenido_instalado);
criterion_main!(benches);
