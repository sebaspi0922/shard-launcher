//! Restoring a backup never destroys the current state without first leaving a
//! recoverable copy: after restoring (through the API, or with the doctor's "Undo"),
//! what was in `game/` is still in some backup of the instance.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use lcore::backup::{BackupRequest, RestoreMode};
use lcore::instance::{BackupSettings, GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

type Arbol = BTreeMap<String, String>;

/// Possible paths inside `game/` (none of them a folder of another).
const RUTAS: [&str; 6] = [
    "options.txt",
    "mods/a.jar",
    "config/a/b.toml",
    "saves/m/level.dat",
    "saves/m/region/r.0.0.mca",
    "saves/n/level.dat",
];

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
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

/// Leaves `game/` with exactly that tree.
fn poner(game: &Path, arbol: &Arbol) {
    let _ = std::fs::remove_dir_all(game);
    std::fs::create_dir_all(game).unwrap();
    for (ruta, texto) in arbol {
        let p = game.join(ruta);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, texto).unwrap();
    }
}

fn leer_game(game: &Path) -> Arbol {
    RUTAS
        .iter()
        .filter_map(|r| {
            std::fs::read_to_string(game.join(r))
                .ok()
                .map(|t| ((*r).to_owned(), t))
        })
        .collect()
}

/// Files of `game/` that a backup zip contains.
fn leer_zip(zip: &Path) -> Arbol {
    let mut z = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    let mut out = Arbol::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let nombre = f.name().unwrap().into_owned();
        let Some(rel) = nombre.strip_prefix("game/").map(str::to_owned) else {
            continue;
        };
        if f.is_file() {
            let mut t = String::new();
            f.read_to_string(&mut t).unwrap();
            out.insert(rel, t);
        }
    }
    out
}

/// `previo` is in `game/` or whole in some backup of the instance.
async fn recuperable(core: &Core, id: &str, previo: &Arbol) -> bool {
    if &leer_game(&core.instance_game_dir(id).unwrap()) == previo {
        return true;
    }
    let dir = core.paths().backups_dir().join(id);
    for b in core.list_backups(id).await.unwrap() {
        let zip = leer_zip(&dir.join(format!("{}.zip", b.id)));
        if previo.iter().all(|(r, t)| zip.get(r) == Some(t)) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, Copy)]
enum Via {
    Completa,
    SoloMundos,
    DeshacerDoctor,
}

async fn restaurar(core: &Core, id: &str, backup: &str, via: Via) {
    // Errors (e.g. a backup without worlds) leave `game/` as it was.
    let _ = match via {
        Via::Completa => core.restore_backup(id, backup, RestoreMode::Full).await,
        Via::SoloMundos => {
            core.restore_backup(id, backup, RestoreMode::WorldsOnly)
                .await
        }
        Via::DeshacerDoctor => {
            let info = serde_json::json!({
                "backup_id": backup, "created_at": 0, "applied": []
            });
            let f = core.instance_dir(id).unwrap().join("doctor-undo.json");
            std::fs::write(f, info.to_string()).unwrap();
            core.undo_doctor_fix(id).await
        }
    };
}

fn arbol() -> impl Strategy<Value = Arbol> {
    prop::collection::btree_map(
        prop::sample::select(RUTAS.to_vec()).prop_map(str::to_owned),
        "[a-z0-9]{1,8}",
        0..RUTAS.len(),
    )
}

/// The case from the ticket: the doctor fixes, the user plays (new world) and presses
/// "Undo" days later: the mods come back, and the world stays as it is.
#[tokio::test]
async fn deshacer_el_doctor_no_pierde_lo_jugado_despues() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    let v1: Arbol = [
        ("saves/m/level.dat".to_owned(), "v1".to_owned()),
        ("mods/a.jar".to_owned(), "v1".to_owned()),
    ]
    .into();
    poner(&game, &v1);
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();

    let v2: Arbol = [
        ("saves/m/level.dat".to_owned(), "v2".to_owned()),
        ("mods/a.jar".to_owned(), "v2".to_owned()),
    ]
    .into();
    poner(&game, &v2);
    restaurar(&core, &id, &backup.id, Via::DeshacerDoctor).await;

    let esperado: Arbol = [
        ("saves/m/level.dat".to_owned(), "v2".to_owned()),
        ("mods/a.jar".to_owned(), "v1".to_owned()),
    ]
    .into();
    assert_eq!(leer_game(&game), esperado);
    assert!(recuperable(&core, &id, &v2).await, "v2 se perdió");
}

/// A backup that does not exist fails without leaving extra copies; the variant without
/// a prior copy creates none.
#[tokio::test]
async fn la_copia_previa_solo_se_crea_si_se_restaura() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    let game = core.instance_game_dir(&id).unwrap();
    poner(&game, &[("options.txt".to_owned(), "a".to_owned())].into());
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();

    let r = core
        .restore_backup(&id, "backup-1", RestoreMode::Full)
        .await;
    assert!(r.is_err());
    assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);

    core.restore_backup_without_safety_copy(&id, &backup.id, RestoreMode::Full)
        .await
        .unwrap();
    assert_eq!(core.list_backups(&id).await.unwrap().len(), 1);

    let r = core
        .restore_backup(&id, &backup.id, RestoreMode::Full)
        .await
        .unwrap();
    let todos = core.list_backups(&id).await.unwrap();
    assert_eq!(todos.len(), 2);
    let previa = todos.iter().find(|b| b.id != backup.id).unwrap();
    assert_eq!(
        previa.label.as_deref(),
        Some(format!("antes de restaurar {}", backup.id).as_str())
    );
    assert!(
        r.notes.iter().any(|n| n.contains(&previa.id)),
        "{:?}",
        r.notes
    );
}

/// Settings with automatic copies and that cap.
fn con_tope(max_count: Option<u32>) -> BackupSettings {
    BackupSettings {
        auto: true,
        interval_hours: None,
        max_count,
        extra: Default::default(),
    }
}

fn automatica(etiqueta: &str) -> BackupRequest {
    BackupRequest {
        label: Some(etiqueta.into()),
        pinned: false,
        automatic: true,
    }
}

/// Id of the prior copy reported by `restore_backup`.
fn previa_del(informe: &lcore::backup::RestoreReport) -> String {
    informe
        .notes
        .iter()
        .find_map(|n| n.strip_prefix("the previous state was saved in backup "))
        .unwrap_or_else(|| panic!("sin nota de copia previa: {:?}", informe.notes))
        .to_owned()
}

/// The "before restoring" copy is automatic: it enters the retention (the
/// older ones are pruned) and the manual ones, the restored one included, are never pruned.
#[tokio::test]
async fn las_copias_previas_viejas_se_podan_y_las_manuales_no() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    core.update_backup_settings(&id, con_tope(Some(2)))
        .await
        .unwrap();
    let game = core.instance_game_dir(&id).unwrap();
    poner(&game, &[("options.txt".to_owned(), "a".to_owned())].into());
    let manual = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    let otra = core
        .create_backup(
            &id,
            BackupRequest {
                label: Some("mía".into()),
                ..BackupRequest::default()
            },
        )
        .await
        .unwrap();

    let mut previas = Vec::new();
    for _ in 0..5 {
        let informe = core
            .restore_backup(&id, &manual.id, RestoreMode::Full)
            .await
            .unwrap();
        previas.push(previa_del(&informe));
    }

    let todos = core.list_backups(&id).await.unwrap();
    let mut ids: Vec<&str> = todos.iter().map(|b| b.id.as_str()).collect();
    ids.sort_unstable();
    // The two manual ones and the last two prior copies survive.
    let mut esperadas = vec![manual.id.as_str(), otra.id.as_str()];
    esperadas.extend(previas[3..].iter().map(String::as_str));
    esperadas.sort_unstable();
    assert_eq!(ids, esperadas, "{todos:?}");
    for b in &todos {
        let es_previa = previas.contains(&b.id);
        assert_eq!(b.automatic, es_previa, "{b:?}");
        assert!(!b.pinned, "{b:?}");
    }
}

/// Restoring an AUTOMATIC backup with the cap full does not lose it: the prior copy
/// enters the retention and another automatic one is pruned, not the one being restored.
async fn restaurar_automatico_mas_viejo(max_count: Option<u32>, hasta: usize) {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    core.update_backup_settings(&id, con_tope(max_count))
        .await
        .unwrap();
    let game = core.instance_game_dir(&id).unwrap();
    let mut autos = Vec::new();
    for n in 0..hasta {
        poner(&game, &[("options.txt".to_owned(), format!("v{n}"))].into());
        autos.push(core.create_backup(&id, automatica("auto")).await.unwrap());
    }
    assert_eq!(core.list_backups(&id).await.unwrap().len(), hasta);
    poner(
        &game,
        &[("options.txt".to_owned(), "actual".to_owned())].into(),
    );

    let informe = core
        .restore_backup(&id, &autos[0].id, RestoreMode::Full)
        .await
        .unwrap();

    // What was restored is the backup's content and the backup is still there, with its zip.
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "v0"
    );
    let todos = core.list_backups(&id).await.unwrap();
    assert!(todos.iter().any(|b| b.id == autos[0].id), "{todos:?}");
    // The prior copy keeps what was there before restoring and also stays.
    let previa = previa_del(&informe);
    assert!(todos.iter().any(|b| b.id == previa), "{todos:?}");
    assert_eq!(todos.len(), hasta, "el tope se respeta: {todos:?}");
    // The next oldest automatic one was pruned, which was not the restored one.
    assert!(todos.iter().all(|b| b.id != autos[1].id), "{todos:?}");
}

#[tokio::test]
async fn restaurar_el_automatico_mas_viejo_con_el_tope_lleno() {
    restaurar_automatico_mas_viejo(Some(2), 2).await;
}

/// With the default cap (5), without touching the cap settings.
#[tokio::test]
async fn restaurar_el_automatico_mas_viejo_con_el_tope_por_defecto() {
    restaurar_automatico_mas_viejo(None, 5).await;
}

/// UI and MCP restore with `restore_backup_without_safety_copy` after making the
/// prior copy on their own: that copy protects the restored backup just the same.
#[tokio::test]
async fn la_copia_previa_por_separado_tampoco_poda_el_restaurado() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path()).await;
    core.update_backup_settings(&id, con_tope(Some(2)))
        .await
        .unwrap();
    let game = core.instance_game_dir(&id).unwrap();
    poner(&game, &[("options.txt".to_owned(), "v0".to_owned())].into());
    let a = core.create_backup(&id, automatica("a")).await.unwrap();
    poner(&game, &[("options.txt".to_owned(), "v1".to_owned())].into());
    let b = core.create_backup(&id, automatica("b")).await.unwrap();

    let previa = core
        .create_backup_before_restore(&id, &a.id, RestoreMode::Full, "antes de restaurar a".into())
        .await
        .unwrap();
    assert!(previa.automatic && !previa.pinned);
    core.restore_backup_without_safety_copy(&id, &a.id, RestoreMode::Full)
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "v0"
    );
    let ids: Vec<String> = core
        .list_backups(&id)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert!(ids.contains(&a.id) && ids.contains(&previa.id), "{ids:?}");
    assert!(!ids.contains(&b.id), "{ids:?}");
}

proptest! {
    #![proptest_config(config(24))]

    #[test]
    fn restaurar_deja_lo_anterior_recuperable(
        del_backup in arbol(),
        previo in arbol(),
        via in prop_oneof![
            Just(Via::Completa),
            Just(Via::SoloMundos),
            Just(Via::DeshacerDoctor),
        ],
    ) {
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
            poner(&game, &previo);
            restaurar(&core, &id, &backup.id, via).await;
            prop_assert!(
                recuperable(&core, &id, &previo).await,
                "se perdió {previo:?} al restaurar {del_backup:?} ({via:?})"
            );
            Ok(())
        })?;
    }
}
