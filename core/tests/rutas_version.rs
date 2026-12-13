//! Un JSON de versión ajeno (perfil `Custom` importado de `.minecraft`) no
//! puede sacar rutas de la carpeta de datos: ni su `id` ni `assetIndex.id`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lcore::download::Verify;
use lcore::install::Installed;
use lcore::paths::single_segment;
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use serde_json::json;

const URL: &str = "http://sin-red.invalid/x";
const CLIENTE: &[u8] = b"jar del cliente";
const SONIDO: &[u8] = b"OggS sonido";
/// Se sustituye por una carpeta hermana de los datos, para probar rutas absolutas.
const FUERA: &str = "{FUERA}";

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(<sha1::Sha1 as sha1::Digest>::digest(data))
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

/// Todo lo que hay en `dir` salvo la carpeta de datos.
fn fuera_de_datos(dir: &Path, datos: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let mut pendientes = vec![dir.to_path_buf()];
    while let Some(d) = pendientes.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p == datos {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                pendientes.push(p.clone());
            }
            out.insert(p);
        }
    }
    out
}

struct Resultado {
    instalada: lcore::Result<Installed>,
    datos: PathBuf,
    antes: BTreeSet<PathBuf>,
    despues: BTreeSet<PathBuf>,
}

/// Instala sin red un perfil `hijo` (con ese `id` y ese `assetIndex.id`, tal
/// como estarían en el `.json` copiado de un `.minecraft`) sobre una base.
fn instalar(id: &str, asset_id: &str) -> Resultado {
    let dir = tempfile::tempdir().unwrap();
    let datos = dir.path().join("x").join("datos");
    let fuera = dir.path().join("fuera");
    let id = id.replace(FUERA, &fuera.display().to_string());
    let asset_id = asset_id.replace(FUERA, &fuera.display().to_string());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(datos.clone()),
            offline: true,
            secrets: Some(Arc::new(MemoryStore::default())),
            ..Options::default()
        }))
        .unwrap();
    let paths = core.paths();

    // Base: cliente, una librería y un índice de assets `virtual`.
    let hash = sha1_hex(SONIDO);
    write(&paths.versions_dir().join("1.0-base/1.0-base.jar"), CLIENTE);
    write(&paths.libraries_dir().join("org/t/a/1/a-1.jar"), b"aaa");
    write(
        &paths
            .assets_dir()
            .join("objects")
            .join(&hash[..2])
            .join(&hash),
        SONIDO,
    );
    let indice = serde_json::to_vec(&json!({
        "virtual": true,
        "objects": { "sound/a.ogg": { "hash": hash, "size": SONIDO.len() } }
    }))
    .unwrap();
    let ref_indice =
        json!({ "id": asset_id, "url": URL, "sha1": sha1_hex(&indice), "size": indice.len() });
    let indice_ruta = paths
        .assets_dir()
        .join("indexes")
        .join(format!("{asset_id}.json"));
    // El índice ya está donde lo buscaría el instalador (así no hace falta red),
    // salvo que esa ruta caiga fuera del tempdir del test.
    if indice_ruta.starts_with(dir.path()) {
        write(&indice_ruta, &indice);
    }
    let base = json!({
        "id": "1.0-base",
        "downloads": { "client": { "url": URL, "sha1": sha1_hex(CLIENTE), "size": CLIENTE.len() } },
        "assetIndex": ref_indice,
        "libraries": [
            { "name": "org.t:a:1", "downloads": { "artifact": { "path": "org/t/a/1/a-1.jar", "url": URL, "size": 3 } } }
        ]
    });
    write(
        &paths.versions_dir().join("1.0-base/1.0-base.json"),
        &serde_json::to_vec(&base).unwrap(),
    );
    // El perfil importado se copia tal cual a `versions/hijo/`, sin pasar por
    // `save_version_json`.
    let hijo = json!({ "id": id, "inheritsFrom": "1.0-base" });
    write(
        &paths.versions_dir().join("hijo/hijo.json"),
        &serde_json::to_vec(&hijo).unwrap(),
    );

    let antes = fuera_de_datos(dir.path(), &datos);
    let instalada = rt.block_on(core.install_version("hijo", Verify::Size));
    let despues = fuera_de_datos(dir.path(), &datos);
    Resultado {
        instalada,
        datos,
        antes,
        despues,
    }
}

fn comprobar(id: &str, asset_id: &str, r: &Resultado) -> Result<(), TestCaseError> {
    let (id_ok, asset_ok) = (
        single_segment(&id.replace(FUERA, "/f")).is_ok(),
        single_segment(&asset_id.replace(FUERA, "/f")).is_ok(),
    );
    let nuevos: Vec<_> = r.despues.difference(&r.antes).collect();
    prop_assert!(nuevos.is_empty(), "se creó fuera de los datos: {nuevos:?}");
    prop_assert_eq!(&r.antes, &r.despues, "se borró algo fuera de los datos");
    match &r.instalada {
        Ok(i) => {
            prop_assert!(
                id_ok && asset_ok,
                "aceptó id {id:?} / assetIndex {asset_id:?}"
            );
            let rutas = [
                &i.client_jar,
                &i.natives_dir,
                &i.assets.root,
                &i.assets.game_assets,
            ]
            .into_iter()
            .chain(i.classpath.iter());
            for p in rutas {
                prop_assert!(p.starts_with(&r.datos), "{p:?} fuera de {:?}", r.datos);
                prop_assert!(
                    !p.components()
                        .any(|c| matches!(c, std::path::Component::ParentDir)),
                    "{p:?} con .."
                );
            }
        }
        Err(e) => {
            // Un id bueno no puede fallar por culpa de este chequeo.
            if id_ok && asset_ok {
                prop_assert!(false, "id y assetIndex válidos rechazados: {e:?}");
            }
        }
    }
    // Un id que no es un segmento nunca se acepta.
    if !(id_ok && asset_ok) {
        prop_assert!(
            r.instalada.is_err(),
            "aceptó id {id:?} / assetIndex {asset_id:?}"
        );
    }
    Ok(())
}

fn nombre_malo() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("..".to_owned()),
        Just(".".to_owned()),
        Just(String::new()),
        Just(FUERA.to_owned()),
        Just(format!("{FUERA}/x")),
        Just("C:\\fuera\\x".to_owned()),
        Just("..\\fuera\\x".to_owned()),
        Just("a/b".to_owned()),
        (1usize..6, "[a-z]{1,6}").prop_map(|(n, x)| format!("{}{x}", "../".repeat(n))),
        "[a-z]{1,3}/\\.\\./\\.\\./[a-z]{1,6}",
        // Cualquier cosa sin barra inicial (una absoluta real solo sale de FUERA).
        "[a-z./\\\\]{0,10}".prop_filter("sin ruta absoluta", |s| !s.starts_with('/')),
    ]
}

fn nombre_bueno() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9][a-zA-Z0-9_.+-]{0,11}"
}

fn nombre() -> impl Strategy<Value = String> {
    prop_oneof![nombre_bueno(), nombre_bueno(), nombre_malo()]
}

proptest! {
    #![proptest_config(config(48))]

    /// Ni el `id` del JSON ni `assetIndex.id` escriben o borran fuera de los
    /// datos; los válidos se instalan igual que siempre.
    #[test]
    fn id_y_asset_index_no_salen_de_los_datos(id in nombre(), asset_id in nombre()) {
        let r = instalar(&id, &asset_id);
        comprobar(&id, &asset_id, &r)?;
    }
}

/// El contraejemplo de la ficha: `id` con `..` en un perfil `Custom` importado.
#[test]
fn id_con_punto_punto_se_rechaza() {
    let r = instalar("../../../fuera/x", "legacy");
    comprobar("../../../fuera/x", "legacy", &r).unwrap();
    assert!(r.instalada.is_err());
}

/// Lo mismo con `assetIndex.id`, que decide dónde se descarga el índice y
/// dónde se copian los assets `virtual`.
#[test]
fn asset_index_con_punto_punto_se_rechaza() {
    let r = instalar("hijo", "../../../fuera/idx");
    comprobar("hijo", "../../../fuera/idx", &r).unwrap();
    assert!(r.instalada.is_err());
}
