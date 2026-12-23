//! Launching without a JVM: what `shard launch <instancia> --print` does (resolve the
//! version, check libraries and assets on disk, choose Java and build the command line),
//! all with no network.
//!
//! The version JSONs are the real ones from `tests/fixtures` (Mojang 1.20.1: 88 libraries;
//! Fabric profile). The files they declare are created in a tempdir with their size
//! (sparse, no content: with `Verify::Size`, the normal mode, only the size counts). The
//! assets are 3,000 objects with a real hash. The HTTP cache holds a manifest of ~850
//! versions, like Mojang's.
//!
//! `cuenta_offline` and `cuenta_msa_llavero` also measure what the account costs before
//! the game opens: `accounts.json` (with fsync) and the keychain. In /tmp (tmpfs on many
//! machines) fsync costs nothing: with `SHARD_BENCH_DIR` pointing to a folder on a real
//! disk, the whole bench is set up there.

mod comun;

use std::fs::{self, File};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use criterion::{Criterion, criterion_group, criterion_main};
use lcore::auth::{Account, AccountKind};
use lcore::download::{DownloadTask, Verify, download_all};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::meta::library::Library;
use lcore::meta::rules::{Features, Platform};
use lcore::meta::{MANIFEST_URL, VersionInfo};
use lcore::net::Http;
use lcore::secrets::{MemoryStore, SecretStore};
use lcore::{Core, Options};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use sha2::Sha256;

const MC: &str = "1.20.1";
const VANILLA_JSON: &str = include_str!("../tests/fixtures/mojang/1.20.1.json");
const FABRIC_JSON: &str = include_str!("../tests/fixtures/fabric/fabric-loader-0.19.3-1.20.1.json");
const FABRIC: &str = "0.19.3";
const ASSETS: usize = 3000;
const CUENTA_MSA: &str = "11111111222233334444555555555555";
/// How long a call to the system keychain takes (D-Bus, Credential Manager).
const LLAVERO_MS: u64 = 10;

/// Temporary folder in `SHARD_BENCH_DIR` (real disk) or, without it, in /tmp.
fn tempdir() -> tempfile::TempDir {
    match std::env::var_os("SHARD_BENCH_DIR") {
        Some(base) => {
            fs::create_dir_all(&base).unwrap();
            tempfile::tempdir_in(base).unwrap()
        }
        None => tempfile::tempdir().unwrap(),
    }
}

/// Keychain that takes `LLAVERO_MS` per call, like a real one.
#[derive(Debug, Default)]
struct LlaveroLento(MemoryStore);

impl LlaveroLento {
    fn espera() {
        std::thread::sleep(std::time::Duration::from_millis(LLAVERO_MS));
    }
}

impl SecretStore for LlaveroLento {
    fn get(&self, service: &str, user: &str) -> lcore::Result<Option<String>> {
        Self::espera();
        self.0.get(service, user)
    }
    fn set(&self, service: &str, user: &str, secret: &str) -> lcore::Result<()> {
        Self::espera();
        self.0.set(service, user, secret)
    }
    fn delete(&self, service: &str, user: &str) -> lcore::Result<()> {
        Self::espera();
        self.0.delete(service, user)
    }
}

fn ahora_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// SISU session with a valid token and profile: launching needs no network.
async fn sesion_msa() -> String {
    use minecraft_auth::java::JavaAuthManager;
    use minecraft_auth::msa::MsaToken;
    let manager = JavaAuthManager::builder(reqwest::Client::new()).login_msa_token(MsaToken {
        expire_time_ms: ahora_ms() + 3_600_000,
        access_token: "MSA_ACCESS_DE_BENCH".into(),
        refresh_token: Some("MSA_REFRESH_DE_BENCH".into()),
    });
    let mut json = manager.to_json().await.unwrap();
    json["minecraft_token"] = json!({
        "expire_time_ms": ahora_ms() + 3_600_000,
        "token_type": "Bearer",
        "access_token": "MC_TOKEN_DE_BENCH",
    });
    json["minecraft_profile"] = json!({
        "id": uuid::Uuid::parse_str(CUENTA_MSA).unwrap(),
        "name": "Jugador",
    });
    json.to_string()
}

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(Sha1::digest(data))
}

/// File of `size` bytes with no content (sparse).
fn crear_vacio(path: &Path, size: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap().set_len(size).unwrap();
}

/// Creates in `libraries/` what the libraries declare for this platform.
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

/// Asset index with `ASSETS` real objects; returns its content.
fn crear_assets(core: &Core) -> Vec<u8> {
    let root = core.paths().assets_dir();
    let mut objetos = serde_json::Map::new();
    for i in 0..ASSETS {
        let datos = vec![(i % 251) as u8; 16 + i % 97];
        let hash = sha1_hex(&[&datos[..], &i.to_le_bytes()].concat());
        let dest = root.join("objects").join(&hash[..2]).join(&hash);
        // The declared size is the file's; the content does not matter.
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

/// Manifest of ~850 versions in the HTTP cache (format of `net.rs`:
/// `sha256(url)[..32].json` with the body as text), with `MC` inside.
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
            .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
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

/// Everything needed to launch `vanilla`, `fabric` and `vanilla-auto` with no network.
fn preparar(rt: &tokio::runtime::Runtime, java: &Path) -> Juego {
    let dir = tempdir();
    let llavero = Arc::new(LlaveroLento::default());
    let core = rt.block_on(async {
        Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(llavero.clone()),
            offline: true,
            ..Options::default()
        })
        .await
        .expect("abrir el núcleo")
    });
    rt.block_on(core.add_offline_account("Bench")).unwrap();
    // A Microsoft account with its session in the keychain, besides the offline one.
    llavero
        .0
        .set("shard.sisu", CUENTA_MSA, &rt.block_on(sesion_msa()))
        .unwrap();
    let mut cuentas = rt.block_on(core.accounts()).unwrap();
    cuentas.accounts.push(Account {
        id: CUENTA_MSA.into(),
        name: "Jugador".into(),
        kind: AccountKind::Msa,
        skin_url: None,
        added_at: 1,
        last_used: None,
        extra: Default::default(),
    });
    fs::write(
        core.paths().accounts_file(),
        serde_json::to_vec_pretty(&cuentas).unwrap(),
    )
    .unwrap();

    // Mojang version with the asset index and the client that we create.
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

    // Java: the managed one (detected by 17) and one chosen by hand.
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
                    extra: Default::default(),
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
    let fuera = tempdir();
    let java = fuera.path().join("jdk").join("bin").join("java");
    let juego = preparar(&rt, &java);
    let opts = LaunchOptions::default();

    let mut group = c.benchmark_group("lanzamiento");
    // We must stay within the sample: these are the ms the user waits between «Jugar» (Play)
    // and the JVM starting.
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
    // The account weighs in before the game opens: accounts.json and the keychain.
    for (nombre, cuenta) in [
        ("cuenta_offline", None),
        ("cuenta_msa_llavero", Some(CUENTA_MSA.to_owned())),
    ] {
        let opts = LaunchOptions {
            account: cuenta,
            ..LaunchOptions::default()
        };
        group.bench_function(nombre, |b| {
            b.iter(|| {
                let (_, cmd) = rt
                    .block_on(juego.core.prepare_launch("vanilla", &opts))
                    .unwrap();
                assert!(cmd.args.iter().any(|a| a == "-cp"), "sin classpath");
                cmd
            });
        });
    }
    group.finish();
}

/// What the launch does with the ~4,000 assets when everything is already on disk:
/// `download_all` with `Verify::Size` and nothing to download. It measures only that step
/// (no Java and no JSON) and counts the progress notices it emits.
fn todo_valido(c: &mut Criterion) {
    const N: usize = 4000;
    let rt = comun::runtime();
    let dir = tempdir();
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
