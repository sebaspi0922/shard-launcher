//! Helpers shared by the integration tests (`mod comun;`).
//!
//! Each file in `tests/` is its own crate and uses only part of this.
#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::paths::Paths;
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::test_runner::{Config, RngSeed};
use serde_json::{Value, json};
use sha1::Digest;

/// Fixed seed and no persistence: deterministic CI.
pub fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// SHA-1 in lowercase hexadecimal, as the Mojang manifests require.
pub fn sha1_hex(data: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(data))
}

/// Writes `content` to `path`, creating any missing folders.
pub fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
    let path = path.as_ref();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Opens a `Core` in `dir` with in-memory secrets.
pub async fn abrir(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Like [`abrir`], but without network.
pub async fn abrir_sin_red(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Like [`abrir_sin_red`], with an empty vanilla instance: returns its id too.
pub async fn abrir_con_instancia(dir: &Path) -> (Core, String) {
    let core = abrir_sin_red(dir).await;
    let id = core
        .create_instance(NewInstance {
            name: "Pruebas".into(),
            game: GameVersion {
                mc: "1.21".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap()
        .id;
    (core, id)
}

/// Version `falsa`, not installed: an empty assets index (`vacio`) already on disk and a
/// `falsa.json` whose client and index would be downloaded from `base`
/// (`{base}/cliente.jar` and `{base}/vacio.json`). `minecraft_arguments`, if
/// present, is written as is.
pub fn escribir_version_falsa(
    paths: &Paths,
    base: &str,
    cliente: &[u8],
    minecraft_arguments: Option<&str>,
) {
    let index = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    write(paths.assets_dir().join("indexes/vacio.json"), &index);
    let mut version = json!({
        "id": "falsa",
        "downloads": { "client": {
            "url": format!("{base}/cliente.jar"),
            "sha1": sha1_hex(cliente),
            "size": cliente.len()
        } },
        "assetIndex": { "id": "vacio", "url": format!("{base}/vacio.json"), "sha1": sha1_hex(&index), "size": index.len() },
        "libraries": []
    });
    if let Some(args) = minecraft_arguments {
        version["minecraftArguments"] = Value::from(args);
    }
    write(
        paths.versions_dir().join("falsa/falsa.json"),
        serde_json::to_vec(&version).unwrap(),
    );
}

/// For tests with `harness = false`, which lack the libtest harness: from `pruebas`,
/// the ones the arguments ask for (filters, `--exact`, `--skip`, `--ignored`).
/// With `--list` it names them and returns none.
pub fn pruebas_pedidas<'a>(args: &[String], pruebas: &[&'a str]) -> Vec<&'a str> {
    // libtest options that take their value in the next argument.
    const CON_VALOR: [&str; 6] = [
        "--test-threads",
        "--format",
        "--color",
        "--logfile",
        "--shuffle-seed",
        "-Z",
    ];
    let (mut listar, mut exacto, mut ignoradas) = (false, false, false);
    let (mut filtros, mut saltar) = (Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--list" => listar = true,
            "--exact" => exacto = true,
            "--ignored" => ignoradas = true,
            "--skip" => saltar.extend(it.next()),
            a if CON_VALOR.contains(&a) => {
                it.next();
            }
            a if a.starts_with('-') => {}
            filtro => filtros.push(filtro),
        }
    }
    let elegidas: Vec<&str> = pruebas
        .iter()
        .copied()
        .filter(|prueba| {
            let coincide = |f: &&str| {
                if exacto {
                    f == prueba
                } else {
                    prueba.contains(f)
                }
            };
            !ignoradas
                && (filtros.is_empty() || filtros.iter().any(coincide))
                && !saltar.iter().any(|f| prueba.contains(f.as_str()))
        })
        .collect();
    if listar {
        for prueba in elegidas {
            println!("{prueba}: test");
        }
        return Vec::new();
    }
    elegidas
}
