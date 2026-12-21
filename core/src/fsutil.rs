//! Reading and writing JSON with atomic writes.

use std::path::{Path, PathBuf};

use serde::{Serialize, de::DeserializeOwned};

use crate::{Error, Result};

/// Reads a JSON; `Ok(None)` if the file does not exist.
pub async fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| Error::json(path.display().to_string(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// Writes formatted JSON to a temporary file in the same directory and renames it.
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
    // If the future is dropped halfway, the guard deletes the `.tmp`; after the `rename` it
    // no longer exists. The file is created here, without `.await`: with
    // `tokio::fs::File::create` a drop while the pool was creating it deleted before it
    // existed (the same as in `download`).
    let _guard = BorraAlSoltar(tmp.clone());
    async {
        let file = std::fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
        let mut file = tokio::fs::File::from_std(file);
        tokio::io::AsyncWriteExt::write_all(&mut file, bytes)
            .await
            .map_err(|e| Error::io(&tmp, e))?;
        file.sync_all().await.map_err(|e| Error::io(&tmp, e))?;
        tokio::fs::rename(&tmp, path)
            .await
            .map_err(|e| Error::io(path, e))
    }
    .await
}

/// Deletes the file when dropped, whether the work failed or its future was dropped
/// halfway. Once the file has been renamed it no longer exists and it does nothing.
pub(crate) struct BorraAlSoltar(pub(crate) PathBuf);

impl Drop for BorraAlSoltar {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Like `write_json`, but on the current thread (to use inside `blocking`).
pub(crate) fn write_json_std<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut bytes =
        serde_json::to_vec_pretty(value).map_err(|e| Error::json(path.display().to_string(), e))?;
    bytes.push(b'\n');
    write_atomic_std(path, &bytes)
}

/// Like `write_atomic`, but on the current thread and without creating folders (to use
/// inside `blocking`: once started, the runtime shutdown does not cut it).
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

/// Runs `f` on a blocking thread. If the task is interrupted (panic or cancellation)
/// it returns `Error::InvalidInput("tarea interrumpida: ..")`.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::InvalidInput(format!("task interrupted: {e}")))?
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Unix seconds of the modification date; `None` if unknown or earlier than the epoch.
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

        /// On success the latest content remains and no temporary file.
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

        /// On error (the destination is a folder) no temporary file remains and what was there
        /// stays as it was.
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
        assert!(matches!(&e, Error::InvalidInput(m) if m.starts_with("task interrupted")));
    }

    #[test]
    fn mtime_de_un_archivo_recien_escrito() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"x").unwrap();
        let mtime = mtime_secs(&std::fs::metadata(&path).unwrap()).unwrap();
        assert!((mtime - now_secs()).abs() < 60);
    }

    /// Dropping `write_atomic` at any of its waiting points (its future is dropped after
    /// `n` polls) leaves no `.tmp`: the destination is either the old file or the new one.
    #[test]
    fn soltar_write_atomic_a_medias_no_deja_temporales() {
        use std::future::Future;
        use std::pin::pin;
        use std::task::Poll;

        let mut terminadas = 0;
        for n in 1..=40u32 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("x.json");
            std::fs::write(&path, b"viejo").unwrap();
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let acabo = rt.block_on(async {
                let mut fut = pin!(write_atomic(&path, b"nuevo"));
                let mut sondeos = 0;
                std::future::poll_fn(|cx| {
                    sondeos += 1;
                    match fut.as_mut().poll(cx) {
                        Poll::Ready(r) => Poll::Ready(Some(r)),
                        Poll::Pending if sondeos >= n => Poll::Ready(None),
                        Poll::Pending => Poll::Pending,
                    }
                })
                .await
            });
            // What the blocking pool still had in hand finishes before looking.
            rt.shutdown_timeout(std::time::Duration::from_secs(10));
            if let Some(r) = acabo {
                r.unwrap();
                terminadas += 1;
            }
            let restos: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n != "x.json")
                .collect();
            assert_eq!(restos, Vec::<String>::new(), "soltado en el sondeo {n}");
            let hay = std::fs::read(&path).unwrap();
            assert!(hay == b"viejo" || hay == b"nuevo", "sondeo {n}: {hay:?}");
        }
        assert!(
            terminadas > 0,
            "ninguna escritura llegó a terminar en 40 sondeos"
        );
    }
}
