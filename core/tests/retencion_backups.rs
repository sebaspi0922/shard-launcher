//! La retención solo borra backups automáticos sin fijar, nunca el que se acaba
//! de crear, y deja los `max` más nuevos. Una fecha futura en el índice (reloj
//! adelantado, `createdAt` importado de Roxy) no puede cambiar eso ni frenar
//! para siempre a los automáticos ni ocupar uno de los `max` sitios.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lcore::backup::{BACKUP_SCHEMA, BackupEntry, BackupIndex, BackupRequest};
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
        // Ancho fijo: el orden por texto es el numérico y siempre es menor que el id nuevo.
        id: format!("backup-{n:010}"),
        created_at,
        size_bytes: 0,
        pinned,
        label: None,
        automatic,
    }
}

/// Deja `backups.json` y un zip por entrada, como si ya hubiera copias.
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

/// Margen que el núcleo da a una fecha posterior a la de la copia nueva antes de
/// tratarla como «futura» (el contrato: segundos de carrera o de salto del reloj
/// no hacen «vieja» a una copia real).
const TOLERANCIA: i64 = 300;

fn auto() -> BackupRequest {
    BackupRequest {
        automatic: true,
        ..BackupRequest::default()
    }
}

/// El caso de la ficha: una copia automática con fecha del año 2100.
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

/// Con `max` = 2, una copia con fecha futura no le quita un sitio al usuario:
/// se va antes que las copias reales, aunque estas sean más viejas.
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

/// Dos copias automáticas a la vez que cruzan un segundo, o un salto de NTP hacia
/// atrás: una copia real puede llevar unos segundos más que la recién hecha y es la
/// más reciente de las reales, así que se conserva (y se va la más vieja).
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

/// Una copia automática con fecha futura no frena al planificador para siempre.
#[tokio::test]
async fn una_fecha_futura_no_frena_al_planificador() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = abrir(tmp.path(), Some(3)).await;
    sembrar(&core, &id, &[entrada(1, 4_102_444_800, true, false)]);

    let hechas = core.run_backup_scheduler_once().await;
    assert_eq!(hechas.len(), 1, "el planificador no hizo copia");
    assert!(hechas[0].1.is_ok());

    // Y la siguiente pasada sí respeta el intervalo con la copia recién hecha.
    assert!(core.run_backup_scheduler_once().await.is_empty());
}

/// Fecha de una copia sembrada, como desfase en segundos respecto a «ahora»: viejas,
/// de la carrera de unos segundos (donde está el hueco que importa), recientes y
/// futuras de verdad (más allá de la tolerancia, hasta el año ~2128).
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

    /// Tras una copia automática: solo desaparecen automáticas sin fijar, la
    /// nueva sigue, y quedan exactamente `min(max, n)` automáticas sin fijar,
    /// las más nuevas.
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
            // Lo que no es automático sin fijar sigue entero, con su zip.
            for e in sembradas.iter().filter(|e| !e.automatic || e.pinned) {
                prop_assert!(quedan.contains(&e.id.as_str()), "se borró {e:?}");
            }
            // El índice y el disco cuentan lo mismo.
            for e in &despues {
                let zip = dir.join(format!("{}.zip", e.id));
                prop_assert!(zip.exists(), "falta el zip de {}", e.id);
            }
            prop_assert!(quedan.contains(&nueva.id.as_str()), "se borró la nueva: {quedan:?}");
            // Lo borrado era automático y sin fijar.
            for e in &sembradas {
                if !quedan.contains(&e.id.as_str()) {
                    prop_assert!(e.automatic && !e.pinned, "se borró {e:?}");
                    let zip = dir.join(format!("{}.zip", e.id));
                    prop_assert!(!zip.exists(), "quedó el zip de {}", e.id);
                }
            }
            // Quedan los `max` más nuevos (la nueva cuenta como la más nueva).
            let mut viejas: Vec<&BackupEntry> = sembradas
                .iter()
                .filter(|e| e.automatic && !e.pinned)
                .collect();
            // Una fecha que pasa de la de la nueva más la tolerancia no es fiable: cuenta
            // como la más vieja. Hasta ahí, una copia real aunque vaya unos segundos por delante.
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
