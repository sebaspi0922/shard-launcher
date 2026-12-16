//! «Deshacer» del doctor solo devuelve lo que el doctor puede cambiar: `mods/`,
//! `config/`, `options.txt`, `servers.dat`, `optionsof.txt`, `optionsshaders.txt`,
//! `instance.json` y `content.json`. El resto de `game/` (mundos, capturas,
//! packs…) se queda como esté, aunque el backup lo traiga.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use lcore::backup::BackupRequest;
use lcore::doctor::FixAction;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

type Arbol = BTreeMap<String, Vec<u8>>;

/// Rutas posibles dentro de `game/`: lo que se devuelve, lo que no, y nombres
/// que solo se parecen a lo que se devuelve.
const RUTAS: [&str; 18] = [
    "options.txt",
    "mods/a.jar",
    "mods/sub/b.jar.disabled",
    "config/a/b.toml",
    "config/c.json",
    "saves/m/level.dat",
    "saves/m/region/r.0.0.mca",
    "saves/n/level.dat",
    "screenshots/s.png",
    "resourcepacks/p.zip",
    "servers.dat",
    "options.txt.bak",
    "mods-extra/x.txt",
    "config.old/y.txt",
    "optionsof.txt",
    "optionsshaders.txt",
    "servers.dat.bak",
    "shaderpacks/s.zip",
];

/// ¿Es de lo que «Deshacer» devuelve?
fn se_devuelve(ruta: &str) -> bool {
    [
        "options.txt",
        "servers.dat",
        "optionsof.txt",
        "optionsshaders.txt",
    ]
    .contains(&ruta)
        || ruta.starts_with("mods/")
        || ruta.starts_with("config/")
}

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Un jar de Fabric con solo su `fabric.mod.json`.
fn jar(id: &str, version: &str) -> Vec<u8> {
    let meta = serde_json::json!({
        "schemaVersion": 1, "id": id, "version": version, "depends": {}
    });
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(meta.to_string().as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

async fn abrir(dir: &Path) -> (Core, String) {
    let core = Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    let id = core
        .create_instance(NewInstance {
            name: "Pruebas".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: None,
            },
        })
        .await
        .unwrap()
        .id;
    (core, id)
}

fn escribir(ruta: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(ruta.parent().unwrap()).unwrap();
    std::fs::write(ruta, bytes).unwrap();
}

/// Deja `game/` exactamente con ese árbol.
fn poner(game: &Path, arbol: &Arbol) {
    let _ = std::fs::remove_dir_all(game);
    std::fs::create_dir_all(game).unwrap();
    for (ruta, bytes) in arbol {
        escribir(&game.join(ruta), bytes);
    }
}

fn leer(game: &Path) -> Arbol {
    RUTAS
        .iter()
        .filter_map(|r| {
            std::fs::read(game.join(r))
                .ok()
                .map(|b| ((*r).to_owned(), b))
        })
        .collect()
}

/// Anota `backup` como el de «Deshacer», como lo deja «Identificar y arreglar».
fn anotar_undo(core: &Core, id: &str, backup: &str) {
    let info = serde_json::json!({ "backup_id": backup, "created_at": 0, "applied": [] });
    let f = core.instance_dir(id).unwrap().join("doctor-undo.json");
    std::fs::write(f, info.to_string()).unwrap();
}

/// Arregla con el doctor (desactiva el mod duplicado), juega (cambia un mundo
/// y otras cosas) y pulsa «Deshacer».
#[tokio::test]
async fn deshacer_devuelve_los_arreglos_y_no_toca_los_mundos() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    let mods = game.join("mods");
    escribir(&mods.join("lithium-0.15.jar"), &jar("lithium", "0.15.0"));
    escribir(&mods.join("lithium-0.16.jar"), &jar("lithium", "0.16.0"));
    escribir(&game.join("config/a.toml"), b"antes");
    escribir(&game.join("options.txt"), b"fov:70");
    escribir(&game.join("saves/m/level.dat"), b"mundo-v1");
    escribir(&game.join("screenshots/s.png"), b"captura-v1");
    let content = core.instance_dir(&id).unwrap().join("content.json");
    escribir(&content, b"content-v1");

    let plan = core.identify_and_fix(&id, false).await.unwrap();
    assert!(plan.backup.is_some(), "el arreglo no hizo backup");
    assert!(plan.results.iter().all(|r| r.ok), "{:?}", plan.results);
    assert!(mods.join("lithium-0.15.jar.disabled").exists());

    // Se juega: el mundo cambia, hay mundos y capturas nuevos, y también se
    // toca la configuración.
    escribir(&game.join("saves/m/level.dat"), b"mundo-v2");
    escribir(&game.join("saves/nuevo/level.dat"), b"mundo-nuevo");
    escribir(&game.join("screenshots/s.png"), b"captura-v2");
    escribir(&game.join("screenshots/t.png"), b"captura-nueva");
    escribir(&game.join("config/a.toml"), b"despues");
    escribir(&game.join("options.txt"), b"fov:90");
    escribir(&content, b"content-v2");

    core.undo_doctor_fix(&id).await.unwrap();

    // Lo del arreglo vuelve a como estaba antes de arreglar.
    assert!(mods.join("lithium-0.15.jar").exists());
    assert!(!mods.join("lithium-0.15.jar.disabled").exists());
    assert_eq!(std::fs::read(game.join("config/a.toml")).unwrap(), b"antes");
    assert_eq!(std::fs::read(game.join("options.txt")).unwrap(), b"fov:70");
    assert_eq!(std::fs::read(&content).unwrap(), b"content-v1");
    // Lo jugado se queda.
    let q = |r: &str| std::fs::read(game.join(r)).unwrap();
    assert_eq!(q("saves/m/level.dat"), b"mundo-v2");
    assert_eq!(q("saves/nuevo/level.dat"), b"mundo-nuevo");
    assert_eq!(q("screenshots/s.png"), b"captura-v2");
    assert_eq!(q("screenshots/t.png"), b"captura-nueva");
}

/// Los arreglos del doctor que tocan archivos de la raíz de `game/` (borrar
/// `servers.dat` y `optionsof.txt`, cambiar el shader de OptiFine) también se
/// deshacen, y lo jugado después (un mundo) se queda.
#[tokio::test]
async fn deshacer_devuelve_los_archivos_de_la_raiz_que_el_doctor_toca() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    escribir(&game.join("servers.dat"), b"servidores");
    escribir(&game.join("optionsof.txt"), b"ofOption:1");
    escribir(&game.join("optionsshaders.txt"), b"shaderPack=A.zip\n");
    escribir(&game.join("shaderpacks/B.zip"), b"zip");
    escribir(&game.join("saves/m/level.dat"), b"mundo-v1");
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();

    let mut hecho = Some(backup.clone());
    for fix in [
        FixAction::DeleteInstanceFile {
            relative_path: "servers.dat".into(),
        },
        FixAction::DeleteInstanceFile {
            relative_path: "optionsof.txt".into(),
        },
        FixAction::SetShaderPack {
            file: "B.zip".into(),
        },
    ] {
        core.apply_fix_with_backup(&id, &fix, &mut hecho)
            .await
            .unwrap();
    }
    assert!(!game.join("servers.dat").exists());
    assert!(!game.join("optionsof.txt").exists());
    assert_eq!(
        std::fs::read_to_string(game.join("optionsshaders.txt")).unwrap(),
        "shaderPack=B.zip\n"
    );
    escribir(&game.join("saves/m/level.dat"), b"mundo-v2");
    anotar_undo(&core, &id, &backup.id);

    core.undo_doctor_fix(&id).await.unwrap();

    let q = |r: &str| std::fs::read(game.join(r)).unwrap();
    assert_eq!(q("servers.dat"), b"servidores");
    assert_eq!(q("optionsof.txt"), b"ofOption:1");
    assert_eq!(q("optionsshaders.txt"), b"shaderPack=A.zip\n");
    assert_eq!(q("saves/m/level.dat"), b"mundo-v2");
}

/// Lo que se añadió a `mods/` o `config/` después de la copia se quita (como
/// al restaurar todo); un `options.txt` o `servers.dat` que la copia no tenía
/// también.
#[tokio::test]
async fn deshacer_quita_lo_que_la_copia_no_tenia_en_lo_que_devuelve() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    poner(
        &game,
        &[("saves/m/level.dat".to_owned(), b"v1".to_vec())].into(),
    );
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    poner(
        &game,
        &[
            ("saves/m/level.dat".to_owned(), b"v2".to_vec()),
            ("mods/a.jar".to_owned(), b"a".to_vec()),
            ("config/a/b.toml".to_owned(), b"b".to_vec()),
            ("options.txt".to_owned(), b"o".to_vec()),
            ("servers.dat".to_owned(), b"s".to_vec()),
        ]
        .into(),
    );
    anotar_undo(&core, &id, &backup.id);

    core.undo_doctor_fix(&id).await.unwrap();

    assert_eq!(
        leer(&game),
        [("saves/m/level.dat".to_owned(), b"v2".to_vec())].into()
    );
}

/// ¿El disco de `dir` trata `Mods` y `mods` como la misma carpeta?
fn disco_sin_mayusculas(dir: &Path) -> bool {
    std::fs::write(dir.join("sonda-caso.txt"), b"x").unwrap();
    let igual = dir.join("SONDA-CASO.TXT").exists();
    std::fs::remove_file(dir.join("sonda-caso.txt")).unwrap();
    igual
}

/// Una carpeta `Mods` (que Fabric y Forge cargan en Windows y macOS) no se
/// pierde al deshacer: o vuelve la de la copia (disco sin mayúsculas) o se
/// queda la actual (disco que las distingue, donde es otra carpeta).
#[tokio::test]
async fn deshacer_no_pierde_una_carpeta_mods_con_otras_mayusculas() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    let sin_mayusculas = disco_sin_mayusculas(tmp.path());
    poner(
        &game,
        &[
            ("Mods/a.jar".to_owned(), b"v1".to_vec()),
            ("Config/c.json".to_owned(), b"c1".to_vec()),
            ("Options.txt".to_owned(), b"o1".to_vec()),
        ]
        .into(),
    );
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    escribir(&game.join("Mods/a.jar"), b"v2");
    escribir(&game.join("Config/c.json"), b"c2");
    escribir(&game.join("Options.txt"), b"o2");
    anotar_undo(&core, &id, &backup.id);

    core.undo_doctor_fix(&id).await.unwrap();

    let q = |r: &str| std::fs::read(game.join(r)).unwrap();
    let esperado: [&[u8]; 3] = if sin_mayusculas {
        [b"v1", b"c1", b"o1"]
    } else {
        [b"v2", b"c2", b"o2"]
    };
    assert_eq!(q("Mods/a.jar"), esperado[0]);
    assert_eq!(q("Config/c.json"), esperado[1]);
    assert_eq!(q("Options.txt"), esperado[2]);
}

fn arbol() -> impl Strategy<Value = Arbol> {
    prop::collection::btree_map(
        prop::sample::select(RUTAS.to_vec()).prop_map(str::to_owned),
        prop::collection::vec(any::<u8>(), 0..8),
        0..RUTAS.len(),
    )
}

proptest! {
    #![proptest_config(config(24))]

    /// Con cualquier árbol en la copia y cualquier otro ahora: lo que se
    /// devuelve queda como en la copia y todo lo demás, byte a byte como estaba.
    #[test]
    fn fuera_del_alcance_queda_igual(del_backup in arbol(), ahora in arbol()) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let tmp = tempfile::tempdir().unwrap();
            let (core, id) = abrir(tmp.path()).await;
            let game = core.instance_game_dir(&id).unwrap();
            poner(&game, &del_backup);
            let backup = core
                .create_backup(&id, BackupRequest::default())
                .await
                .unwrap();
            poner(&game, &ahora);
            anotar_undo(&core, &id, &backup.id);

            core.undo_doctor_fix(&id).await.unwrap();

            let despues = leer(&game);
            let fuera = |a: &Arbol| -> Arbol {
                a.iter()
                    .filter(|(r, _)| !se_devuelve(r))
                    .map(|(r, b)| (r.clone(), b.clone()))
                    .collect()
            };
            let dentro = |a: &Arbol| -> Arbol {
                a.iter()
                    .filter(|(r, _)| se_devuelve(r))
                    .map(|(r, b)| (r.clone(), b.clone()))
                    .collect()
            };
            prop_assert_eq!(fuera(&despues), fuera(&ahora));
            prop_assert_eq!(dentro(&despues), dentro(&del_backup));
            Ok(())
        })?;
    }
}
