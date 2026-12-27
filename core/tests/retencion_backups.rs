//! Retention only deletes unpinned automatic backups, never the one just
//! created, and keeps the `max` newest. A future date in the index (clock set
//! ahead, `createdAt` imported from Roxy) cannot change that, nor stall the
//! automatic ones forever, nor take one of the `max` slots.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lcore::backup::{BACKUP_SCHEMA, BackupEntry, BackupIndex, BackupRequest};
use lcore::events::Event;
use lcore::instance::{BackupSettings, GameVersion, LoaderKind, NewInstance};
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

async fn abrir(dir: &Path, max_count: Option<u32>) -> (Core, String) {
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
    core.update_backup_settings(
        &id,
        BackupSettings {
            auto: true,
            interval_hours: Some(1),
            max_count,
            extra: Default::default(),
        },
    )
    .await
    .unwrap();
    (core, id)
}

fn entrada(n: usize, created_at: i64, automatic: bool, pinned: bool) -> BackupEntry {
    BackupEntry {
        // Fixed width: text order is numeric order and is always less than the new id.
        id: format!("backup-{n:010}"),
        created_at,
        size_bytes: 0,
        pinned,
        label: None,
        automatic,
    }
}

/// Leaves `backups.json` and one zip per entry, as if there were already copies.
fn sembrar(core: &Core, id: &str, entradas: &[BackupEntry]) -> PathBuf {
    let dir = core.paths().backups_dir().join(id);
    std::fs::create_dir_all(&dir).unwrap();
    for e in entradas {
        std::fs::write(dir.join(format!("{}.zip", e.id)), b"zip").unwrap();
    }
    let indice = BackupIndex {
        schema: BACKUP_SCHEMA,
        entries: entradas.to_vec(),
    };
    std::fs::write(
        dir.join("backups.json"),
        serde_json::to_vec(&indice).unwrap(),
    )
    .unwrap();
    dir
}

fn ahora() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// Margin the core gives to a date later than the new copy's before treating it as
/// "future" (the contract: seconds of race or clock jump do not make a real
/// copy "old").
const TOLERANCIA: i64 = 300;

fn auto() -> BackupRequest {
    BackupRequest {
        automatic: true,
        ..BackupRequest::default()
    }
}

/// The case from the ticket: an automatic copy dated in the year 2100.
#[tokio::test]
async fn una_fecha_futura_no_borra_la_copia_recien_hecha() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path(), Some(1)).await;
    let dir = sembrar(&core, &id, &[entrada(1, 4_102_444_800, true, false)]);

    let nueva = core.create_backup(&id, auto()).await.unwrap();

    let ids: Vec<String> = core
        .list_backups(&id)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert!(ids.contains(&nueva.id), "la copia nueva se borró: {ids:?}");
    assert!(dir.join(format!("{}.zip", nueva.id)).exists());
    assert_eq!(ids.len(), 1, "con max=1 solo queda una: {ids:?}");
}

/// With `max` = 2, a copy with a future date does not take a slot from the user:
/// it goes before the real copies, even if those are older.
#[tokio::test]
async fn una_fecha_futura_no_ocupa_un_sitio_de_max() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path(), Some(2)).await;
    sembrar(
        &core,
        &id,
        &[
            entrada(1, 4_102_444_800, true, false),
            entrada(2, 1_700_000_000, true, false),
            entrada(3, 1_700_003_600, true, false),
        ],
    );
    let ids = |core: &Core, id: &str| {
        let core = core.clone();
        let id = id.to_owned();
        async move {
            let mut v: Vec<String> = core
                .list_backups(&id)
                .await
                .unwrap()
                .into_iter()
                .map(|e| e.id)
                .collect();
            v.sort_unstable();
            v
        }
    };

    let primera = core.create_backup(&id, auto()).await.unwrap();
    assert_eq!(
        ids(&core, &id).await,
        ["backup-0000000003", primera.id.as_str()],
        "la futura debía irse antes que la real más vieja"
    );

    let segunda = core.create_backup(&id, auto()).await.unwrap();
    let mut esperadas = [primera.id, segunda.id];
    esperadas.sort_unstable();
    assert_eq!(ids(&core, &id).await, esperadas);
}

/// Two automatic copies at once that cross a second, or an NTP jump backwards: a real
/// copy may carry a few seconds more than the one just made and is the most recent of
/// the real ones, so it is kept (and the oldest goes).
#[tokio::test]
async fn una_copia_real_unos_segundos_posterior_a_la_nueva_se_conserva() {
    for adelanto in [1, 2, 3, 60] {
        let tmp = tempfile::tempdir().unwrap();
        let (core, id) = abrir(tmp.path(), Some(2)).await;
        let dir = sembrar(
            &core,
            &id,
            &[
                entrada(1, 1_700_000_000, true, false),
                entrada(2, 1_700_003_600, true, false),
                entrada(3, ahora() + adelanto, true, false),
            ],
        );

        let nueva = core.create_backup(&id, auto()).await.unwrap();

        let mut quedan: Vec<String> = core
            .list_backups(&id)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        quedan.sort_unstable();
        assert_eq!(
            quedan,
            ["backup-0000000003", nueva.id.as_str()],
            "con la copia real {adelanto} s por delante de la nueva"
        );
        assert!(dir.join("backup-0000000003.zip").exists());
        assert!(!dir.join("backup-0000000002.zip").exists());
    }
}

/// An automatic copy with a future date does not stall the scheduler forever.
#[tokio::test]
async fn una_fecha_futura_no_frena_al_planificador() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path(), Some(3)).await;
    sembrar(&core, &id, &[entrada(1, 4_102_444_800, true, false)]);

    let hechas = core.run_backup_scheduler_once().await;
    assert_eq!(hechas.len(), 1, "el planificador no hizo copia");
    assert!(hechas[0].1.is_ok());

    // And the next pass does respect the interval with the copy just made.
    assert!(core.run_backup_scheduler_once().await.is_empty());
}

/// Date of a seeded copy, as an offset in seconds from "now": old ones, from the
/// race of a few seconds (where the gap that matters is), recent ones and truly
/// future ones (beyond the tolerance, up to year ~2128).
fn desfase() -> impl Strategy<Value = i64> {
    prop_oneof![
        -2_000_000_000i64..-1_000,
        -5i64..=5,
        -1_000i64..=250,
        2 * TOLERANCIA..3_500_000_000i64,
    ]
}

fn entradas() -> impl Strategy<Value = Vec<(i64, bool, bool)>> {
    prop::collection::vec((desfase(), any::<bool>(), any::<bool>()), 0..8)
}

proptest! {
    #![proptest_config(config(96))]

    /// After an automatic copy: only unpinned automatic ones disappear, the new one
    /// stays, and exactly `min(max, n)` unpinned automatic ones remain,
    /// the newest.
    #[test]
    fn la_retencion_solo_borra_automaticas_sin_fijar_y_deja_las_mas_nuevas(
        previas in entradas(),
        max in 1u32..5,
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let tmp = tempfile::tempdir().unwrap();
            let (core, id) = abrir(tmp.path(), Some(max)).await;
            let base = ahora();
            let sembradas: Vec<BackupEntry> = previas
                .iter()
                .enumerate()
                .map(|(n, (d, automatica, fijada))| {
                    entrada(n + 1, base + *d, *automatica, *fijada)
                })
                .collect();
            let dir = sembrar(&core, &id, &sembradas);

            let nueva = core.create_backup(&id, auto()).await.unwrap();

            let despues = core.list_backups(&id).await.unwrap();
            let quedan: Vec<&str> = despues.iter().map(|e| e.id.as_str()).collect();
            // What is not an unpinned automatic one stays whole, with its zip.
            for e in sembradas.iter().filter(|e| !e.automatic || e.pinned) {
                prop_assert!(quedan.contains(&e.id.as_str()), "se borró {e:?}");
            }
            // The index and the disk count the same.
            for e in &despues {
                let zip = dir.join(format!("{}.zip", e.id));
                prop_assert!(zip.exists(), "falta el zip de {}", e.id);
            }
            prop_assert!(quedan.contains(&nueva.id.as_str()), "se borró la nueva: {quedan:?}");
            // What was deleted was automatic and unpinned.
            for e in &sembradas {
                if !quedan.contains(&e.id.as_str()) {
                    prop_assert!(e.automatic && !e.pinned, "se borró {e:?}");
                    let zip = dir.join(format!("{}.zip", e.id));
                    prop_assert!(!zip.exists(), "quedó el zip de {}", e.id);
                }
            }
            // The `max` newest remain (the new one counts as the newest).
            let mut viejas: Vec<&BackupEntry> = sembradas
                .iter()
                .filter(|e| e.automatic && !e.pinned)
                .collect();
            // A date beyond the new one's plus the tolerance is not reliable: it counts
            // as the oldest. Up to that, a real copy even if it is a few seconds ahead.
            let edad = |e: &BackupEntry| {
                if e.created_at > nueva.created_at + TOLERANCIA { i64::MIN } else { e.created_at }
            };
            viejas.sort_by(|a, b| (edad(b), &b.id).cmp(&(edad(a), &a.id)));
            let esperadas: Vec<&str> = viejas
                .iter()
                .take(max as usize - 1)
                .map(|e| e.id.as_str())
                .collect();
            let mut reales: Vec<&str> = despues
                .iter()
                .filter(|e| e.automatic && !e.pinned && e.id != nueva.id)
                .map(|e| e.id.as_str())
                .collect();
            reales.sort_unstable();
            let mut esperadas = esperadas;
            esperadas.sort_unstable();
            prop_assert_eq!(reales, esperadas);
            Ok(())
        })?;
    }
}

/// The system timer of `shard backup run-scheduler` fires while the open app makes the copy of the
/// interval: the second one waits for it and has nothing left to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_schedulers_at_once_make_one_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, id) = abrir(tmp.path(), None).await;
    let region = app.instance_game_dir(&id).unwrap().join("saves/m/region");
    std::fs::create_dir_all(&region).unwrap();
    // More than one progress notice, so the first one arrives halfway.
    for i in 0..2000 {
        std::fs::write(region.join(format!("r.{i}.mca")), "x").unwrap();
    }
    let timer = Core::open(Options {
        data_dir: Some(tmp.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();

    let mut events = app.subscribe();
    let first = {
        let app = app.clone();
        tokio::spawn(async move { app.run_backup_scheduler_once().await })
    };
    while !matches!(events.recv().await.unwrap(), Event::Progress { .. }) {}
    let second = timer.run_backup_scheduler_once().await;
    assert_eq!(first.await.unwrap().len(), 1);
    assert!(second.iter().all(|(_, made)| made.is_ok()), "{second:?}");

    assert_eq!(app.list_backups(&id).await.unwrap().len(), 1);
}
