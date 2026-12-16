//! Lanzar sin JVM: lo que hace `shard launch <instancia> --print` (resolver
//! la versión, comprobar librerías y assets en disco, elegir Java y armar la
//! línea de órdenes), todo sin red.
//!
//! Los JSON de versión son los reales de `tests/fixtures` (Mojang 1.20.1: 88
//! librerías; perfil de Fabric). Los archivos que declaran se crean en un
//! tempdir con su tamaño (dispersos, sin contenido: con `Verify::Size`, el
//! modo normal, solo cuenta el tamaño). Los assets son 3 000 objetos con
//! hash real. La caché HTTP lleva un manifiesto de ~850 versiones, como el
//! de Mojang.

mod comun;

use std::fs::{self, File};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use criterion::{Criterion, criterion_group, criterion_main};
use lcore::Core;
use lcore::download::{DownloadTask, Verify, download_all};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::meta::library::Library;
use lcore::meta::rules::{Features, Platform};
use lcore::meta::{MANIFEST_URL, VersionInfo};
use lcore::net::Http;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use sha2::Sha256;

const MC: &str = "1.20.1";
const VANILLA_JSON: &str = include_str!("../tests/fixtures/mojang/1.20.1.json");
const FABRIC_JSON: &str = include_str!("../tests/fixtures/fabric/fabric-loader-0.19.3-1.20.1.json");
const FABRIC: &str = "0.19.3";
const ASSETS: usize = 3000;

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(Sha1::digest(data))
}

/// Archivo de `size` bytes sin contenido (disperso).
fn crear_vacio(path: &Path, size: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap().set_len(size).unwrap();
}

/// Crea en `libraries/` lo que declaran las librerías para esta plataforma.
fn crear_librerias(core: &Core, libs: &[Library]) {
    let platform = Platform::current();
    for lib in libs {
        for r in lib.resolve(&platform, &Features::new()) {
            crear_vacio(
                &core.paths().libraries_dir().join(&r.path),
                r.size.unwrap_or(1024),
            );
        }
    }
}

/// Índice de assets con `ASSETS` objetos reales; devuelve su contenido.
fn crear_assets(core: &Core) -> Vec<u8> {
    let root = core.paths().assets_dir();
    let mut objetos = serde_json::Map::new();
    for i in 0..ASSETS {
        let datos = vec![(i % 251) as u8; 16 + i % 97];
        let hash = sha1_hex(&[&datos[..], &i.to_le_bytes()].concat());
        let dest = root.join("objects").join(&hash[..2]).join(&hash);
        // El tamaño declarado es el del archivo; el contenido da igual.
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, &datos).unwrap();
        objetos.insert(
            format!("minecraft/sounds/bench/{i}.ogg"),
            json!({ "hash": hash, "size": datos.len() }),
        );
    }
    let indice = serde_json::to_vec(&json!({ "objects": objetos })).unwrap();
    fs::create_dir_all(root.join("indexes")).unwrap();
    fs::write(root.join("indexes").join("5.json"), &indice).unwrap();
    indice
}

/// Manifiesto de ~850 versiones en la caché HTTP (formato de `net.rs`:
/// `sha256(url)[..32].json` con el cuerpo como texto), con `MC` dentro.
fn sembrar_manifiesto(core: &Core, sha1_mc: &str) {
    let mut versiones: Vec<Value> = (0..850)
        .map(|i| {
            json!({
                "id": format!("1.{}.{}", 8 + i / 40, i % 40),
                "type": "release",
                "url": format!("https://piston-meta.mojang.com/v1/packages/{i:040x}/x.json"),
                "time": "2024-01-02T03:04:05+00:00",
                "releaseTime": "2024-01-02T03:04:05+00:00",
                "sha1": format!("{i:040x}"),
                "complianceLevel": 1,
            })
        })
        .collect();
    versiones.push(json!({
        "id": MC, "type": "release",
        "url": "https://piston-meta.mojang.com/v1/packages/x/1.20.1.json",
        "time": "2023-09-12T00:00:00+00:00", "releaseTime": "2023-06-12T00:00:00+00:00",
        "sha1": sha1_mc, "complianceLevel": 1,
    }));
    let cuerpo = json!({ "latest": { "release": MC, "snapshot": MC }, "versions": versiones });
    let entrada = json!({
        "url": MANIFEST_URL, "etag": null, "last_modified": null,
        "fetched_at": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
        "body": cuerpo.to_string(),
    });
    let nombre = hex::encode(Sha256::digest(MANIFEST_URL.as_bytes()));
    let cache = core.paths().http_cache_dir();
    fs::create_dir_all(&cache).unwrap();
    fs::write(
        cache.join(format!("{}.json", &nombre[..32])),
        entrada.to_string(),
    )
    .unwrap();
}

struct Juego {
    _dir: tempfile::TempDir,
    core: Core,
}

/// Todo lo necesario para lanzar `vanilla`, `fabric` y `vanilla-auto` sin red.
fn preparar(rt: &tokio::runtime::Runtime, java: &Path) -> Juego {
    let dir = tempfile::tempdir().unwrap();
    let core = rt.block_on(comun::core_en(dir.path(), true));
    rt.block_on(core.add_offline_account("Bench")).unwrap();

    // Versión de Mojang con el índice de assets y el cliente que creamos.
    let indice = crear_assets(&core);
    let mut v: Value = serde_json::from_str(VANILLA_JSON).unwrap();
    v["assetIndex"]["sha1"] = json!(sha1_hex(&indice));
    v["assetIndex"]["size"] = json!(indice.len());
    let cliente = v["downloads"]["client"]["size"].as_u64().unwrap();
    let bytes = serde_json::to_vec(&v).unwrap();
    let info = rt.block_on(core.save_version_json(&bytes)).unwrap();
    crear_vacio(
        &core
            .paths()
            .versions_dir()
            .join(MC)
            .join(format!("{MC}.jar")),
        cliente,
    );
    crear_librerias(&core, &info.libraries);

    // Perfil de Fabric.
    let perfil: VersionInfo = rt
        .block_on(core.save_version_json(FABRIC_JSON.as_bytes()))
        .unwrap();
    crear_librerias(&core, &perfil.libraries);
    sembrar_manifiesto(&core, &sha1_hex(&bytes));

    // Java: la gestionada (la detecta por 17) y una elegida a mano.
    let gestionada = core.paths().java_dir().join("17").join("bin").join("java");
    comun::java_falsa(&gestionada, "17.0.9").expect("java falsa");
    comun::java_falsa(java, "17.0.9").expect("java falsa");

    let crear = |nombre: &str, loader, version: Option<&str>, con_java: bool| {
        let mut i = rt
            .block_on(core.create_instance(NewInstance {
                name: nombre.into(),
                game: GameVersion {
                    mc: MC.into(),
                    loader,
                    loader_version: version.map(str::to_owned),
                },
            }))
            .unwrap();
        if con_java {
            i.java.path = Some(java.to_path_buf());
        }
        rt.block_on(core.save_instance(&i)).unwrap();
    };
    crear("vanilla", LoaderKind::Vanilla, None, true);
    crear("fabric", LoaderKind::Fabric, Some(FABRIC), true);
    crear("vanilla-auto", LoaderKind::Vanilla, None, false);
    Juego { _dir: dir, core }
}

fn lanzamiento(c: &mut Criterion) {
    if !cfg!(unix) {
        eprintln!("lanzamiento: la Java falsa es un script de Unix; se omite");
        return;
    }
    let rt = comun::runtime();
    let fuera = tempfile::tempdir().unwrap();
    let java = fuera.path().join("jdk").join("bin").join("java");
    let juego = preparar(&rt, &java);
    let opts = LaunchOptions::default();

    let mut group = c.benchmark_group("lanzamiento");
    // Hay que seguir dentro de la muestra: son los ms que el usuario espera
    // entre «Jugar» y que arranque la JVM.
    group.sample_size(30);
    for (nombre, id) in [
        ("vanilla", "vanilla"),
        ("fabric", "fabric"),
        ("java_automatica", "vanilla-auto"),
    ] {
        group.bench_function(nombre, |b| {
            b.iter(|| {
                let (_, cmd) = rt.block_on(juego.core.prepare_launch(id, &opts)).unwrap();
                assert!(cmd.args.iter().any(|a| a == "-cp"), "sin classpath");
                cmd
            });
        });
    }
    group.finish();
}

/// Lo que hace el lanzamiento con los ~4 000 assets cuando ya está todo en
/// disco: `download_all` con `Verify::Size` y nada que bajar. Mide solo ese
/// paso (sin Java ni JSON) y cuenta los avisos de progreso que emite.
fn todo_valido(c: &mut Criterion) {
    const N: usize = 4000;
    let rt = comun::runtime();
    let dir = tempfile::tempdir().unwrap();
    let http = Http::new(dir.path().join("cache"), true);
    let tareas: Vec<DownloadTask> = (0..N)
        .map(|i| {
            let hash = sha1_hex(&i.to_le_bytes());
            let dest = dir.path().join("objects").join(&hash[..2]).join(&hash);
            let size = 16 + (i % 97) as u64;
            crear_vacio(&dest, size);
            DownloadTask {
                url: format!(
                    "https://resources.download.minecraft.net/{}/{hash}",
                    &hash[..2]
                ),
                dest,
                sha1: Some(hash),
                size: Some(size),
            }
        })
        .collect();

    let mut group = c.benchmark_group("assets_en_disco");
    group.sample_size(30);
    group.bench_function("download_all_todo_valido", |b| {
        b.iter(|| {
            let avisos = std::sync::Arc::new(AtomicU64::new(0));
            let cuenta = avisos.clone();
            let bajados = rt
                .block_on(download_all(
                    &http,
                    tareas.clone(),
                    8,
                    Verify::Size,
                    move |_, _| {
                        cuenta.fetch_add(1, Ordering::Relaxed);
                    },
                ))
                .unwrap();
            assert_eq!(bajados, 0);
            avisos.load(Ordering::Relaxed)
        });
    });
    group.finish();
}

criterion_group!(benches, lanzamiento, todo_valido);
criterion_main!(benches);
