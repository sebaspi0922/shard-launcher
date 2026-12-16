//! Arnés común de los tests unitarios de lcore (solo se compila en test).
//!
//! Aquí viven las ayudas que antes se copiaban en cada módulo: un `Core`
//! sin red ni llavero real, una instancia vainilla para colgar pruebas, el
//! SHA-1 en hexadecimal, un zip en memoria y un JSON de versión de los fixtures.
//! Las variantes que difieren por algo con sentido (carpeta de datos propia,
//! política de reintentos, reloj adelantado) se quedan en su módulo.

use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::launcher::{Core, Options};
use crate::meta::VersionInfo;
use crate::net::RetryPolicy;
use crate::secrets::MemoryStore;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Un `Core` sin conexión, con los datos en `dir` y el llavero en memoria.
pub(crate) async fn core(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Crea una instancia vainilla 1.21 con ese nombre y devuelve su id.
pub(crate) async fn instance(core: &Core, name: &str) -> String {
    core.create_instance(NewInstance {
        name: name.into(),
        game: GameVersion {
            mc: "1.21".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        },
    })
    .await
    .unwrap()
    .id
}

/// Como [`core`], pero con los datos en `dir/datos`, la red según `offline` y
/// un solo intento por petición (los tests de descargas fallan sin esperar).
pub(crate) async fn core_un_intento(dir: &Path, offline: bool) -> Core {
    Core::open(Options {
        data_dir: Some(dir.join("datos")),
        offline,
        secrets: Some(Arc::new(MemoryStore::default())),
        retry: Some(RetryPolicy {
            max_attempts: 1,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        }),
        ..Options::default()
    })
    .await
    .unwrap()
}

/// El SHA-1 de `data` en hexadecimal minúscula.
pub(crate) fn sha1_hex(data: &[u8]) -> String {
    hex::encode(<sha1::Sha1 as sha1::Digest>::digest(data))
}

/// Un zip en memoria con esas entradas (nombre, contenido), sin permisos.
pub(crate) fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        // Fecha fija: con la de ahora, dos llamadas en segundos distintos dan
        // bytes (y hashes) distintos.
        let options =
            zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    buf.into_inner()
}

/// Lee un JSON de versión de `core/tests/fixtures/<path>`.
pub(crate) fn load(path: &str) -> VersionInfo {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/{path}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Contrato del bus: cada `task_id` que emitió `Progress` termina con
/// exactamente un `TaskFinished`, y con `ok == esperado_ok`. Devuelve los
/// `task_id` con progreso; el `Err` dice qué tarea quedó mal cerrada.
pub(crate) fn tareas_bien_cerradas(
    eventos: &[crate::events::Event],
    esperado_ok: bool,
) -> Result<Vec<u64>, String> {
    use crate::events::Event;
    let mut con_progreso = Vec::new();
    for e in eventos {
        if let Event::Progress { task_id, .. } = e
            && !con_progreso.contains(task_id)
        {
            con_progreso.push(*task_id);
        }
    }
    for id in &con_progreso {
        let cierres: Vec<bool> = eventos
            .iter()
            .filter_map(|e| match e {
                Event::TaskFinished { task_id, ok, .. } if task_id == id => Some(*ok),
                _ => None,
            })
            .collect();
        if cierres != [esperado_ok] {
            return Err(format!(
                "tarea {id}: cierres {cierres:?}, se esperaba uno solo con ok={esperado_ok}"
            ));
        }
    }
    Ok(con_progreso)
}

/// Lo que haya en el receptor ahora mismo.
pub(crate) fn vaciar(
    rx: &mut tokio::sync::broadcast::Receiver<crate::events::Event>,
) -> Vec<crate::events::Event> {
    let mut v = Vec::new();
    while let Ok(e) = rx.try_recv() {
        v.push(e);
    }
    v
}

/// Suelta `fut` a la `k`-ésima consulta si aún no ha terminado (la interfaz que
/// cancela). `None` si se soltó, `Some` con su resultado si acabó antes.
pub(crate) async fn hasta_k_consultas<F: std::future::Future>(
    fut: F,
    k: usize,
) -> Option<F::Output> {
    let mut fut = Box::pin(fut);
    let mut quedan = k;
    std::future::poll_fn(move |cx| {
        if quedan == 0 {
            return std::task::Poll::Ready(None);
        }
        quedan -= 1;
        fut.as_mut().poll(cx).map(Some)
    })
    .await
}

#[test]
fn los_zips_de_prueba_no_dependen_de_la_hora() {
    let bytes = zip_bytes(&[("a.txt", b"hola")]);
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(
        zip.by_index(0).unwrap().last_modified(),
        Some(zip::DateTime::default())
    );
}
