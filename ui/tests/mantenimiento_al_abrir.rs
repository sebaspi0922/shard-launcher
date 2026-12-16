//! Mantenimiento al abrir la app (#238, C09): en Slint nadie arrancaba el
//! planificador de backups automáticos ni la caducidad de la papelera (solo lo
//! hacía `start` del bridge de Flutter). Se prueba `Backend::programar_mantenimiento`
//! con un núcleo real en una carpeta temporal: con el ajuste de la instancia
//! encendido hace su copia automática, con él apagado no; lo caducado de la
//! papelera se purga y lo reciente se queda; y programarlo vuelve al instante,
//! sin esperar a nada. Sin cubrir: la llamada de `main.rs`
//! (`schedule_maintenance`) ni la espera real de 5 s.

use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::instance::{BackupSettings, GameVersion, LoaderKind, NewInstance};
use lcore::{Core, Options};
use shard_ui::backend::Backend;

/// 30 días: lo que aguanta la papelera (`TRASH_RETENTION_SECS`).
const RETENCION: i64 = 30 * 24 * 3600;

fn ahora() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn abrir(dir: &std::path::Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        offline: true,
        secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
        ..Default::default()
    })
    .await
    .unwrap()
}

async fn nueva(core: &Core, nombre: &str, backups_auto: bool) -> String {
    let id = core
        .create_instance(NewInstance {
            name: nombre.into(),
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
            auto: backups_auto,
            interval_hours: None,
            max_count: None,
            extra: Default::default(),
        },
    )
    .await
    .unwrap();
    id
}

/// Espera (hasta 20 s) a que `cond` se cumpla.
async fn esperar<F, Fut>(mut cond: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let limite = Instant::now() + Duration::from_secs(20);
    while Instant::now() < limite {
        if cond().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

/// Una instancia con backups automáticos hace su copia; otra con el ajuste
/// apagado, ninguna.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_ajuste_decide_si_hay_backups_automaticos() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let con = nueva(&core, "Con backups", true).await;
    let sin = nueva(&core, "Sin backups", false).await;
    let backend = Backend::new(core.clone(), tokio::runtime::Handle::current());

    backend.programar_mantenimiento(Duration::ZERO, Duration::from_secs(3600));

    // El zip llega a disco un momento antes que su entrada en backups.json, y
    // mientras tanto el listado lo da como manual: se espera a la entrada.
    let hecha = esperar(|| async {
        let lista = core.list_backups(&con).await.unwrap();
        lista.first().is_some_and(|b| b.automatic)
    })
    .await;
    assert!(
        hecha,
        "la instancia con backups automáticos no tiene copia automática"
    );
    // Con la de `con` ya hecha, la pasada del planificador ya acabó para `sin`.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(core.list_backups(&sin).await.unwrap().is_empty());
}

/// Lo que lleva más de 30 días en la papelera se borra al abrir; lo reciente, no.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn la_papelera_caducada_se_purga_al_abrir() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let vieja = nueva(&core, "Vieja", false).await;
    let reciente = nueva(&core, "Reciente", false).await;
    let t = core.delete_instance(&vieja).await.unwrap();
    core.delete_instance(&reciente).await.unwrap();
    let papelera = core.paths().trash_dir();
    let caducada = papelera.join(format!("{vieja}__{}", ahora() - RETENCION - 60));
    std::fs::rename(papelera.join(&t.trash_id), &caducada).unwrap();
    let backend = Backend::new(core.clone(), tokio::runtime::Handle::current());

    backend.programar_mantenimiento(Duration::ZERO, Duration::from_secs(3600));

    assert!(
        esperar(|| async { !caducada.exists() }).await,
        "la caducada sigue en la papelera"
    );
    let quedan = core.list_trash().await.unwrap();
    assert_eq!(quedan.len(), 1);
    assert_eq!(quedan[0].instance.id, reciente);
}

/// Programarlo no espera a nada: vuelve al instante y, mientras dura la
/// espera, no toca ni la papelera ni los backups.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn programarlo_no_bloquea_el_arranque() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir(dir.path()).await;
    let id = nueva(&core, "Con backups", true).await;
    let backend = Backend::new(core.clone(), tokio::runtime::Handle::current());

    let t0 = Instant::now();
    backend.programar_mantenimiento(Duration::from_secs(3600), Duration::from_secs(3600));
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "tardó {:?}",
        t0.elapsed()
    );

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(core.list_backups(&id).await.unwrap().is_empty());
}
