//! Lectura y escritura de JSON con escritura atómica.

use std::path::Path;

use serde::{Serialize, de::DeserializeOwned};

use crate::{Error, Result};

/// Lee un JSON; `Ok(None)` si el archivo no existe.
pub async fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| Error::json(path.display().to_string(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// Escribe JSON con formato en un temporal del mismo directorio y lo renombra.
pub async fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut bytes =
        serde_json::to_vec_pretty(value).map_err(|e| Error::json(path.display().to_string(), e))?;
    bytes.push(b'\n');
    write_atomic(path, &bytes).await
}

pub async fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| Error::io(dir, e))?;
    let name = path
        .file_name()
        .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
    let tmp = dir.join(format!(
        ".{}.{:08x}.tmp",
        name.to_string_lossy(),
        fastrand::u32(..)
    ));
    let result = async {
        let mut file = tokio::fs::File::create(&tmp)
            .await
            .map_err(|e| Error::io(&tmp, e))?;
        tokio::io::AsyncWriteExt::write_all(&mut file, bytes)
            .await
            .map_err(|e| Error::io(&tmp, e))?;
        file.sync_all().await.map_err(|e| Error::io(&tmp, e))?;
        tokio::fs::rename(&tmp, path)
            .await
            .map_err(|e| Error::io(path, e))
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    result
}

/// Como `write_json`, pero en el hilo actual (para usarla dentro de `blocking`).
pub(crate) fn write_json_std<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut bytes =
        serde_json::to_vec_pretty(value).map_err(|e| Error::json(path.display().to_string(), e))?;
    bytes.push(b'\n');
    write_atomic_std(path, &bytes)
}

/// Como `write_atomic`, pero en el hilo actual y sin crear carpetas (para usarla
/// dentro de `blocking`: una vez empezada, no la corta el cierre del runtime).
pub(crate) fn write_atomic_std(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Error::InvalidPath(path.display().to_string()));
    };
    let tmp = dir.join(format!(
        ".{}.{:08x}.tmp",
        name.to_string_lossy(),
        fastrand::u32(..)
    ));
    let result = (|| {
        let mut file = std::fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
        file.write_all(bytes).map_err(|e| Error::io(&tmp, e))?;
        file.sync_all().map_err(|e| Error::io(&tmp, e))?;
        std::fs::rename(&tmp, path).map_err(|e| Error::io(path, e))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Ejecuta `f` en un hilo bloqueante. Si la tarea se interrumpe (pánico o
/// cancelación) devuelve `Error::InvalidInput("tarea interrumpida: ..")`.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::InvalidInput(format!("tarea interrumpida: {e}")))?
}

/// Segundos desde la época Unix.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Segundos Unix de la fecha de modificación; `None` si no se sabe o es
/// anterior a la época.
pub(crate) fn mtime_secs(meta: &std::fs::Metadata) -> Option<i64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ida_y_vuelta() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/x.json");
        assert!(read_json::<Vec<u32>>(&path).await.unwrap().is_none());
        write_json(&path, &vec![1u32, 2, 3]).await.unwrap();
        assert_eq!(
            read_json::<Vec<u32>>(&path).await.unwrap(),
            Some(vec![1, 2, 3])
        );
        // No quedan temporales.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec!["x.json"]);
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn nombres(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(32))]

        /// Con éxito queda el último contenido y ningún temporal.
        #[test]
        fn escribir_encima_deja_solo_el_ultimo_contenido(
            nombre in "[a-z]{1,8}\\.(json|txt)",
            contenidos in proptest::collection::vec(proptest::collection::vec(proptest::prelude::any::<u8>(), 0..64), 1..4),
        ) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(&nombre);
            rt().block_on(async {
                for c in &contenidos {
                    write_atomic(&path, c).await.unwrap();
                }
            });
            proptest::prop_assert_eq!(std::fs::read(&path).unwrap(), contenidos.last().unwrap().clone());
            proptest::prop_assert_eq!(nombres(dir.path()), vec![nombre]);
        }

        /// Con error (el destino es una carpeta) no queda temporal y lo que
        /// había sigue como estaba.
        #[test]
        fn si_falla_no_deja_temporales(nombre in "[a-z]{1,8}", dato in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..64)) {
            let dir = tempfile::tempdir().unwrap();
            let destino = dir.path().join(&nombre);
            std::fs::create_dir_all(destino.join("dentro")).unwrap();
            let r = rt().block_on(write_atomic(&destino, &dato));
            proptest::prop_assert!(r.is_err());
            proptest::prop_assert_eq!(nombres(dir.path()), vec![nombre]);
            proptest::prop_assert_eq!(nombres(&destino), vec!["dentro".to_owned()]);
        }
    }

    #[tokio::test]
    async fn blocking_devuelve_el_resultado_y_su_error() {
        assert_eq!(blocking(|| Ok(7)).await.unwrap(), 7);
        let e = blocking::<()>(|| Err(Error::InvalidInput("x".into())))
            .await
            .unwrap_err();
        assert_eq!(e.to_string(), Error::InvalidInput("x".into()).to_string());
    }

    #[tokio::test]
    async fn blocking_convierte_el_panico_en_tarea_interrumpida() {
        let e = blocking::<()>(|| panic!("fallo")).await.unwrap_err();
        assert!(matches!(&e, Error::InvalidInput(m) if m.starts_with("tarea interrumpida")));
    }

    #[test]
    fn mtime_de_un_archivo_recien_escrito() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"x").unwrap();
        let mtime = mtime_secs(&std::fs::metadata(&path).unwrap()).unwrap();
        assert!((mtime - now_secs()).abs() < 60);
    }
}
