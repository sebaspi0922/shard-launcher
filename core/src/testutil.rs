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
        for (name, data) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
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
