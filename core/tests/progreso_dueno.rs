//! Two launches at once: each `Progress` of the preparation says which instance the
//! task belongs to (`owner`), so that an interface does not have to guess it from the
//! order in which they arrive.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use lcore::events::Event;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use serde_json::json;
use sha1::Digest;

const CLIENTE: &[u8] = b"cliente";
const SONIDO: &[u8] = b"OggS sonido";

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(data))
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

#[tokio::test]
async fn dos_lanzamientos_a_la_vez_llevan_cada_uno_su_dueno() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    // A version with everything already on disk: no network, but with progress anyway.
    let paths = core.paths();
    let hash = sha1_hex(SONIDO);
    write(
        &paths
            .assets_dir()
            .join("objects")
            .join(&hash[..2])
            .join(&hash),
        SONIDO,
    );
    let indice = serde_json::to_vec(&json!({
        "objects": { "a.ogg": { "hash": hash, "size": SONIDO.len() } }
    }))
    .unwrap();
    write(&paths.assets_dir().join("indexes/idx.json"), &indice);
    let version = json!({
        "id": "falsa",
        "mainClass": "net.minecraft.client.main.Main",
        "minecraftArguments": "--username ${auth_player_name}",
        "downloads": { "client": {
            "url": "http://sin-red.invalid/c.jar", "sha1": sha1_hex(CLIENTE), "size": CLIENTE.len(),
        } },
        "assetIndex": {
            "id": "idx", "url": "http://sin-red.invalid/idx.json",
            "sha1": sha1_hex(&indice), "size": indice.len(),
        },
        "libraries": []
    });
    write(
        &paths.versions_dir().join("falsa/falsa.json"),
        &serde_json::to_vec(&version).unwrap(),
    );
    write(&paths.versions_dir().join("falsa/falsa.jar"), CLIENTE);
    core.add_offline_account("Steve").await.unwrap();

    let mut ids = Vec::new();
    for nombre in ["Survival", "Skyblock"] {
        let id = core
            .create_instance(NewInstance {
                name: nombre.into(),
                game: GameVersion {
                    mc: "falsa".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap()
            .id;
        core.update_instance(&id, |i| i.java.path = Some("java-de-prueba".into()))
            .await
            .unwrap();
        ids.push(id);
    }

    let mut rx = core.subscribe();
    let opts = LaunchOptions::default();
    let (a, b) = tokio::join!(
        core.prepare_launch(&ids[0], &opts),
        core.prepare_launch(&ids[1], &opts),
    );
    a.unwrap();
    b.unwrap();

    // Task -> owner: each task with progress carries it and does not change owner.
    let mut duenos: BTreeMap<u64, Option<String>> = BTreeMap::new();
    while let Ok(ev) = rx.try_recv() {
        if let Event::Progress { task_id, owner, .. } = ev {
            let previo = duenos.insert(task_id, owner.clone());
            assert!(
                previo.is_none_or(|p| p == owner),
                "la tarea {task_id} cambió de dueño"
            );
        }
    }
    let mut vistos: Vec<String> = duenos
        .values()
        .map(|o| o.clone().expect("con dueño"))
        .collect();
    vistos.sort();
    let mut esperados = ids.clone();
    esperados.sort();
    assert_eq!(vistos, esperados, "una tarea por instancia: {duenos:?}");
}
