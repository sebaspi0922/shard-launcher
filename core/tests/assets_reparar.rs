//! Reparar los assets también arregla las copias en `assets/virtual/<id>` y en
//! `<gameDir>/resources` (índices antiguos), no solo `assets/objects`.

use std::path::Path;
use std::sync::Arc;

use lcore::download::Verify;
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use serde_json::json;
use sha1::Digest;

const CLIENTE: &[u8] = b"cliente";
const SONIDO: &[u8] = b"sonido bueno";
const URL: &str = "https://example.invalid/x";

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(data))
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

/// Versión sin red con un índice `virtual` + `map_to_resources` de un solo
/// objeto, ya bien descargado en `assets/objects` (como tras reparar).
async fn preparar(dir: &Path) -> Core {
    let core = Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    let paths = core.paths();
    write(&paths.versions_dir().join("viejo/viejo.jar"), CLIENTE);
    let hash = sha1_hex(SONIDO);
    write(&paths.assets_dir().join("objects").join(&hash[..2]).join(&hash), SONIDO);
    let index = serde_json::to_vec(&json!({
        "virtual": true,
        "map_to_resources": true,
        "objects": { "sound/a.ogg": { "hash": hash, "size": SONIDO.len() } }
    }))
    .unwrap();
    write(&paths.assets_dir().join("indexes/legacy.json"), &index);
    let version = json!({
        "id": "viejo",
        "downloads": { "client": { "url": URL, "sha1": sha1_hex(CLIENTE), "size": CLIENTE.len() } },
        "assetIndex": { "id": "legacy", "url": URL, "sha1": sha1_hex(&index), "size": index.len() },
        "libraries": []
    });
    write(&paths.versions_dir().join("viejo/viejo.json"), &serde_json::to_vec(&version).unwrap());
    core
}

/// Las copias se hicieron con el objeto corrupto (mismo tamaño); después el
/// objeto se volvió a bajar. Reparar (`Verify::Full`) tiene que rehacerlas.
#[tokio::test]
async fn reparar_rehace_copias_corruptas_del_mismo_tamano() {
    let dir = tempfile::tempdir().unwrap();
    let core = preparar(dir.path()).await;
    let virtual_copy = core.paths().assets_dir().join("virtual/legacy/sound/a.ogg");
    let game = dir.path().join("juego");
    let resources_copy = game.join("resources/sound/a.ogg");
    let corrupto = b"sonido MALO!";
    assert_eq!(corrupto.len(), SONIDO.len());
    write(&virtual_copy, corrupto);
    write(&resources_copy, corrupto);

    let installed = core.install_version("viejo", Verify::Full).await.unwrap();
    core.map_assets_to_resources_with(&installed.assets, &game, Verify::Full)
        .await
        .unwrap();

    assert_eq!(std::fs::read(&virtual_copy).unwrap(), SONIDO);
    assert_eq!(std::fs::read(&resources_copy).unwrap(), SONIDO);
}

/// En un arranque normal (`Verify::Size`) no se calcula ningún hash. La copia
/// de `assets/virtual`, que es del launcher, se rehace si tiene otro tamaño
/// (p. ej. cortada); la de `<gameDir>/resources` se deja como está, porque ahí
/// se cambiaban sonidos a mano antes de la 1.6 y solo reparar la sobrescribe.
#[tokio::test]
async fn arranque_normal_rehace_virtual_y_respeta_resources() {
    let dir = tempfile::tempdir().unwrap();
    let core = preparar(dir.path()).await;
    let virtual_copy = core.paths().assets_dir().join("virtual/legacy/sound/a.ogg");
    let game = dir.path().join("juego");
    let resources_copy = game.join("resources/sound/a.ogg");
    write(&virtual_copy, b"cortado");
    write(&resources_copy, b"mi sonido de mod");

    let installed = core.install_version("viejo", Verify::Size).await.unwrap();
    core.map_assets_to_resources(&installed.assets, &game).await.unwrap();

    assert_eq!(std::fs::read(&virtual_copy).unwrap(), SONIDO);
    assert_eq!(std::fs::read(&resources_copy).unwrap(), b"mi sonido de mod");

    // Lo que falta en `resources` sí se copia.
    std::fs::remove_file(&resources_copy).unwrap();
    core.map_assets_to_resources(&installed.assets, &game).await.unwrap();
    assert_eq!(std::fs::read(&resources_copy).unwrap(), SONIDO);
}
