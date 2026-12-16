//! Arnés común de los tests unitarios de lcore (solo se compila en test).
//!
//! Aquí viven las ayudas que antes se copiaban en cada módulo: un `Core`
//! sin red ni llavero real y una instancia vainilla para colgar pruebas.
//! Las variantes que difieren por algo con sentido (carpeta de datos propia,
//! política de reintentos, reloj adelantado) se quedan en su módulo.

use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::launcher::{Core, Options};
use crate::net::RetryPolicy;
use crate::secrets::MemoryStore;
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
