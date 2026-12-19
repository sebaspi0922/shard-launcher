//! Ayudas compartidas por los tests de integración (`mod comun;`).
//!
//! Cada archivo de `tests/` es su propio crate y solo usa parte de esto.
#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use lcore::paths::Paths;
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use serde_json::{Value, json};
use sha1::Digest;

/// SHA-1 en hexadecimal minúscula, como lo piden los manifiestos de Mojang.
pub fn sha1_hex(data: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(data))
}

/// Escribe `content` en `path`, creando las carpetas que falten.
pub fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
    let path = path.as_ref();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Abre un `Core` en `dir` con secretos en memoria.
pub async fn abrir(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Como [`abrir`], pero sin red.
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

/// Versión `falsa` sin instalar: un índice de assets vacío (`vacio`) ya en
/// disco y un `falsa.json` cuyo cliente y cuyo índice se bajarían de `base`
/// (`{base}/cliente.jar` y `{base}/vacio.json`). `minecraft_arguments`, si
/// hay, se escribe tal cual.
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

/// Para los tests con `harness = false`, que no tienen el arnés de libtest: de
/// `pruebas`, las que piden los argumentos (filtros, `--exact`, `--skip`, `--ignored`).
/// Con `--list` las nombra y no devuelve ninguna.
pub fn pruebas_pedidas<'a>(args: &[String], pruebas: &[&'a str]) -> Vec<&'a str> {
    // Opciones de libtest que llevan su valor en el argumento siguiente.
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
