//! Reading and writing JSON with atomic writes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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
    // If the future is dropped halfway, the guard deletes the `.tmp`. The file is created here,
    // without `.await`: with `tokio::fs::File::create` a drop while the pool was creating it
    // deleted before it existed (the same as in `download`).
    let guard = BorraAlSoltar(tmp.clone());
    async {
        let file = std::fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
        let mut file = tokio::fs::File::from_std(file);
        tokio::io::AsyncWriteExt::write_all(&mut file, bytes)
            .await
            .map_err(|e| Error::io(&tmp, e))?;
        // `write_all` returns before the disk has answered, and `sync_all` hides that error (a
        // full disk): only `flush` gives it, and without it a cut file would replace the good one.
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .map_err(|e| Error::io(&tmp, e))?;
        file.sync_all().await.map_err(|e| Error::io(&tmp, e))?;
        rename_guarded(guard, path).await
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

/// Renames the file of `guard` to `to` on a blocking thread. If the future is dropped before that
/// thread begins, the file is deleted there and then and nothing is renamed; if it had begun, the
/// drop waits for it. So nothing is left for later, when whoever cancelled has already cleaned up,
/// and nobody deletes the file meanwhile: Windows opens a file by its name and then deletes what
/// it opened, and renamed in between, `to` was the one deleted.
pub(crate) async fn rename_guarded(guard: BorraAlSoltar, to: &Path) -> Result<()> {
    let pending = PendingRename(Arc::new(Mutex::new(Some(guard))));
    let (turn, to) = (pending.0.clone(), to.to_owned());
    blocking(move || {
        let mut turn = turn.lock().unwrap_or_else(|e| e.into_inner());
        // Taken by the drop: nobody is waiting for the answer.
        let Some(guard) = turn.take() else {
            return Ok(());
        };
        #[cfg(test)]
        crate::testutil::pause_rename(&to);
        let renamed = std::fs::rename(&guard.0, &to).map_err(|e| Error::io(&to, e));
        // Still in its turn.
        drop(guard);
        renamed
    })
    .await
}

/// The file of [`rename_guarded`], until its thread takes it. Dropping this deletes it.
struct PendingRename(Arc<Mutex<Option<BorraAlSoltar>>>);

impl Drop for PendingRename {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// `fs::copy` that never leaves a half-written `to`: it copies to a `.part` next to it and
/// renames. To use inside `blocking`.
pub(crate) fn copy_whole(from: &Path, to: &Path) -> std::io::Result<u64> {
    // Without the name of `to`: a long one would not fit with the ending. What an app that dies
    // leaves is swept with the `.part` files of the downloads.
    let part = crate::download::part_path(&to.with_file_name("copy"));
    let _guard = BorraAlSoltar(part.clone());
    let size = std::fs::copy(from, &part)?;
    std::fs::rename(&part, to)?;
    Ok(size)
}

/// Creates the symbolic link `link` to `target`; Windows tells apart the ones to a folder.
#[cfg(unix)]
pub(crate) fn make_link(target: &Path, link: &Path, _to_dir: bool) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub(crate) fn make_link(target: &Path, link: &Path, to_dir: bool) -> std::io::Result<()> {
    if to_dir {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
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

/// The folders that [`sync_tree`] was asked for.
#[cfg(test)]
pub(crate) static SYNCED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Waits until every file under `dir` is on the disk, with a few threads: one by one, thousands
/// of small files take several times longer. It does not follow symbolic links. A file that
/// cannot be opened (an antivirus has it) is left to the system: it is whole, only not flushed.
pub(crate) fn sync_tree(dir: &Path) -> Result<()> {
    #[cfg(test)]
    SYNCED.lock().unwrap().push(dir.to_owned());
    let (mut files, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| Error::io(&d, e))? {
            let e = e.map_err(|e| Error::io(&d, e))?;
            let kind = e.file_type().map_err(|err| Error::io(e.path(), err))?;
            if kind.is_dir() {
                dirs.push(e.path());
            } else if kind.is_file() {
                files.push(e.path());
            }
        }
    }
    let files = std::sync::Mutex::new(files.into_iter());
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    loop {
                        let next = files.lock().unwrap().next();
                        let Some(path) = next else { return Ok(()) };
                        // Windows only flushes a file opened for writing.
                        match std::fs::OpenOptions::new().write(true).open(&path) {
                            Ok(file) => sync_file(&file).map_err(|e| Error::io(&path, e))?,
                            Err(e) => tracing::warn!(error = %Error::io(&path, e), "not flushed"),
                        }
                    }
                })
            })
            .collect();
        threads
            .into_iter()
            .try_for_each(|t| t.join().expect("sync thread"))
    })
}

/// Waits until what was created or renamed in `dir` is on the disk: each disk saves on its own, and
/// after a power cut the deletion on one could be there without the move on the other. Not every
/// system can do it.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    #[cfg(not(unix))]
    let _ = dir;
}

fn sync_file(file: &std::fs::File) -> std::io::Result<()> {
    // `sync_all` also empties the disk's own cache on macOS, too slow for every file: the
    // `instance.json` that is written last does it for all of them.
    #[cfg(target_vendor = "apple")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor belongs to `file`, which is still open.
        if unsafe { libc::fsync(file.as_raw_fd()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(target_vendor = "apple"))]
    file.sync_all()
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

/// Path of this program, to open it again. If its package was updated with Shard open, Linux
/// says `<path> (deleted)`: the new version is at `<path>`.
pub fn own_exe() -> std::io::Result<PathBuf> {
    Ok(without_deleted(std::env::current_exe()?))
}

fn without_deleted(exe: PathBuf) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        if let Some(path) = exe.as_os_str().as_bytes().strip_suffix(b" (deleted)")
            && !exe.exists()
        {
            return PathBuf::from(std::ffi::OsStr::from_bytes(path));
        }
    }
    exe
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

    #[test]
    fn sync_tree_goes_through_every_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        assert!(sync_tree(&root).is_err());
        for i in 0..40 {
            let d = root.join(format!("{}/{}", i % 5, i % 3));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("{i}.txt")), "x").unwrap();
        }
        sync_tree(&root).unwrap();
    }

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

    /// Dropped at any wait, the last one being the one of its `rename`, the write changes nothing,
    /// not even later, and leaves no `.tmp`.
    #[test]
    fn a_write_dropped_before_it_renames_changes_nothing() {
        for n in 1..=40 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("x.json");
            std::fs::write(&path, b"old").unwrap();
            let mut waits = 0;
            let ended =
                crate::testutil::drop_before_the_pool_starts(write_atomic(&path, b"new"), || {
                    waits += 1;
                    waits == n
                });
            assert_eq!(nombres(dir.path()), ["x.json"], "dropped at wait {n}");
            let left = std::fs::read_to_string(&path).unwrap();
            if let Some(r) = ended {
                r.unwrap();
                assert_eq!(left, "new");
                assert!(n > 1, "it never waited");
                return;
            }
            assert_eq!(left, "old", "dropped at wait {n}");
        }
        panic!("no write ended in 40 waits");
    }

    /// Dropped in the middle of its `rename`, the write lands, and it has ended when the drop
    /// returns. Nobody deletes the `.tmp` meanwhile: on Windows that lost the destination too.
    #[test]
    fn a_write_dropped_while_it_renames_still_lands() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.json");
        std::fs::write(&path, b"old").unwrap();
        let (left, names) =
            crate::testutil::drop_during_its_rename(write_atomic(&path, b"new"), &path, || {
                (std::fs::read_to_string(&path).unwrap(), nombres(dir.path()))
            });
        assert_eq!(left, "new");
        assert_eq!(names, ["x.json"]);
    }

    /// Set in the child process of `a_full_disk_keeps_the_previous_file`: the file to write over.
    #[cfg(unix)]
    const FULL_DISK: &str = "SHARD_TEST_FULL_DISK";

    /// With no room for the new content, the write fails and the old file stays whole. The full
    /// disk is a file size limit, which is for the whole process: it is set in a child one.
    #[cfg(unix)]
    #[test]
    fn a_full_disk_keeps_the_previous_file() {
        if let Some(path) = std::env::var_os(FULL_DISK).map(PathBuf::from) {
            let limit = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            // SAFETY: this process only runs this test. Without the handler, the system kills
            // whoever goes over the limit instead of failing the write.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            let r = rt().block_on(write_json(&path, &vec!["new"; 100]));
            let left = std::fs::read_to_string(&path).unwrap();
            assert_eq!(left, "\"old\"", "the write returned {r:?}");
            assert!(r.is_err());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "\"old\"").unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "fsutil::tests::a_full_disk_keeps_the_previous_file",
            ])
            .env(FULL_DISK, &path)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        // "1 passed": with another name the child would run nothing and also succeed.
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        assert_eq!(nombres(dir.path()), ["settings.json"]);
    }
}
