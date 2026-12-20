//! SHA-1 of the installed content files, with an in-memory and on-disk cache.
//!
//! Opening the Content tab asks for the SHA-1 of each jar (icons, new versions) and until
//! now everything was reread on each open. Here the hash of each file is remembered while it
//! does not change, and what is missing is computed in parallel (with one cap common to all
//! requests, without some waiting for others: what two ask for at the same time is read
//! only once). The result is always the SHA-1 of the file's current content: the cache is
//! only valid if the canonical path, the size, the modification time in nanoseconds, the
//! file identifier (inode on Unix, file index on Windows) and (on Unix) the change time all
//! match; and the hash of a file touched less than [`MARGEN_RECIENTE`] ago is not stored (a
//! low-resolution date would not tell a second write of the same size apart, nor one that
//! arrives while it is being read).
//!
//! Known limit: a file whose content changes without anything that is looked at changing is
//! not noticed. Deleting a jar and creating another with the same name, size and date (or
//! replacing it with a `rename`) is betrayed by the file identifier, also on Windows. What
//! is not seen on Windows is rewriting the jar in place with the same size and restoring the
//! same date (`cp -p`, dates from a zip): there the identifier is the same and the standard
//! library does not give the metadata change time. On Unix that time (`ctime`) is looked at;
//! the system sets it on write and it cannot be restored by hand. So that such a failure is
//! not stored, [`Core::sha1_fresco`] always reads from disk (identifying files uses it,
//! because it persists the hash in `content.json`). The usual case, copying or updating a
//! jar, changes at least the date.
//!
//! What is remembered is also saved in `<datos>/cache/content-hashes.json` (with the same
//! stamp for each file) so that the first Content open after starting the app does not reread
//! the jars that did not change: it is loaded the first time a hash is requested and written
//! in the background, atomically, without making the requester wait. A missing, corrupt,
//! other-format file or one with malformed entries only makes it compute as before, with no
//! error. Across sessions the Windows limit above weighs somewhat more (a closed app is time
//! in which jars can be changed without anyone looking at them), but what comes out of here
//! only looks for icons and new versions: what `content.json` stores is always read from
//! disk ([`Core::sha1_fresco`]).
//! If two processes write at the same time the last one wins; what is lost is recomputed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, OnceCell, Semaphore};
use tokio::task::JoinSet;

use super::manage::{InstalledContent, disk_path};
use crate::Result;
use crate::download::sha1_file;
use crate::fsutil::{blocking, write_atomic_std};
use crate::launcher::Core;

/// A file touched less than this ago is not stored in the cache.
const MARGEN_RECIENTE: Duration = Duration::from_secs(2);
/// Cap on remembered files; when exceeded it is emptied (it rebuilds itself).
const MAX_ENTRADAS: usize = 20_000;
/// Files read at the same time, at most.
const MAX_PARALELO: usize = 8;

/// What identifies a version of the file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sello {
    ruta: PathBuf,
    len: u64,
    mtime_ns: u128,
    /// File identifier: the inode (Unix) or the file index (Windows). It changes when deleting
    /// and creating another or replacing it with a `rename`, even if the name, size and date are
    /// the same.
    inodo: Option<u64>,
    /// Metadata change time (`ctime`, ns; Unix only): it moves with every write even if the
    /// modification date is restored.
    cambio_ns: Option<u128>,
}

impl Sello {
    /// `None` if it cannot be known (the caller computes the hash without cache).
    fn de(ruta: &Path) -> Option<Self> {
        let ruta = std::fs::canonicalize(ruta).ok()?;
        // The file is opened (and the open file's data is looked at): if it cannot be read there is
        // no stamp, and the hash is requested from the disk to give the same error as always
        // instead of a remembered one.
        let archivo = std::fs::File::open(&ruta).ok()?;
        let meta = archivo.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let mtime_ns = meta
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        #[cfg(unix)]
        let (inodo, cambio_ns) = {
            use std::os::unix::fs::MetadataExt;
            let seg = u128::try_from(meta.ctime()).ok()?;
            let nseg = u128::try_from(meta.ctime_nsec()).ok()?;
            (Some(meta.ino()), Some(seg * 1_000_000_000 + nseg))
        };
        #[cfg(windows)]
        let (inodo, cambio_ns) = (indice_de_archivo(&archivo), None);
        #[cfg(not(any(unix, windows)))]
        let (inodo, cambio_ns) = (None, None);
        Some(Self {
            ruta,
            len: meta.len(),
            mtime_ns,
            inodo,
            cambio_ns,
        })
    }

    /// This stamp can be trusted to remember a hash: the more recent of the two dates
    /// (modification and change) is already past the margin.
    fn es_estable(&self, ahora_ns: u128) -> bool {
        fecha_estable(self.mtime_ns.max(self.cambio_ns.unwrap_or(0)), ahora_ns)
    }
}

/// Windows file index (the equivalent of the inode) of the open file; `None` if the file
/// system does not give it (some network shares return it as zero). With the canonical path
/// already fixed, the volume is not needed.
#[cfg(windows)]
fn indice_de_archivo(archivo: &std::fs::File) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle belongs to `archivo`, which stays open during the call, and `info` is
    // a valid output structure that the call fills in.
    let bien = unsafe { GetFileInformationByHandle(archivo.as_raw_handle(), &mut info) };
    let indice = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    (bien != 0 && indice != 0).then_some(indice)
}

/// A modification date (ns since the epoch) is good for remembering the hash if it is
/// earlier than `ahora` by at least [`MARGEN_RECIENTE`]; a future one is not.
fn fecha_estable(mtime_ns: u128, ahora_ns: u128) -> bool {
    ahora_ns
        .checked_sub(mtime_ns)
        .is_some_and(|edad| edad >= MARGEN_RECIENTE.as_nanos())
}

/// Version of the `content-hashes.json` format; another one is ignored.
const VERSION_ARCHIVO: u32 = 1;

/// Contenido de `content-hashes.json`.
#[derive(Serialize, Deserialize)]
struct Archivo {
    version: u32,
    entradas: Vec<Entrada>,
}

/// A remembered file, as it goes to disk.
#[derive(Serialize, Deserialize)]
struct Entrada {
    ruta: String,
    len: u64,
    mtime_ns: u128,
    #[serde(default)]
    inodo: Option<u64>,
    #[serde(default)]
    cambio_ns: Option<u128>,
    sha1: String,
}

impl Entrada {
    /// `None` if the path is not UTF-8 (it is not stored; it will be recomputed).
    fn de(sello: &Sello, sha1: &str) -> Option<Self> {
        Some(Self {
            ruta: sello.ruta.to_str()?.to_owned(),
            len: sello.len,
            mtime_ns: sello.mtime_ns,
            inodo: sello.inodo,
            cambio_ns: sello.cambio_ns,
            sha1: sha1.to_owned(),
        })
    }

    /// `None` if the hash does not look like a SHA-1.
    fn a_sello(self) -> Option<(Sello, String)> {
        let valido = self.sha1.len() == 40 && self.sha1.bytes().all(|b| b.is_ascii_hexdigit());
        valido.then(|| {
            let sello = Sello {
                ruta: PathBuf::from(self.ruta),
                len: self.len,
                mtime_ns: self.mtime_ns,
                inodo: self.inodo,
                cambio_ns: self.cambio_ns,
            };
            (sello, self.sha1.to_ascii_lowercase())
        })
    }
}

/// What a previous session left; empty if there is no file or it is not usable.
fn leer_archivo(ruta: &Path) -> Vec<(Sello, String)> {
    let bytes = match std::fs::read(ruta) {
        Ok(b) => b,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::debug!(error = %e, "could not read the SHA-1 cache");
            }
            return Vec::new();
        }
    };
    match serde_json::from_slice::<Archivo>(&bytes) {
        Ok(a) if a.version == VERSION_ARCHIVO => a
            .entradas
            .into_iter()
            .take(MAX_ENTRADAS)
            .filter_map(Entrada::a_sello)
            .collect(),
        Ok(a) => {
            tracing::debug!(version = a.version, "SHA-1 cache from another version");
            Vec::new()
        }
        Err(e) => {
            tracing::debug!(error = %e, "unreadable SHA-1 cache");
            Vec::new()
        }
    }
}

/// The cache file with what is remembered, without what no longer exists (deleted instances
/// do not leave garbage forever) and in a stable order.
fn serializar(recordado: Vec<(Sello, String)>) -> Result<Vec<u8>> {
    let mut entradas: Vec<Entrada> = recordado
        .iter()
        .filter(|(s, _)| std::fs::symlink_metadata(&s.ruta).is_ok())
        .filter_map(|(s, h)| Entrada::de(s, h))
        .collect();
    entradas.sort_by(|a, b| a.ruta.cmp(&b.ruta));
    let archivo = Archivo {
        version: VERSION_ARCHIVO,
        entradas,
    };
    serde_json::to_vec(&archivo).map_err(|e| crate::Error::json("content-hashes.json", e))
}

/// A read in progress, which those asking for the same file join.
type Celda = Arc<OnceCell<Option<String>>>;

/// SHA-1 cache per file; it lives in the [`Core`].
pub(crate) struct HashCache {
    hashes: std::sync::Mutex<HashMap<PathBuf, (Sello, String)>>,
    /// Reads in progress by canonical path: whoever asks for a file that is already being read
    /// waits for that result instead of reading it again, without blocking whoever asks for
    /// other files.
    en_curso: std::sync::Mutex<HashMap<PathBuf, (Sello, Celda)>>,
    /// Simultaneous reads, for all the requests together.
    permisos: Semaphore,
    /// `<datos>/cache/content-hashes.json`.
    archivo: PathBuf,
    /// It is loaded from disk only once, on first use.
    cargado: OnceCell<()>,
    /// There is something new to write.
    sucio: std::sync::atomic::AtomicBool,
    /// There is a task writing (at most one); it is looked at together with `sucio`.
    escribiendo: std::sync::Mutex<bool>,
    /// Signals that the write task finished (for tests).
    reposo: Notify,
    /// Files actually read (to check in tests that they are not repeated).
    #[cfg(test)]
    leidos: std::sync::atomic::AtomicUsize,
    /// How far the clock is moved forward in tests (ns): freshly written files have a `ctime` of
    /// now, and this way they become "old" without waiting.
    #[cfg(test)]
    adelanto_ns: std::sync::atomic::AtomicU64,
}

impl HashCache {
    /// Empty cache that stores what is remembered in `archivo`.
    pub(crate) fn new(archivo: PathBuf) -> Self {
        Self {
            hashes: std::sync::Mutex::default(),
            en_curso: std::sync::Mutex::default(),
            permisos: Semaphore::new(
                std::thread::available_parallelism()
                    .map_or(4, usize::from)
                    .min(MAX_PARALELO),
            ),
            archivo,
            cargado: OnceCell::new(),
            sucio: std::sync::atomic::AtomicBool::new(false),
            escribiendo: std::sync::Mutex::new(false),
            reposo: Notify::new(),
            #[cfg(test)]
            leidos: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            adelanto_ns: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

/// When the write task ends (or is cancelled) it stops counting as active.
struct FinEscritura<'a>(&'a HashCache);

impl Drop for FinEscritura<'_> {
    fn drop(&mut self) {
        *self.0.escribiendo.lock().unwrap_or_else(|e| e.into_inner()) = false;
        self.0.reposo.notify_waiters();
    }
}

/// Removes the read in progress when it ends (or is cancelled).
struct Salida<'a> {
    cache: &'a HashCache,
    ruta: PathBuf,
    celda: Celda,
}

impl Drop for Salida<'_> {
    fn drop(&mut self) {
        let mut en_curso = self
            .cache
            .en_curso
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if en_curso
            .get(&self.ruta)
            .is_some_and(|(_, c)| Arc::ptr_eq(c, &self.celda))
        {
            en_curso.remove(&self.ruta);
        }
    }
}

impl HashCache {
    /// Tests only: moves the cache's clock forward (freshly written files have a `ctime` of now;
    /// this way they become old without waiting).
    #[cfg(test)]
    pub(crate) fn adelantar_reloj(&self, d: Duration) {
        self.adelanto_ns.fetch_add(
            u64::try_from(d.as_nanos()).unwrap(),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    /// Tests only: leaves in the cache a (wrong) hash with the file's stamp of now, like a change
    /// that the stamp does not manage to see.
    #[cfg(test)]
    pub(crate) fn envenenar(&self, ruta: &Path, hash: &str) {
        self.guardar(Sello::de(ruta).unwrap(), hash.into());
    }

    /// The time now, in ns since the epoch.
    fn ahora_ns(&self) -> u128 {
        let ahora = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        #[cfg(test)]
        let ahora = ahora + u128::from(self.adelanto_ns.load(std::sync::atomic::Ordering::Relaxed));
        ahora
    }

    fn buscar(&self, sello: &Sello) -> Option<String> {
        let hashes = self.hashes.lock().unwrap_or_else(|e| e.into_inner());
        hashes
            .get(&sello.ruta)
            .filter(|(s, _)| s == sello)
            .map(|(_, h)| h.clone())
    }

    fn guardar(&self, sello: Sello, hash: String) {
        let mut hashes = self.hashes.lock().unwrap_or_else(|e| e.into_inner());
        if hashes
            .get(&sello.ruta)
            .is_some_and(|(s, h)| *s == sello && *h == hash)
        {
            return;
        }
        if hashes.len() >= MAX_ENTRADAS {
            hashes.clear();
        }
        hashes.insert(sello.ruta.clone(), (sello, hash));
        self.sucio.store(true, Ordering::SeqCst);
    }

    /// Adds to what is remembered what a previous session left (only once). What was already
    /// computed in this one takes precedence over what is on disk.
    async fn cargar(&self) {
        self.cargado
            .get_or_init(|| async {
                let archivo = self.archivo.clone();
                let leidas = blocking(move || Ok(leer_archivo(&archivo)))
                    .await
                    .unwrap_or_default();
                let mut hashes = self.hashes.lock().unwrap_or_else(|e| e.into_inner());
                for (sello, hash) in leidas {
                    hashes.entry(sello.ruta.clone()).or_insert((sello, hash));
                }
            })
            .await;
    }

    /// Writes what is remembered while there is something new; it is called by the single write
    /// task (see [`Core::programar_escritura`]).
    async fn escribir_pendiente(&self) {
        // If the task is cancelled (the runtime shuts down) it does not stay "writing".
        let _fin = FinEscritura(self);
        loop {
            {
                let mut escribiendo = self.escribiendo.lock().unwrap_or_else(|e| e.into_inner());
                if !self.sucio.swap(false, Ordering::SeqCst) {
                    *escribiendo = false;
                    return;
                }
            }
            let recordado: Vec<(Sello, String)> = self
                .hashes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .cloned()
                .collect();
            let archivo = self.archivo.clone();
            // All in a single blocking thread: once the write has started, the runtime shutdown
            // does not cut it and no stray temporary is left.
            let hecho = blocking(move || {
                let bytes = serializar(recordado)?;
                // Only `cache/`: if the data folder disappeared it is not recreated whole.
                if let Some(dir) = archivo.parent() {
                    match std::fs::create_dir(dir) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(crate::Error::io(dir, e)),
                    }
                }
                write_atomic_std(&archivo, &bytes)
            })
            .await;
            if let Err(e) = hecho {
                tracing::warn!(error = %e, "could not save the SHA-1 cache");
            }
        }
    }

    /// Tests only: waits for the background write to finish.
    #[cfg(test)]
    pub(crate) async fn esperar_escritura(&self) {
        loop {
            let aviso = self.reposo.notified();
            tokio::pin!(aviso);
            aviso.as_mut().enable();
            let activa = *self.escribiendo.lock().unwrap_or_else(|e| e.into_inner());
            if !activa {
                return;
            }
            aviso.await;
        }
    }

    /// It joins the read in progress of this file or opens a new one (and then returns whoever
    /// closes it).
    fn entrar(&self, sello: &Sello) -> (Celda, Option<Salida<'_>>) {
        let mut en_curso = self.en_curso.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((s, celda)) = en_curso.get(&sello.ruta)
            && s == sello
        {
            return (celda.clone(), None);
        }
        let celda = Celda::default();
        en_curso.insert(sello.ruta.clone(), (sello.clone(), celda.clone()));
        let salida = Salida {
            cache: self,
            ruta: sello.ruta.clone(),
            celda: celda.clone(),
        };
        (celda, Some(salida))
    }

    /// Actually reads the file, `MAX_PARALELO` at a time at most.
    async fn leer(&self, ruta: &Path) -> Result<String> {
        // The semaphore is never closed: `acquire` only fails if it is closed.
        let _permiso = self.permisos.acquire().await;
        #[cfg(test)]
        self.leidos
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        sha1_file(ruta).await
    }

    /// Reads the file without looking at what is remembered and leaves the result in the cache
    /// (if the stamp is stable), so it corrects an entry that has gone stale.
    async fn calcular_fresco(&self, ruta: &Path, sello: Option<Sello>) -> Result<String> {
        let hash = self.leer(ruta).await?;
        if let Some(sello) = sello
            && sello.es_estable(self.ahora_ns())
        {
            self.guardar(sello, hash.clone());
        }
        Ok(hash)
    }

    /// The hash of a file that was not in the cache.
    async fn calcular(&self, ruta: &Path, sello: Option<Sello>) -> Result<String> {
        let Some(sello) = sello else {
            return self.leer(ruta).await;
        };
        // Another request may have finished it while this one was waiting.
        if let Some(hash) = self.buscar(&sello) {
            return Ok(hash);
        }
        let (celda, _salida) = self.entrar(&sello);
        let mut propio = None;
        let comun = celda
            .get_or_init(|| async {
                let r = self.leer(ruta).await;
                let hash = r.as_ref().ok().cloned();
                if let Some(h) = &hash {
                    // If it changes while being read, its stamp (made earlier) will no longer
                    // match.
                    if sello.es_estable(self.ahora_ns()) {
                        self.guardar(sello.clone(), h.clone());
                    }
                }
                propio = Some(r);
                hash
            })
            .await;
        match (propio, comun) {
            (Some(r), _) => r,
            (None, Some(hash)) => Ok(hash.clone()),
            // The read it joined failed: it is read here, with its own error.
            (None, None) => self.leer(ruta).await,
        }
    }
}

impl Core {
    /// SHA-1 of each file, in the same order and with the same errors as calling [`sha1_file`]
    /// one by one, but without rereading those that did not change since last time and reading
    /// the others in parallel. Simultaneous requests do not wait for each other: they only share
    /// the read of the files that both ask for.
    pub(crate) async fn sha1_cached(&self, paths: &[PathBuf]) -> Vec<Result<String>> {
        self.sha1_en_paralelo(paths, false).await
    }

    /// Like [`Core::sha1_cached`], but always reads from disk (and leaves what was read in the
    /// cache). For what stores the hash on disk: a cache error must not end up persisted.
    pub(crate) async fn sha1_fresco(&self, paths: &[PathBuf]) -> Vec<Result<String>> {
        self.sha1_en_paralelo(paths, true).await
    }

    /// Launches (if there is not one already) the task that saves what is remembered to disk.
    fn programar_escritura(&self) {
        {
            let mut escribiendo = self
                .inner
                .hashes
                .escribiendo
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *escribiendo {
                return;
            }
            *escribiendo = true;
        }
        let core = self.clone();
        tokio::spawn(async move { core.inner.hashes.escribir_pendiente().await });
    }

    async fn sha1_en_paralelo(&self, paths: &[PathBuf], fresco: bool) -> Vec<Result<String>> {
        let cache = &self.inner.hashes;
        cache.cargar().await;

        let mut out: Vec<Option<Result<String>>> = (0..paths.len()).map(|_| None).collect();
        let mut tareas = JoinSet::new();
        for (i, (ruta, sello)) in sellos(paths).await.into_iter().enumerate() {
            let recordado = if fresco {
                None
            } else {
                sello.as_ref().and_then(|s| cache.buscar(s))
            };
            match recordado {
                Some(hash) => out[i] = Some(Ok(hash)),
                None => {
                    let core = self.clone();
                    tareas.spawn(async move {
                        let cache = &core.inner.hashes;
                        let hash = if fresco {
                            cache.calcular_fresco(&ruta, sello).await
                        } else {
                            cache.calcular(&ruta, sello).await
                        };
                        (i, hash)
                    });
                }
            }
        }
        while let Some(res) = tareas.join_next().await {
            match res {
                Ok((i, hash)) => out[i] = Some(hash),
                // A panic in a task: its slot is filled in below.
                Err(e) => tracing::warn!(error = %e, "SHA-1 task interrupted"),
            }
        }
        drop(tareas);
        if cache.sucio.load(Ordering::SeqCst) {
            self.programar_escritura();
        }

        let mut resultado = Vec::with_capacity(paths.len());
        for (i, r) in out.into_iter().enumerate() {
            resultado.push(match r {
                Some(r) => r,
                // The task did not finish: it is done as before, without cache.
                None => sha1_file(&paths[i]).await,
            });
        }
        resultado
    }
}

impl Core {
    /// The SHA-1 of each content file of the instance, in order, with the first error by
    /// position (invalid path or unreadable file): the same one doing it one by one would give.
    /// Nothing is read beyond an invalid path. `fresco` skips what is remembered (see
    /// [`Core::sha1_fresco`]).
    pub(crate) async fn sha1_de_contenido(
        &self,
        game_dir: &Path,
        archivos: &[InstalledContent],
        fresco: bool,
    ) -> Result<Vec<String>> {
        let mut rutas = Vec::with_capacity(archivos.len());
        let mut error_de_ruta = None;
        for item in archivos {
            match disk_path(game_dir, item.kind, &item.file, item.enabled) {
                Ok(r) => rutas.push(r),
                Err(e) => {
                    error_de_ruta = Some(e);
                    break;
                }
            }
        }
        let hashes = if fresco {
            self.sha1_fresco(&rutas).await
        } else {
            self.sha1_cached(&rutas).await
        };
        let hashes = hashes.into_iter().collect::<Result<Vec<_>>>()?;
        match error_de_ruta {
            Some(e) => Err(e),
            None => Ok(hashes),
        }
    }
}

/// The stamp of each path (a single pass outside the async thread).
async fn sellos(paths: &[PathBuf]) -> Vec<(PathBuf, Option<Sello>)> {
    let copia = paths.to_vec();
    let hecho = blocking(move || {
        Ok(copia
            .into_iter()
            .map(|p| (p.clone(), Sello::de(&p)))
            .collect())
    });
    // If the task fails there are no stamps: everything is computed without cache.
    hecho
        .await
        .unwrap_or_else(|_| paths.iter().map(|p| (p.clone(), None)).collect())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;

    use super::*;
    use crate::Core;
    use crate::content::ContentKind;
    use crate::proptest_util::config;
    use crate::testutil::sha1_hex;

    /// A core whose cache clock runs one hour ahead: the files the tests create (with a `ctime`
    /// of now) already count as old.
    async fn core(dir: &Path) -> Core {
        let core = crate::testutil::core(dir).await;
        core.inner.hashes.adelantar_reloj(Duration::from_secs(3600));
        core
    }

    /// An old date (outside the recent margin) plus `segundos`; the same on each call, so it can
    /// be repeated on two files.
    fn fecha(segundos: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_700_000_000 + segundos)
    }

    fn poner_fecha(ruta: &Path, t: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(ruta)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    /// Writes `datos` and leaves the file with an old date (cacheable).
    fn escribir_viejo(ruta: &Path, datos: &[u8], segundos: u64) {
        std::fs::write(ruta, datos).unwrap();
        poner_fecha(ruta, fecha(segundos));
    }

    fn leidos(core: &Core) -> usize {
        core.inner.hashes.leidos.load(Ordering::Relaxed)
    }

    async fn uno(core: &Core, ruta: &Path) -> Result<String> {
        core.sha1_cached(&[ruta.to_path_buf()]).await.remove(0)
    }

    #[tokio::test]
    async fn da_el_sha1_de_cada_archivo_en_orden_y_el_error_donde_falla() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let (a, b, falta) = (
            dir.path().join("a.jar"),
            dir.path().join("b.jar"),
            dir.path().join("falta.jar"),
        );
        escribir_viejo(&a, b"uno", 0);
        escribir_viejo(&b, b"", 1);
        let r = core
            .sha1_cached(&[
                b.clone(),
                falta.clone(),
                a.clone(),
                dir.path().to_path_buf(),
            ])
            .await;
        assert_eq!(r[0].as_ref().unwrap(), &sha1_hex(b""));
        assert!(r[1].is_err(), "no existe");
        assert_eq!(r[2].as_ref().unwrap(), &sha1_hex(b"uno"));
        assert!(r[3].is_err(), "una carpeta no tiene SHA-1");
        assert_eq!(
            r[1].as_ref().unwrap_err().to_string(),
            sha1_file(&falta).await.unwrap_err().to_string(),
            "el mismo error que sin caché"
        );
        assert!(core.sha1_cached(&[]).await.is_empty());
    }

    #[tokio::test]
    async fn no_vuelve_a_leer_un_archivo_que_no_cambio() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"contenido", 0);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"contenido"));
        assert_eq!(leidos(&core), 1);
        for _ in 0..3 {
            assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"contenido"));
        }
        assert_eq!(leidos(&core), 1, "las siguientes salen de la caché");
    }

    #[test]
    fn la_fecha_solo_es_estable_pasado_el_margen() {
        // With a fixed "now": it does not depend on the wall clock.
        let ahora = 10_000_000_000_000u128;
        let seg = 1_000_000_000u128;
        assert!(!fecha_estable(ahora, ahora), "recién escrito");
        assert!(!fecha_estable(ahora - 19 * seg / 10, ahora), "1,9 s");
        assert!(fecha_estable(ahora - 2 * seg, ahora), "justo el margen");
        assert!(fecha_estable(ahora - 3600 * seg, ahora), "hace una hora");
        assert!(!fecha_estable(ahora + 1, ahora), "un instante en el futuro");
        assert!(
            !fecha_estable(ahora + 3600 * seg, ahora),
            "una hora en el futuro"
        );
        assert!(fecha_estable(0, ahora), "la época");
    }

    #[tokio::test]
    async fn un_archivo_con_fecha_en_el_futuro_no_se_recuerda() {
        // A future date is never stable (this checks that the cache consults `es_estable` when
        // saving). One day ahead: more than the test core's clock offset, whatever the machine's
        // time.
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        let futuro = SystemTime::now() + Duration::from_secs(24 * 3600);
        std::fs::write(&a, b"aaaa").unwrap();
        poner_fecha(&a, futuro);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        std::fs::write(&a, b"bbbb").unwrap();
        poner_fecha(&a, futuro);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"bbbb"));
        assert_eq!(leidos(&core), 2);
    }

    #[tokio::test]
    async fn un_cambio_de_tamano_o_de_fecha_da_el_hash_nuevo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"corto", 0);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"corto"));
        escribir_viejo(&a, b"mas largo", 0);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"mas largo"));
        escribir_viejo(&a, b"mas larga", 7);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"mas larga"));
        assert_eq!(leidos(&core), 3);
    }

    #[tokio::test]
    async fn sustituir_por_otro_archivo_con_el_mismo_tamano_y_fecha_da_el_hash_nuevo() {
        // As when copying a jar keeping its date: another file identifier (inode or index),
        // everything else the same.
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"aaaa", 5);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        let otro = dir.path().join("otro.jar.tmp");
        escribir_viejo(&otro, b"bbbb", 5);
        std::fs::rename(&otro, &a).unwrap();
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"bbbb"));
    }

    /// Rewrites `ruta` in place (same inode) with `datos` and gives it back the earlier
    /// modification date, like `cp -p` or the dates of a zip. It waits for the change time to
    /// advance (the file system clock may move in jumps of several ms).
    #[cfg(unix)]
    fn reescribir_en_el_sitio(ruta: &Path, datos: &[u8], mtime: SystemTime) {
        use std::os::unix::fs::MetadataExt;
        let antes = std::fs::metadata(ruta).unwrap();
        for _ in 0..200 {
            std::fs::write(ruta, datos).unwrap();
            poner_fecha(ruta, mtime);
            let ahora = std::fs::metadata(ruta).unwrap();
            if (ahora.ctime(), ahora.ctime_nsec()) != (antes.ctime(), antes.ctime_nsec()) {
                assert_eq!(ahora.ino(), antes.ino(), "en el sitio");
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("la fecha de cambio no avanza");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reescribir_en_el_sitio_restaurando_la_fecha_da_el_hash_nuevo() {
        // Same inode, same size and same modification date: only the change time betrays the write.
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"aaaa", 5);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        assert_eq!(leidos(&core), 1, "sin cambios sale de la caché");
        reescribir_en_el_sitio(&a, b"bbbb", fecha(5));
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"bbbb"));
    }

    #[test]
    fn la_fecha_de_cambio_reciente_tambien_cuenta_para_la_estabilidad() {
        // Old modification date but change from a moment ago (as after restoring the date by hand):
        // it is not remembered until the margin has passed.
        let ahora = 10_000_000_000_000u128;
        let seg = 1_000_000_000u128;
        let sello = |cambio_ns| Sello {
            ruta: PathBuf::from("a.jar"),
            len: 4,
            mtime_ns: ahora - 3600 * seg,
            inodo: None,
            cambio_ns,
        };
        assert!(
            sello(None).es_estable(ahora),
            "sin fecha de cambio (Windows)"
        );
        assert!(sello(Some(ahora - 3 * seg)).es_estable(ahora));
        assert!(!sello(Some(ahora - seg)).es_estable(ahora));
        assert!(!sello(Some(ahora)).es_estable(ahora));
    }

    #[tokio::test]
    async fn lo_fresco_lee_siempre_y_corrige_una_entrada_vieja() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"aaaa", 5);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        // The entry is spoiled on purpose: like a change the stamp does not see.
        let sello = Sello::de(&a).unwrap();
        core.inner.hashes.guardar(sello, "viejo".into());
        assert_eq!(uno(&core, &a).await.unwrap(), "viejo");
        let r = core.sha1_fresco(std::slice::from_ref(&a)).await.remove(0);
        assert_eq!(r.unwrap(), sha1_hex(b"aaaa"));
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
    }

    fn contenido(kind: ContentKind, file: &str) -> InstalledContent {
        InstalledContent {
            kind,
            file: file.into(),
            enabled: true,
            source: "modrinth".into(),
            project_id: None,
            project_name: None,
            version_id: None,
            version_number: None,
            sha1: None,
            url: None,
            size: 0,
            is_dir: false,
            tracked: true,
            world: None,
        }
    }

    #[tokio::test]
    async fn el_primer_error_por_posicion_es_el_que_se_da() {
        // As when asking for the hash one by one (what `main` did): an unreadable file before an
        // invalid path gives the I/O error; after it, the path error.
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let game_dir = dir.path();
        std::fs::create_dir_all(game_dir.join("mods")).unwrap();
        escribir_viejo(&game_dir.join("mods/ok.jar"), b"ok", 0);
        let ok = contenido(ContentKind::Mod, "ok.jar");
        let falta = contenido(ContentKind::Mod, "falta.jar");
        // Un modpack no tiene ruta en disco.
        let modpack = contenido(ContentKind::Modpack, "pack");
        // The path as the code builds it (on Windows, with `\`), not by hand.
        let error_de_es =
            sha1_file(&disk_path(game_dir, ContentKind::Mod, "falta.jar", true).unwrap())
                .await
                .unwrap_err()
                .to_string();
        let error_de_ruta = disk_path(game_dir, ContentKind::Modpack, "pack", true)
            .unwrap_err()
            .to_string();
        assert_ne!(error_de_es, error_de_ruta);

        for fresco in [false, true] {
            let da = |lista: Vec<InstalledContent>| {
                let core = core.clone();
                async move {
                    core.sha1_de_contenido(game_dir, &lista, fresco)
                        .await
                        .unwrap_err()
                        .to_string()
                }
            };
            let lista = vec![ok.clone(), falta.clone(), modpack.clone()];
            assert_eq!(da(lista).await, error_de_es, "E/S antes que ruta");
            let lista = vec![ok.clone(), modpack.clone(), falta.clone()];
            assert_eq!(da(lista).await, error_de_ruta, "ruta antes que E/S");
        }
        let bien = core
            .sha1_de_contenido(game_dir, &[ok.clone(), ok], false)
            .await
            .unwrap();
        assert_eq!(bien, [sha1_hex(b"ok"), sha1_hex(b"ok")]);
    }

    #[tokio::test]
    async fn borrar_y_volver_a_crear_un_archivo_no_deja_un_hash_viejo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"uno", 0);
        assert!(uno(&core, &a).await.is_ok());
        std::fs::remove_file(&a).unwrap();
        assert!(uno(&core, &a).await.is_err());
        // With a different date, as in reality: with the same one, the same size and a reused inode
        // the stamp would only be told apart by the change time (Unix).
        escribir_viejo(&a, b"dos", 1);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"dos"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn un_enlace_simbolico_da_el_hash_de_lo_que_apunta_ahora() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let (a, b, enlace) = (
            dir.path().join("a.jar"),
            dir.path().join("b.jar"),
            dir.path().join("enlace.jar"),
        );
        escribir_viejo(&a, b"aaaa", 0);
        escribir_viejo(&b, b"bbbb", 0);
        if std::os::unix::fs::symlink(&a, &enlace).is_err() {
            return;
        }
        assert_eq!(uno(&core, &enlace).await.unwrap(), sha1_hex(b"aaaa"));
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        assert_eq!(
            leidos(&core),
            1,
            "el enlace y su destino son el mismo archivo"
        );
        std::fs::remove_file(&enlace).unwrap();
        std::os::unix::fs::symlink(&b, &enlace).unwrap();
        assert_eq!(uno(&core, &enlace).await.unwrap(), sha1_hex(b"bbbb"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn un_archivo_que_deja_de_poder_leerse_da_el_error_de_siempre() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"contenido", 0);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"contenido"));
        // Removing the permission changes neither path, size, date nor inode.
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&a).is_ok() {
            return; // root (or similar) reads it anyway: nothing to test.
        }
        let error = sha1_file(&a).await.unwrap_err().to_string();
        let r = uno(&core, &a).await;
        // It is restored before checking, so that the directory can be deleted.
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(r.unwrap_err().to_string(), error);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"contenido"));
    }

    /// Two simultaneous requests, the first with files `0..hasta_x` and the second with
    /// `desde_y..total`. The reads are held until both have gone out to ask for them, so they
    /// always overlap (with small files, one would end before the other started).
    async fn dos_a_la_vez(core: &Core, rutas: &[PathBuf], hasta_x: usize, desde_y: usize) {
        let permisos = &core.inner.hashes.permisos;
        let todos = permisos
            .acquire_many(permisos.available_permits() as u32)
            .await;
        let (x, y) = {
            let pedir = async {
                tokio::join!(
                    core.sha1_cached(&rutas[..hasta_x]),
                    core.sha1_cached(&rutas[desde_y..])
                )
            };
            let soltar = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                drop(todos);
            };
            tokio::join!(pedir, soltar).0
        };
        for (i, (esperado, r)) in rutas[..hasta_x].iter().zip(&x).enumerate() {
            assert_eq!(
                r.as_ref().unwrap(),
                &sha1_hex(&std::fs::read(esperado).unwrap()),
                "x{i}"
            );
        }
        for (i, (esperado, r)) in rutas[desde_y..].iter().zip(&y).enumerate() {
            assert_eq!(
                r.as_ref().unwrap(),
                &sha1_hex(&std::fs::read(esperado).unwrap()),
                "y{i}"
            );
        }
    }

    fn doce_jars(dir: &Path) -> Vec<PathBuf> {
        (0..12)
            .map(|i| {
                let r = dir.join(format!("m{i}.jar"));
                escribir_viejo(&r, format!("mod {i}").as_bytes(), i);
                r
            })
            .collect()
    }

    #[tokio::test]
    async fn dos_peticiones_a_la_vez_leen_cada_archivo_una_sola_vez() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let rutas = doce_jars(dir.path());
        dos_a_la_vez(&core, &rutas, 12, 0).await;
        assert_eq!(leidos(&core), 12);
    }

    #[tokio::test]
    async fn dos_peticiones_con_archivos_en_comun_leen_cada_uno_una_sola_vez() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let rutas = doce_jars(dir.path());
        dos_a_la_vez(&core, &rutas, 8, 5).await;
        assert_eq!(leidos(&core), 12);
    }

    #[tokio::test]
    async fn una_peticion_no_espera_a_otra_que_no_comparte_archivos() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let rutas = doce_jars(dir.path());
        uno(&core, &rutas[0]).await.unwrap();
        // One request is left waiting to read (all permits held)...
        let permisos = &core.inner.hashes.permisos;
        let todos = permisos
            .acquire_many(permisos.available_permits() as u32)
            .await;
        let detenida = tokio::spawn({
            let (core, ruta) = (core.clone(), rutas[1].clone());
            async move { core.sha1_cached(&[ruta]).await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        // ...and another, with another file, does not have to wait for it.
        let r = tokio::time::timeout(Duration::from_secs(5), core.sha1_cached(&rutas[..1])).await;
        assert!(r.expect("esperó a la otra petición")[0].is_ok());
        drop(todos);
        assert!(detenida.await.unwrap()[0].is_ok());
    }

    /// A new core on the same data, as when reopening the app (without moving the clock ahead:
    /// what it remembers comes from disk). First it waits for the previous one to finish writing
    /// its cache.
    async fn reiniciar(dir: &Path, antes: &Core) -> Core {
        antes.inner.hashes.esperar_escritura().await;
        crate::testutil::core(dir).await
    }

    fn archivo_de_hashes(dir: &Path) -> PathBuf {
        dir.join("cache").join("content-hashes.json")
    }

    #[tokio::test]
    async fn un_nucleo_nuevo_no_relee_lo_que_dejo_el_anterior() {
        let dir = tempfile::tempdir().unwrap();
        let viejo = core(dir.path()).await;
        let (a, b) = (dir.path().join("a.jar"), dir.path().join("b.jar"));
        escribir_viejo(&a, b"aaaa", 1);
        escribir_viejo(&b, b"", 2);
        let r = viejo.sha1_cached(&[a.clone(), b.clone()]).await;
        assert_eq!(r[0].as_ref().unwrap(), &sha1_hex(b"aaaa"));
        assert_eq!(leidos(&viejo), 2);

        let nuevo = reiniciar(dir.path(), &viejo).await;
        let r = nuevo.sha1_cached(&[b.clone(), a.clone()]).await;
        assert_eq!(r[0].as_ref().unwrap(), &sha1_hex(b""));
        assert_eq!(r[1].as_ref().unwrap(), &sha1_hex(b"aaaa"));
        assert_eq!(leidos(&nuevo), 0, "sale de lo que dejó la sesión anterior");
    }

    #[tokio::test]
    async fn tras_reiniciar_un_jar_cambiado_da_el_hash_nuevo() {
        let dir = tempfile::tempdir().unwrap();
        let viejo = core(dir.path()).await;
        let (a, b, c) = (
            dir.path().join("a.jar"),
            dir.path().join("b.jar"),
            dir.path().join("c.jar"),
        );
        for (ruta, datos) in [(&a, b"aaaa"), (&b, b"bbbb"), (&c, b"cccc")] {
            escribir_viejo(ruta, datos, 5);
        }
        viejo.sha1_cached(&[a.clone(), b.clone(), c.clone()]).await;

        let nuevo = reiniciar(dir.path(), &viejo).await;
        // Same size and another date.
        escribir_viejo(&a, b"AAAA", 6);
        // Another file with the same name, size and date (like copying with `cp -p`).
        let otro = dir.path().join("otro.tmp");
        escribir_viejo(&otro, b"BBBB", 5);
        std::fs::rename(&otro, &b).unwrap();
        let r = nuevo.sha1_cached(&[a.clone(), b.clone(), c.clone()]).await;
        assert_eq!(r[0].as_ref().unwrap(), &sha1_hex(b"AAAA"));
        assert_eq!(r[1].as_ref().unwrap(), &sha1_hex(b"BBBB"));
        assert_eq!(r[2].as_ref().unwrap(), &sha1_hex(b"cccc"));
        assert_eq!(leidos(&nuevo), 2, "solo se releen los que cambiaron");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tras_reiniciar_un_jar_reescrito_con_la_misma_fecha_da_el_hash_nuevo() {
        // Same inode, size and modification date: only the file system's change time betrays it.
        let dir = tempfile::tempdir().unwrap();
        let viejo = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"aaaa", 5);
        assert_eq!(uno(&viejo, &a).await.unwrap(), sha1_hex(b"aaaa"));

        let nuevo = reiniciar(dir.path(), &viejo).await;
        reescribir_en_el_sitio(&a, b"bbbb", fecha(5));
        assert_eq!(uno(&nuevo, &a).await.unwrap(), sha1_hex(b"bbbb"));
        assert_eq!(leidos(&nuevo), 1);
    }

    #[tokio::test]
    async fn tras_reiniciar_un_archivo_borrado_da_el_error_de_siempre() {
        let dir = tempfile::tempdir().unwrap();
        let viejo = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"aaaa", 5);
        uno(&viejo, &a).await.unwrap();

        let nuevo = reiniciar(dir.path(), &viejo).await;
        std::fs::remove_file(&a).unwrap();
        assert_eq!(
            uno(&nuevo, &a).await.unwrap_err().to_string(),
            sha1_file(&a).await.unwrap_err().to_string()
        );
        // And if it exists again, its hash of now.
        escribir_viejo(&a, b"otra cosa", 9);
        assert_eq!(uno(&nuevo, &a).await.unwrap(), sha1_hex(b"otra cosa"));
    }

    #[tokio::test]
    async fn una_cache_en_disco_que_no_sirve_se_ignora_sin_error() {
        /// An entry with `a`'s real stamp and that hash.
        fn con_hash(a: &Path, sha1: &str) -> Vec<u8> {
            let entrada = Entrada::de(&Sello::de(a).unwrap(), sha1).unwrap();
            let archivo = Archivo {
                version: VERSION_ARCHIVO,
                entradas: vec![entrada],
            };
            serde_json::to_vec(&archivo).unwrap()
        }
        type Casos = Vec<(&'static str, Box<dyn Fn(&Path) -> Vec<u8>>)>;
        let casos: Casos = vec![
            ("vacía", Box::new(|_| Vec::new())),
            ("no es JSON", Box::new(|_| b"esto no es json".to_vec())),
            ("bytes sueltos", Box::new(|_| vec![0xff, 0xfe, 0x00, 0x7b])),
            (
                "cortada",
                Box::new(|_| br#"{"version":1,"entradas":[{"ruta":"#.to_vec()),
            ),
            (
                "otro formato",
                Box::new(|_| br#"["a.jar","b.jar"]"#.to_vec()),
            ),
            (
                "otra versión",
                Box::new(|_| br#"{"version":2,"entradas":[]}"#.to_vec()),
            ),
            ("sin entradas", Box::new(|_| br#"{"version":1}"#.to_vec())),
            (
                "hash que no es hexadecimal",
                Box::new(|a| con_hash(a, &"z".repeat(40))),
            ),
            (
                "hash de otro largo",
                Box::new(|a| con_hash(a, &"a".repeat(39))),
            ),
        ];
        for (nombre, contenido) in casos {
            let dir = tempfile::tempdir().unwrap();
            let a = dir.path().join("a.jar");
            escribir_viejo(&a, b"aaaa", 5);
            let archivo = archivo_de_hashes(dir.path());
            std::fs::create_dir_all(archivo.parent().unwrap()).unwrap();
            std::fs::write(&archivo, contenido(&a)).unwrap();
            let core = core(dir.path()).await;
            assert_eq!(
                uno(&core, &a).await.unwrap(),
                sha1_hex(b"aaaa"),
                "caché {nombre}"
            );
            assert_eq!(leidos(&core), 1, "caché {nombre}");
            // And the one written afterwards is already good.
            let nuevo = reiniciar(dir.path(), &core).await;
            assert_eq!(uno(&nuevo, &a).await.unwrap(), sha1_hex(b"aaaa"));
            assert_eq!(leidos(&nuevo), 0, "caché {nombre}: se rehízo");
        }
    }

    #[tokio::test]
    async fn una_carpeta_donde_va_la_cache_no_da_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(archivo_de_hashes(dir.path())).unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"aaaa", 5);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        core.inner.hashes.esperar_escritura().await;
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
    }

    #[tokio::test]
    async fn la_cache_se_escribe_entera_sin_temporales_y_sin_archivos_borrados() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let (a, b) = (dir.path().join("a.jar"), dir.path().join("b.jar"));
        escribir_viejo(&a, b"aaaa", 1);
        escribir_viejo(&b, b"bbbb", 2);
        core.sha1_cached(&[a.clone(), b.clone()]).await;
        core.inner.hashes.esperar_escritura().await;

        let archivo = archivo_de_hashes(dir.path());
        let leer = || -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(&archivo).unwrap()).unwrap()
        };
        assert_eq!(leer()["entradas"].as_array().unwrap().len(), 2);

        // A deleted jar and a new one: the next write no longer carries the deleted one.
        std::fs::remove_file(&a).unwrap();
        let c = dir.path().join("c.jar");
        escribir_viejo(&c, b"cccc", 3);
        core.sha1_cached(std::slice::from_ref(&c)).await;
        core.inner.hashes.esperar_escritura().await;
        let rutas: Vec<String> = leer()["entradas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["ruta"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(rutas.len(), 2, "{rutas:?}");
        assert!(rutas.iter().all(|r| !r.ends_with("a.jar")), "{rutas:?}");

        let sobran: Vec<_> = std::fs::read_dir(archivo.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "content-hashes.json")
            .collect();
        assert!(sobran.is_empty(), "temporales sin borrar: {sobran:?}");
    }

    #[tokio::test]
    async fn lo_que_no_cambia_no_vuelve_a_escribir_la_cache() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        escribir_viejo(&a, b"aaaa", 1);
        uno(&core, &a).await.unwrap();
        core.inner.hashes.esperar_escritura().await;
        let archivo = archivo_de_hashes(dir.path());
        std::fs::remove_file(&archivo).unwrap();
        for _ in 0..3 {
            uno(&core, &a).await.unwrap();
        }
        core.inner.hashes.esperar_escritura().await;
        assert!(!archivo.exists(), "nada nuevo que guardar");
    }

    #[tokio::test]
    async fn un_archivo_reciente_no_se_guarda_en_disco() {
        // Without moving the clock ahead: the jar is from now and is not remembered (not on disk
        // either).
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core(dir.path()).await;
        let a = dir.path().join("a.jar");
        std::fs::write(&a, b"aaaa").unwrap();
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        core.inner.hashes.esperar_escritura().await;
        assert!(!archivo_de_hashes(dir.path()).exists());
    }

    #[derive(Debug, Clone)]
    enum Op {
        /// Writes `datos` in place.
        Escribir {
            archivo: usize,
            datos: Vec<u8>,
        },
        /// Replaces the file with a new one (as when updating a mod).
        Reemplazar {
            archivo: usize,
            datos: Vec<u8>,
        },
        Borrar(usize),
        Consultar,
        /// Closes and reopens the core (the cache goes through disk).
        Reiniciar,
    }

    fn op() -> impl Strategy<Value = Op> {
        // Few bytes: this way the size (and the content) repeat often.
        let datos = prop::collection::vec(0u8..2, 0..3);
        prop_oneof![
            4 => (0..3usize, datos.clone())
                .prop_map(|(archivo, datos)| Op::Escribir { archivo, datos }),
            2 => (0..3usize, datos).prop_map(|(archivo, datos)| Op::Reemplazar { archivo, datos }),
            1 => (0..3usize).prop_map(Op::Borrar),
            4 => Just(Op::Consultar),
            1 => Just(Op::Reiniciar),
        ]
    }

    /// With any sequence of write, replace, delete, query and core restart, the hash given is
    /// always that of the content there is at that moment.
    #[test]
    fn el_hash_es_siempre_el_del_contenido_actual() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let core = std::cell::RefCell::new(rt.block_on(core(dir.path())));
        let caso = std::cell::Cell::new(0u32);
        TestRunner::new(config(96))
            .run(&prop::collection::vec(op(), 1..24), |ops| {
                caso.set(caso.get() + 1);
                let base = dir.path().join(format!("caso{}", caso.get()));
                std::fs::create_dir_all(&base).unwrap();
                let ruta = |a: usize| base.join(format!("m{a}.jar"));
                let mut modelo: [Option<Vec<u8>>; 3] = [None, None, None];
                let mut reloj = 100u64;
                // Each write brings its date (old, so that it is remembered).
                let mut fecha_nueva = || {
                    reloj += 1;
                    reloj
                };
                for o in ops {
                    match o {
                        Op::Escribir { archivo, datos } => {
                            escribir_viejo(&ruta(archivo), &datos, fecha_nueva());
                            modelo[archivo] = Some(datos);
                        }
                        Op::Reemplazar { archivo, datos } => {
                            let tmp = base.join("nuevo.tmp");
                            escribir_viejo(&tmp, &datos, fecha_nueva());
                            std::fs::rename(&tmp, ruta(archivo)).unwrap();
                            modelo[archivo] = Some(datos);
                        }
                        Op::Borrar(archivo) => {
                            let _ = std::fs::remove_file(ruta(archivo));
                            modelo[archivo] = None;
                        }
                        Op::Reiniciar => {
                            // With the clock moved ahead, like the rest of these tests.
                            rt.block_on(core.borrow().inner.hashes.esperar_escritura());
                            let nuevo = rt.block_on(self::core(dir.path()));
                            *core.borrow_mut() = nuevo;
                        }
                        Op::Consultar => {
                            let rutas: Vec<PathBuf> = (0..3).map(ruta).collect();
                            let r = rt.block_on(core.borrow().sha1_cached(&rutas));
                            for (a, r) in r.into_iter().enumerate() {
                                match (&modelo[a], r) {
                                    (Some(d), Ok(h)) => prop_assert_eq!(h, sha1_hex(d)),
                                    (None, Err(_)) => {}
                                    (m, r) => prop_assert!(false, "{m:?} -> {r:?}"),
                                }
                            }
                        }
                    }
                }
                Ok(())
            })
            .unwrap();
    }
}
