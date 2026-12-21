//! The doctor's "Undo" (`Deshacer`) only puts back what the doctor can change: `mods/`,
//! `config/`, `options.txt`, `servers.dat`, `optionsof.txt`, `optionsshaders.txt`,
//! `instance.json` and `content.json`. The rest of `game/` (worlds, screenshots, packs…)
//! stays as it is, even if the backup has it.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use lcore::backup::{BackupRequest, RestoreMode};
use lcore::doctor::FixAction;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

type Arbol = BTreeMap<String, Vec<u8>>;

/// Possible paths inside `game/`: what is put back, what is not, and names that only look
/// like what is put back.
const RUTAS: [&str; 19] = [
    "options.txt",
    "mods/a.jar",
    "mods/sub/b.jar.disabled",
    "config/a/b.toml",
    "config/c.json",
    "saves/m/level.dat",
    "saves/m/region/r.0.0.mca",
    "saves/n/level.dat",
    "saves/mods/x.txt",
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

/// Is it something "Undo" puts back?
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

/// A Fabric jar with only its `fabric.mod.json`.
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
                extra: Default::default(),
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

/// Leaves `game/` with exactly that tree.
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

/// Every file under `dir`, with its bytes.
fn contenido(dir: &Path) -> Arbol {
    fn walk(base: &Path, dir: &Path, out: &mut Arbol) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy();
                out.insert(rel.replace('\\', "/"), std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = Arbol::new();
    walk(dir, dir, &mut out);
    out
}

/// Names in the instance folder left by the swap (`game.old-*`, `game.new-*`).
fn restos(core: &Core, id: &str) -> Vec<String> {
    std::fs::read_dir(core.instance_dir(id).unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("game."))
        .collect()
}

/// Records `backup` as the one "Undo" goes back to, as "Identify and fix" leaves it.
fn anotar_undo(core: &Core, id: &str, backup: &str) {
    let info = serde_json::json!({ "backup_id": backup, "created_at": 0, "applied": [] });
    let f = core.instance_dir(id).unwrap().join("doctor-undo.json");
    std::fs::write(f, info.to_string()).unwrap();
}

/// Fixes with the doctor (disables the duplicate mod), plays (changes a world and other
/// things) and presses "Undo".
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
    let registro = |tipo: &str, file: &str| serde_json::json!({"type": tipo, "file": file, "enabled": true, "source": "unknown"});
    let indice = |files: Vec<serde_json::Value>| {
        serde_json::to_vec(&serde_json::json!({"schema": 1, "files": files})).unwrap()
    };
    escribir(
        &content,
        &indice(vec![
            registro("mod", "lithium-0.15.jar"),
            registro("shader", "viejo.zip"),
        ]),
    );

    let plan = core.identify_and_fix(&id, false).await.unwrap();
    assert!(plan.backup.is_some(), "el arreglo no hizo backup");
    assert!(plan.results.iter().all(|r| r.ok), "{:?}", plan.results);
    assert!(mods.join("lithium-0.15.jar.disabled").exists());

    // The user plays: the world changes, there are new worlds and screenshots, and the
    // settings are touched too.
    escribir(&game.join("saves/m/level.dat"), b"mundo-v2");
    escribir(&game.join("saves/nuevo/level.dat"), b"mundo-nuevo");
    escribir(&game.join("screenshots/s.png"), b"captura-v2");
    escribir(&game.join("screenshots/t.png"), b"captura-nueva");
    escribir(&game.join("config/a.toml"), b"despues");
    escribir(&game.join("options.txt"), b"fov:90");
    // A shader installed after the fix, and a mod record that changed.
    escribir(
        &content,
        &indice(vec![
            registro("mod", "lithium-0.16.jar"),
            registro("shader", "viejo.zip"),
            registro("shader", "nuevo.zip"),
        ]),
    );
    let antes_de_deshacer = core.list_backups(&id).await.unwrap().len();

    let report = core.undo_doctor_fix(&id).await.unwrap();

    assert_eq!(report.mode, RestoreMode::ModsAndSettings);
    assert_eq!(
        serde_json::to_value(&report).unwrap()["mode"],
        "mods_and_settings"
    );
    // The current state was saved first, and its id is in the notes.
    let todos = core.list_backups(&id).await.unwrap();
    assert_eq!(todos.len(), antes_de_deshacer + 1, "{todos:?}");
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.starts_with("the previous state was saved in backup ")),
        "{:?}",
        report.notes
    );
    // What the fix changed goes back to how it was before fixing.
    assert!(mods.join("lithium-0.15.jar").exists());
    assert!(!mods.join("lithium-0.15.jar.disabled").exists());
    assert_eq!(std::fs::read(game.join("config/a.toml")).unwrap(), b"antes");
    assert_eq!(std::fs::read(game.join("options.txt")).unwrap(), b"fov:70");
    // The mod records come from the backup, like `mods/`; the rest stay as they are now,
    // like their files.
    let indice: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&content).unwrap()).unwrap();
    let registros: Vec<(&str, &str)> = indice["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["type"].as_str().unwrap(), f["file"].as_str().unwrap()))
        .collect();
    assert_eq!(
        registros,
        [
            ("mod", "lithium-0.15.jar"),
            ("shader", "viejo.zip"),
            ("shader", "nuevo.zip")
        ]
    );
    // What was played stays.
    let q = |r: &str| std::fs::read(game.join(r)).unwrap();
    assert_eq!(q("saves/m/level.dat"), b"mundo-v2");
    assert_eq!(q("saves/nuevo/level.dat"), b"mundo-nuevo");
    assert_eq!(q("screenshots/s.png"), b"captura-v2");
    assert_eq!(q("screenshots/t.png"), b"captura-nueva");
    assert!(restos(&core, &id).is_empty(), "{:?}", restos(&core, &id));
}

/// The doctor's fixes that touch files in the root of `game/` (deleting `servers.dat` and
/// `optionsof.txt`, changing the OptiFine shader) are undone too, and what was played
/// afterwards (a world) stays.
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

/// What was added to `mods/` or `config/` after the backup is removed (as when restoring
/// everything); an `options.txt` or `servers.dat` the backup did not have, too.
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

/// If something fails after the swap (here `content.json` cannot be written, because a
/// folder is in its place), the instance ends exactly as it was and no `game.old-*` or
/// `game.new-*` is left behind.
#[tokio::test]
async fn si_falla_tras_el_intercambio_todo_queda_como_estaba() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    let content = core.instance_dir(&id).unwrap().join("content.json");
    escribir(&content, b"content-v1");
    poner(
        &game,
        &[
            ("mods/a.jar".to_owned(), b"a1".to_vec()),
            ("options.txt".to_owned(), b"o1".to_vec()),
            ("saves/m/level.dat".to_owned(), b"v1".to_vec()),
        ]
        .into(),
    );
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    poner(
        &game,
        &[
            ("mods/a.jar".to_owned(), b"a2".to_vec()),
            ("mods/b.jar".to_owned(), b"b2".to_vec()),
            ("config/c.json".to_owned(), b"c2".to_vec()),
            ("saves/m/level.dat".to_owned(), b"v2".to_vec()),
        ]
        .into(),
    );
    std::fs::remove_file(&content).unwrap();
    escribir(&content.join("bloquea"), b"x");
    let antes = contenido(&game);

    let r = core
        .restore_backup_without_safety_copy(&id, &backup.id, RestoreMode::ModsAndSettings)
        .await;

    assert!(r.is_err(), "{r:?}");
    assert_eq!(contenido(&game), antes);
    assert!(restos(&core, &id).is_empty(), "{:?}", restos(&core, &id));
}

/// Does the disk of `dir` treat `Mods` and `mods` as the same folder?
fn disco_sin_mayusculas(dir: &Path) -> bool {
    std::fs::write(dir.join("sonda-caso.txt"), b"x").unwrap();
    let igual = dir.join("SONDA-CASO.TXT").exists();
    std::fs::remove_file(dir.join("sonda-caso.txt")).unwrap();
    igual
}

/// A `Mods` folder (which Fabric and Forge load on Windows and macOS) is not lost on undo:
/// either the backup's comes back (case-insensitive disk) or the current one stays (a disk
/// that tells them apart, where it is another folder).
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

    /// With any tree in the backup and any other one now: what is put back ends as in the
    /// backup, and everything else, byte for byte, as it was.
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
            prop_assert!(restos(&core, &id).is_empty(), "{:?}", restos(&core, &id));
            Ok(())
        })?;
    }
}

/// If the instance changed Minecraft version or loader after the fix, "Undo" refuses: the
/// backup's mods are for the other game. Nothing changes, no safety copy is made and "Undo"
/// is still there.
#[tokio::test]
async fn deshacer_tras_cambiar_de_version_no_toca_nada() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    escribir(&game.join("mods/a.jar"), b"a-1.21.1");
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    anotar_undo(&core, &id, &backup.id);
    // The instance moves to another Minecraft (here by hand in its instance.json).
    let instancia = core.instance_dir(&id).unwrap().join("instance.json");
    let mut v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&instancia).unwrap()).unwrap();
    v["game"]["mc"] = "1.21.4".into();
    std::fs::write(&instancia, v.to_string()).unwrap();
    escribir(&game.join("mods/a.jar"), b"a-1.21.4");
    let antes = core.list_backups(&id).await.unwrap().len();

    let err = core.undo_doctor_fix(&id).await.unwrap_err();

    assert!(matches!(err, lcore::Error::InvalidInput(_)), "{err}");
    assert_eq!(std::fs::read(game.join("mods/a.jar")).unwrap(), b"a-1.21.4");
    assert_eq!(core.list_backups(&id).await.unwrap().len(), antes);
    assert!(
        core.instance_dir(&id)
            .unwrap()
            .join("doctor-undo.json")
            .exists()
    );
    assert!(restos(&core, &id).is_empty(), "{:?}", restos(&core, &id));
}
