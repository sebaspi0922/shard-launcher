//! «Deshacer» del doctor solo se ofrece si el backup al que vuelve existe: si
//! se borró (a mano o por la retención), la anotación `doctor-undo.json` se
//! quita y no queda un botón que falla siempre.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use lcore::backup::RestoreMode;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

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

/// Instancia Fabric sin red, con el mismo mod dos veces: el doctor propone
/// desactivar el viejo, que es un arreglo local y con backup.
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

/// Deja `mods/` con los dos jars duplicados, activos.
fn duplicar(core: &Core, id: &str) {
    let mods = core.instance_game_dir(id).unwrap().join("mods");
    let _ = std::fs::remove_dir_all(&mods);
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("lithium-0.15.jar"), jar("lithium", "0.15.0")).unwrap();
    std::fs::write(mods.join("lithium-0.16.jar"), jar("lithium", "0.16.0")).unwrap();
}

fn archivo_undo(core: &Core, id: &str) -> std::path::PathBuf {
    core.instance_dir(id).unwrap().join("doctor-undo.json")
}

/// Aplica el arreglo y comprueba que hizo backup y dejó la anotación.
async fn arreglar(core: &Core, id: &str) -> String {
    duplicar(core, id);
    let plan = core.identify_and_fix(id, false).await.unwrap();
    let backup = plan.backup.expect("el arreglo no hizo backup");
    assert!(plan.results.iter().all(|r| r.ok), "{:?}", plan.results);
    backup.id
}

#[tokio::test]
async fn sin_su_backup_no_se_ofrece_deshacer() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let backup = arreglar(&core, &id).await;
    let info = core.doctor_undo_info(&id).await.unwrap().unwrap();
    assert_eq!(info.backup_id, backup);
    assert!(archivo_undo(&core, &id).exists());

    core.delete_backup(&id, &backup).await.unwrap();

    assert!(core.doctor_undo_info(&id).await.unwrap().is_none());
    assert!(!archivo_undo(&core, &id).exists());
    // Y deshacer sigue dando el error de «nada que deshacer», no el de backup.
    assert!(core.undo_doctor_fix(&id).await.is_err());
}

#[tokio::test]
async fn deshacer_con_el_backup_borrado_falla_y_quita_la_anotacion() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let backup = arreglar(&core, &id).await;
    core.delete_backup(&id, &backup).await.unwrap();

    // Sin pasar antes por `doctor_undo_info` (otra pantalla, otro proceso).
    let e = core.undo_doctor_fix(&id).await.unwrap_err();
    assert!(e.to_string().contains(&backup), "{e}");
    assert!(!archivo_undo(&core, &id).exists());
}

#[tokio::test]
async fn con_su_backup_se_sigue_ofreciendo_y_deshace() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let backup = arreglar(&core, &id).await;
    let mods = core.instance_game_dir(&id).unwrap().join("mods");
    assert!(mods.join("lithium-0.15.jar.disabled").exists());

    assert_eq!(
        core.doctor_undo_info(&id).await.unwrap().unwrap().backup_id,
        backup
    );
    core.undo_doctor_fix(&id).await.unwrap();
    assert!(mods.join("lithium-0.15.jar").exists());
    assert!(core.doctor_undo_info(&id).await.unwrap().is_none());
}

#[derive(Debug, Clone)]
enum Paso {
    Arreglar,
    /// Borra el backup en esa posición (módulo la cantidad que haya).
    Borrar(usize),
    Deshacer,
    Restaurar(usize),
}

fn paso() -> impl Strategy<Value = Paso> {
    prop_oneof![
        Just(Paso::Arreglar),
        (0..8usize).prop_map(Paso::Borrar),
        Just(Paso::Deshacer),
        (0..8usize).prop_map(Paso::Restaurar),
    ]
}

proptest! {
    #![proptest_config(config(12))]

    /// Tras cada paso, lo que se ofrece deshacer apunta a un backup que existe
    /// y, si se ofrece, deshacer funciona.
    #[test]
    fn deshacer_solo_se_ofrece_con_backup(pasos in prop::collection::vec(paso(), 1..8)) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let tmp = tempfile::tempdir().unwrap();
            let (core, id) = abrir(tmp.path()).await;
            for p in &pasos {
                let backups = core.list_backups(&id).await.unwrap();
                match p {
                    Paso::Arreglar => {
                        arreglar(&core, &id).await;
                    }
                    Paso::Borrar(i) if !backups.is_empty() => {
                        let b = &backups[i % backups.len()];
                        core.delete_backup(&id, &b.id).await.unwrap();
                    }
                    Paso::Deshacer => {
                        let ofrecido = core.doctor_undo_info(&id).await.unwrap().is_some();
                        let r = core.undo_doctor_fix(&id).await;
                        prop_assert_eq!(r.is_ok(), ofrecido, "{:?}", r.err());
                    }
                    Paso::Restaurar(i) if !backups.is_empty() => {
                        let b = &backups[i % backups.len()];
                        core.restore_backup(&id, &b.id, RestoreMode::Full)
                            .await
                            .unwrap();
                    }
                    _ => {}
                }
                let ids: Vec<String> = core
                    .list_backups(&id)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|b| b.id)
                    .collect();
                let info = core.doctor_undo_info(&id).await.unwrap();
                if let Some(i) = &info {
                    prop_assert!(ids.contains(&i.backup_id), "{p:?}: {i:?} no está en {ids:?}");
                }
                prop_assert_eq!(info.is_some(), archivo_undo(&core, &id).exists(), "{:?}", p);
            }
            Ok(())
        })?;
    }
}
