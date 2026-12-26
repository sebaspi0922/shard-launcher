//! Parallel downloads with hash verification, `.part` + rename and retries.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use sha1::{Digest, Sha1};
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::fsutil::blocking;
use crate::net::{Http, Validators, check_status};
use crate::{Error, Result};

const ATTEMPTS: u32 = 3;
/// Base wait between attempts (multiplied by the attempt number). Short in the tests so
/// that retries do not lengthen them.
const RETRY_DELAY: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 300 });
/// How many bytes pass between progress reports in large downloads.
const PROGRESS_STEP: u64 = 128 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadTask {
    pub url: String,
    pub dest: PathBuf,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

/// Other addresses of the same file, by the `dest` of its task.
pub(crate) type Mirrors = HashMap<PathBuf, Vec<String>>;

/// How an existing file is judged to be valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verify {
    /// It exists and the size matches or, if not known, it is not empty. Fast: for every startup.
    Size,
    /// The SHA-1 of what is on disk is computed. For repairing.
    Full,
    /// The SHA-1 decides and the size is only a hint; without a SHA-1, like `Size`. For
    /// modpacks: some declare a wrong size and the right hash. [`download_all`] downloads with
    /// the same rule.
    Hash,
}

/// Checks whether `task.dest` is already valid.
pub async fn is_valid(task: &DownloadTask, verify: Verify) -> bool {
    let Ok(meta) = tokio::fs::metadata(&task.dest).await else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    if let Some(size) = task.size
        && meta.len() != size
        && !manda_el_hash(task, verify)
    {
        return false;
    }
    match (verify, &task.sha1) {
        (Verify::Full | Verify::Hash, Some(expected)) => sha1_file(&task.dest)
            .await
            .is_ok_and(|h| h.eq_ignore_ascii_case(expected.trim())),
        _ => task.size.is_some() || meta.len() > 0,
    }
}

/// Whether the size of `task` is only a hint, because its SHA-1 already says which file it is.
fn manda_el_hash(task: &DownloadTask, verify: Verify) -> bool {
    verify == Verify::Hash && task.sha1.is_some()
}

pub async fn sha1_file(path: &Path) -> Result<String> {
    let path = path.to_path_buf();
    blocking(move || {
        let mut file = std::fs::File::open(&path).map_err(|e| Error::io(&path, e))?;
        let mut hasher = Sha1::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = std::io::Read::read(&mut file, &mut buf).map_err(|e| Error::io(&path, e))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hex::encode(hasher.finalize()))
    })
    .await
}

/// SHA-1 that a Maven publishes at `<url>.sha1`. Only a 404 counts as "no hash"
/// (`None`); anything else (5xx, 403, an error page with 200, a text that is not a
/// SHA-1) is an error: it cannot be said that the file has no hash if the response does
/// not assure it.
pub async fn maven_sha1(http: &Http, url: &str) -> Result<Option<String>> {
    let sha_url = format!("{url}.sha1");
    let resp = http.send(|c| c.get(&sha_url)).await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let text = crate::net::leer_texto(check_status(resp)?).await?;
    text.split_whitespace()
        .next()
        .filter(|h| h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|h| Some(h.to_owned()))
        .ok_or_else(|| Error::InvalidInput(format!("{sha_url}: the response is not a SHA-1")))
}

/// Downloads a file verifying the hash on the fly, and its size if known.
pub async fn download_one(http: &Http, task: &DownloadTask) -> Result<()> {
    download_one_with(http, task, Verify::Full).await.map(drop)
}

/// [`download_one`], where [`Verify::Hash`] accepts another size if the SHA-1 matches. It returns
/// what [`Http::still_serves`] needs, if the server gives it.
pub(crate) async fn download_one_with(
    http: &Http,
    task: &DownloadTask,
    verify: Verify,
) -> Result<Option<Validators>> {
    let (size, tope) = if manda_el_hash(task, verify) {
        (None, tope_holgado(task.size))
    } else {
        (task.size, task.size.unwrap_or(MAX_SIN_TAMANO))
    };
    retrying(http, &task.url, || {
        stream_to_part::<Sha1>(
            http,
            &task.url,
            &task.dest,
            task.sha1.as_deref(),
            size,
            tope,
            None,
            |_, _| {},
        )
    })
    .await
}

/// Repeats `attempt` while it fails with an error from [`is_retryable`], up to `ATTEMPTS`
/// times and waiting longer each time. Without network it does not try.
pub(crate) async fn retrying<T, F, Fut>(http: &Http, url: &str, mut attempt: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    if http.is_offline() {
        return Err(Error::Offline {
            url: url.to_owned(),
        });
    }
    let mut last_err = None;
    for n in 1..=ATTEMPTS {
        match attempt().await {
            Ok(done) => return Ok(done),
            Err(e) => {
                let retry = is_retryable(&e);
                tracing::debug!(url = %url, attempt = n, error = %e, "download failed");
                last_err = Some(e);
                if !retry {
                    break;
                }
                tokio::time::sleep(RETRY_DELAY * n).await;
            }
        }
    }
    Err(last_err.expect("at least one attempt"))
}

/// Downloads `url` to a `.part` next to `dest`, checks the hash (`expected`, in
/// hexadecimal, if known) and then the size, and moves it to `dest`. It stops reading as
/// soon as the body exceeds `tope` bytes (or announces more): an endless stream does not fill
/// the disk. With `idle`, also when that long passes without an answer or without more data.
/// `progress(escritos, total)` is called every `PROGRESS_STEP` bytes and at the end.
#[allow(clippy::too_many_arguments)]
async fn stream_to_part<D: Digest>(
    http: &Http,
    url: &str,
    dest: &Path,
    expected: Option<&str>,
    size: Option<u64>,
    tope: u64,
    idle: Option<Duration>,
    progress: impl Fn(u64, u64),
) -> Result<Option<Validators>> {
    let parent = dest
        .parent()
        .ok_or_else(|| Error::InvalidPath(dest.display().to_string()))?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| Error::io(parent, e))?;
    let part = part_path(dest);
    // No garbage whether the download fails or is aborted halfway (`download_all` aborts
    // the others after the first error).
    let guard = crate::fsutil::BorraAlSoltar(part.clone());

    let resp = within(idle, url, http.send(|c| c.get(url))).await?;
    let mut resp = check_status(resp)?;
    if let Some(anunciado) = resp.content_length()
        && anunciado > tope
    {
        return Err(demasiado_grande(url, size, tope, anunciado));
    }
    let total = size.or(resp.content_length()).unwrap_or(0);
    let validators = Validators::of(&resp);

    // No `.await` between the guard and the creation: with `tokio::fs::File::create` an abort
    // while the pool was creating the file deleted before it existed and the `.part` was left
    // orphaned.
    let out = std::fs::File::create(&part).map_err(|e| Error::io(&part, e))?;
    let mut out = tokio::fs::File::from_std(out);
    let mut hasher = D::new();
    let mut written = 0u64;
    let mut reported = 0u64;
    async {
        while let Some(chunk) = within(idle, url, async { Ok(resp.chunk().await?) }).await? {
            written += chunk.len() as u64;
            if written > tope {
                return Err(demasiado_grande(url, size, tope, written));
            }
            hasher.update(&chunk);
            out.write_all(&chunk)
                .await
                .map_err(|e| Error::io(&part, e))?;
            if written - reported >= PROGRESS_STEP {
                reported = written;
                progress(written, total.max(written));
            }
        }
        out.flush().await.map_err(|e| Error::io(&part, e))?;
        drop(out);
        progress(written, total.max(written));
        let actual = hex::encode(hasher.finalize());
        if let Some(expected) = expected
            && !actual.eq_ignore_ascii_case(expected.trim())
        {
            return Err(Error::HashMismatch {
                url: url.to_owned(),
                expected: expected.to_owned(),
                actual,
            });
        }
        if let Some(size) = size
            && written != size
        {
            return Err(tamano_distinto(url, size, written));
        }
        crate::fsutil::rename_guarded(guard, dest).await?;
        Ok(validators)
    }
    .await
}

/// The most a download without a known size may bring, so that an endless stream does not
/// fill the disk either. Far above any real file without a size (a modpack with its files, a
/// Horizon build); smaller in the unit tests, so that they can reach it.
const MAX_SIN_TAMANO: u64 = if cfg!(test) { 8 << 20 } else { 4 << 30 };

/// The cap when `size` is only a hint: room for a wrong one, without letting a server send
/// whatever it wants. 0 is how some say that they do not know it.
fn tope_holgado(size: Option<u64>) -> u64 {
    match size {
        None | Some(0) => MAX_SIN_TAMANO,
        Some(size) => size.saturating_mul(2).saturating_add(MARGEN_DE_LA_PISTA),
    }
}

/// What a size that is only a hint may fall short by, besides itself. Most mods fit, even with
/// a made-up size. Smaller in the unit tests, so that they can reach it.
const MARGEN_DE_LA_PISTA: u64 = if cfg!(test) { 1 << 20 } else { 64 << 20 };

/// The body is larger than the size, or than `tope` without one.
fn demasiado_grande(url: &str, size: Option<u64>, tope: u64, recibido: u64) -> Error {
    match size {
        Some(size) => tamano_distinto(url, size, recibido),
        None => Error::HashMismatch {
            url: url.to_owned(),
            expected: format!("at most {tope} bytes"),
            actual: format!("{recibido} bytes"),
        },
    }
}

fn tamano_distinto(url: &str, esperado: u64, recibido: u64) -> Error {
    Error::HashMismatch {
        url: url.to_owned(),
        expected: format!("{esperado} bytes"),
        actual: format!("{recibido} bytes"),
    }
}

/// Errors worth repeating: network ones (except TLS and certificates), 5xx and hashes that
/// do not match.
fn is_retryable(e: &Error) -> bool {
    match e {
        Error::Network(e) => !crate::net::is_permanent(e),
        Error::HashMismatch { .. } => true,
        Error::HttpStatus { status, .. } => *status >= 500,
        _ => false,
    }
}

pub(crate) fn part_path(dest: &Path) -> PathBuf {
    // Unique per download: two downloads to the same destination at once do not overwrite
    // each other.
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    let ending = format!(".{:08x}.part", fastrand::u32(..));
    // Disks allow names of 255 bytes: a long one would not fit with the ending.
    if name.len() + ending.len() > 255 {
        name = "download".into();
    }
    name.push(ending);
    dest.with_file_name(name)
}

/// File with a known SHA-256 (Java, updates).
#[derive(Debug, Clone, Copy)]
pub struct Sha256File<'a> {
    pub url: &'a str,
    /// En hexadecimal.
    pub sha256: &'a str,
    pub size: Option<u64>,
}

/// Downloads a large file with progress in bytes and a SHA-256 check (and size, if known)
/// before moving it to `dest`. Retries network errors, 5xx and hashes that do not match.
pub async fn download_sha256(
    http: &Http,
    file: &Sha256File<'_>,
    dest: &Path,
    progress: impl Fn(u64, u64),
) -> Result<()> {
    retrying(http, file.url, || {
        download_sha256_once(http, file, dest, None, &progress)
    })
    .await
}

/// Like [`download_sha256`], without repeating it if it fails and giving up when nothing arrives
/// for `idle`: for who has another place to download it from.
pub(crate) async fn download_sha256_once(
    http: &Http,
    file: &Sha256File<'_>,
    dest: &Path,
    idle: Option<Duration>,
    progress: impl Fn(u64, u64),
) -> Result<()> {
    stream_to_part::<sha2::Sha256>(
        http,
        file.url,
        dest,
        Some(file.sha256),
        file.size,
        file.size.unwrap_or(MAX_SIN_TAMANO),
        idle,
        progress,
    )
    .await
    .map(drop)
}

/// `step` of the download of `url`, or an error if it takes more than `idle`.
async fn within<T>(
    idle: Option<Duration>,
    url: &str,
    step: impl Future<Output = Result<T>>,
) -> Result<T> {
    let Some(idle) = idle else {
        return step.await;
    };
    tokio::time::timeout(idle, step).await.unwrap_or_else(|_| {
        Err(Error::InvalidInput(format!(
            "nothing arrived from {url} for {} s",
            idle.as_secs()
        )))
    })
}

/// Whether `task.dest` is considered valid just by looking at the disk (one `stat`): it
/// exists, is a file and the size matches or, if not known, it is not empty.
fn valido_por_stat(task: &DownloadTask) -> bool {
    std::fs::metadata(&task.dest).is_ok_and(|meta| {
        meta.is_file() && task.size.map_or(meta.len() > 0, |size| meta.len() == size)
    })
}

/// How many files looked at between notices from a thread for those that were already fine.
const AVISO_CADA: usize = 64;

/// Removes from `tasks` what [`valido_por_stat`] considers good, keeping the order (if any
/// SHA-1 has to be computed, nothing). Up to `concurrency` blocking threads (not
/// one task per file) take the next file from the list until it is finished, so the work is
/// spread on the fly like with the downloads' semaphore: with expensive `stat` calls (cold
/// disk, antivirus, network), even if only on part of the files, no thread is left with a
/// pile of them.
/// `al_avanzar(n)` is called, during the pass, with each `n` > 0 more files that were
/// already fine.
async fn pendientes_por_stat(
    tasks: Vec<DownloadTask>,
    concurrency: usize,
    verify: Verify,
    mut al_avanzar: impl FnMut(u64),
) -> Result<Vec<DownloadTask>> {
    // Except with `Verify::Size`, what has a SHA-1 has to be read (`is_valid` does it) and a `stat`
    // is not enough. If there is anything like that, everything goes as before through
    // `is_valid`: the pass would only delay the start of the hashes, which are what costs (and
    // would give one extra `stat` to each).
    if verify != Verify::Size && tasks.iter().any(|t| t.sha1.is_some()) {
        return Ok(tasks);
    }
    let tasks = Arc::new(tasks);
    let validos: Arc<Vec<AtomicBool>> =
        Arc::new(tasks.iter().map(|_| AtomicBool::new(false)).collect());
    let siguiente = Arc::new(AtomicUsize::new(0));
    let (avisos, mut recibidos) = tokio::sync::mpsc::unbounded_channel();
    let mut hilos = JoinSet::new();
    for _ in 0..concurrency.max(1).min(tasks.len()) {
        let tasks = tasks.clone();
        let validos = validos.clone();
        let siguiente = siguiente.clone();
        let avisos = avisos.clone();
        hilos.spawn_blocking(move || {
            let (mut nuevos, mut mirados) = (0, 0);
            loop {
                let i = siguiente.fetch_add(1, Ordering::Relaxed);
                let Some(task) = tasks.get(i) else {
                    break;
                };
                if valido_por_stat(task) {
                    validos[i].store(true, Ordering::Relaxed);
                    nuevos += 1;
                }
                mirados += 1;
                if mirados == AVISO_CADA {
                    // If nobody is waiting anymore (the future was dropped), it does not continue.
                    if avisos.is_closed() {
                        return;
                    }
                    if nuevos > 0 {
                        let _ = avisos.send(nuevos);
                    }
                    (nuevos, mirados) = (0, 0);
                }
            }
            if nuevos > 0 {
                let _ = avisos.send(nuevos);
            }
        });
    }
    // It closes when all the threads finish.
    drop(avisos);
    while let Some(n) = recibidos.recv().await {
        al_avanzar(n);
    }
    while let Some(hilo) = hilos.join_next().await {
        hilo.map_err(|e| Error::InvalidInput(format!("task interrupted: {e}")))?;
    }
    Ok(Arc::unwrap_or_clone(tasks)
        .into_iter()
        .zip(validos.iter())
        .filter(|(_, valido)| !valido.load(Ordering::Relaxed))
        .map(|(t, _)| t)
        .collect())
}

/// From how many tasks it pays off to sort by key instead of comparing paths.
const MIN_PARA_CLAVE: usize = 64;

/// Sorts by `dest` (the order of [`Path`]) and removes repeated destinations, keeping the
/// first of each.
fn ordenar_por_destino(tasks: &mut Vec<DownloadTask>) {
    if tasks.len() < MIN_PARA_CLAVE || !ordenar_por_clave(tasks) {
        tasks.sort_by(|a, b| a.dest.cmp(&b.dest));
    }
    tasks.dedup_by(|a, b| a.dest == b.dest);
}

/// Is `trozo` a normal folder or file name (not empty, not `.`, not `..`, not with NUL)?
/// What is not makes `Path` sort differently from the bytes.
#[cfg(unix)]
fn nombre_normal(trozo: &[u8]) -> bool {
    !trozo.is_empty() && trozo != b"." && trozo != b".." && !trozo.contains(&0)
}

/// Like `tasks.sort_by(|a, b| a.dest.cmp(&b.dest))`, but without comparing `Path`
/// components at each step: with thousands of long paths that differ only at the end (the
/// assets), that comparison was what cost the most in `download_all`. It sorts by the first
/// 8 bytes of what the paths do not share and only breaks ties with `Path::cmp`.
///
/// On Unix, if the rest of each path has normal components (without `//`, `.`, `..`, NUL
/// or a trailing `/`), `Path` sorts like the bytes with `/` below any other. If any is not
/// like that, or they do not even share a `/`, it returns `false` without touching anything.
#[cfg(unix)]
fn ordenar_por_clave(tasks: &mut Vec<DownloadTask>) -> bool {
    use std::os::unix::ffi::OsStrExt;
    fn bytes(t: &DownloadTask) -> &[u8] {
        t.dest.as_os_str().as_bytes()
    }
    // What all have in common, trimmed to its last `/`: a component equal in all starts there,
    // so it does not matter what it is like and only the rest counts.
    let primera = bytes(&tasks[0]);
    let mut comun = primera.len();
    for t in &tasks[1..] {
        let b = bytes(t);
        if !b.starts_with(&primera[..comun]) {
            comun = primera.iter().zip(b).take_while(|(x, y)| x == y).count();
        }
    }
    let Some(barra) = primera[..comun].iter().rposition(|&c| c == b'/') else {
        return false;
    };
    let prefijo = &primera[..=barra];
    let mut claves = Vec::with_capacity(tasks.len());
    for (i, t) in tasks.iter().enumerate() {
        let resto = &bytes(t)[prefijo.len()..];
        if !resto.split(|&c| c == b'/').all(nombre_normal) {
            return false;
        }
        let mut ventana = [0u8; 8];
        for (d, &o) in ventana.iter_mut().zip(resto) {
            *d = if o == b'/' { 0 } else { o };
        }
        claves.push((u64::from_be_bytes(ventana), i));
    }
    claves.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| tasks[a.1].dest.cmp(&tasks[b.1].dest))
    });
    let mut viejas: Vec<Option<DownloadTask>> = tasks.drain(..).map(Some).collect();
    tasks.extend(
        claves
            .iter()
            .map(|&(_, i)| viejas[i].take().expect("each one once")),
    );
    true
}

/// Outside Unix `Path` understands more separators and prefixes: it is compared as usual.
#[cfg(not(unix))]
#[allow(clippy::ptr_arg)]
fn ordenar_por_clave(_: &mut Vec<DownloadTask>) -> bool {
    false
}

/// Downloads what is missing from `tasks` with `concurrency` downloads at once, kept within
/// `Settings::DESCARGAS_SIMULTANEAS` (a huge one would make `Semaphore::new` panic).
/// With [`Verify::Hash`], what it downloads may also have another size if its SHA-1 matches.
/// First it looks at the disk with a few threads (not one task per file) and only creates
/// tasks for what is missing or needs hashing.
/// `progress(hechas, total)` is called during that pass as files that were already fine are
/// seen, and then after each file downloaded or checked with a hash.
/// It returns the number of files downloaded.
pub async fn download_all(
    http: &Http,
    tasks: Vec<DownloadTask>,
    concurrency: usize,
    verify: Verify,
    progress: impl Fn(u64, u64) + Send + Sync + 'static,
) -> Result<usize> {
    download_all_with(http, tasks, Mirrors::new(), concurrency, verify, progress).await
}

/// [`download_all`], where a file that fails is downloaded from the next of its `mirrors`; it
/// only fails if none works.
pub(crate) async fn download_all_with(
    http: &Http,
    tasks: Vec<DownloadTask>,
    mut mirrors: Mirrors,
    concurrency: usize,
    verify: Verify,
    progress: impl Fn(u64, u64) + Send + Sync + 'static,
) -> Result<usize> {
    let r = crate::settings::Settings::DESCARGAS_SIMULTANEAS;
    let concurrency = concurrency.clamp(*r.start(), *r.end());
    let mut tasks = tasks;
    ordenar_por_destino(&mut tasks);
    let total = tasks.len() as u64;
    let mut vistos = 0;
    let pendientes = pendientes_por_stat(tasks, concurrency, verify, |n| {
        vistos += n;
        progress(vistos, total);
    })
    .await?;
    let ya_estaban = total - pendientes.len() as u64;
    let done = Arc::new(AtomicU64::new(ya_estaban));
    let progress = Arc::new(progress);
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let mut set = JoinSet::new();

    for mut task in pendientes {
        let others = mirrors.remove(&task.dest).unwrap_or_default();
        let http = http.clone();
        let semaphore = semaphore.clone();
        let done = done.clone();
        let progress = progress.clone();
        set.spawn(async move {
            let _permit = semaphore.acquire_owned().await.expect("semaphore open");
            let downloaded = if is_valid(&task, verify).await {
                false
            } else {
                let mut result = download_one_with(&http, &task, verify).await;
                for url in others {
                    if result.is_ok() {
                        break;
                    }
                    task.url = url;
                    result = download_one_with(&http, &task, verify).await;
                }
                result?;
                true
            };
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            progress(n, total);
            Ok::<bool, Error>(downloaded)
        });
    }

    let mut downloaded = 0;
    let mut first_err = None;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok(true)) => downloaded += 1,
            Ok(Ok(false)) => {}
            Ok(Err(e)) => {
                if first_err.is_none() {
                    first_err = Some(e);
                    set.abort_all();
                }
            }
            Err(e) if e.is_cancelled() => {}
            Err(e) => {
                first_err.get_or_insert(Error::InvalidInput(format!("download task: {e}")));
            }
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(downloaded),
    }
}

#[cfg(test)]
mod props;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::sha1_hex;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn descarga_verifica_y_salta_existentes() {
        let server = MockServer::start().await;
        for i in 0..5 {
            Mock::given(method("GET"))
                .and(path(format!("/f{i}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(format!("data{i}")))
                .expect(1)
                .mount(&server)
                .await;
        }
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let tasks: Vec<_> = (0..5)
            .map(|i| DownloadTask {
                url: format!("{}/f{i}", server.uri()),
                dest: dir.path().join(format!("out/sub{i}/f{i}")),
                sha1: Some(sha1_hex(format!("data{i}").as_bytes())),
                size: Some(5),
            })
            .collect();
        let calls = Arc::new(AtomicU64::new(0));
        let c = calls.clone();
        let n = download_all(&http, tasks.clone(), 2, Verify::Size, move |_, _| {
            c.fetch_add(1, Ordering::Relaxed);
        })
        .await
        .unwrap();
        assert_eq!(n, 5);
        assert_eq!(calls.load(Ordering::Relaxed), 5);
        assert_eq!(
            std::fs::read(dir.path().join("out/sub3/f3")).unwrap(),
            b"data3"
        );
        // Second time: nothing to download (expect(1) checks it when the server is dropped).
        let n = download_all(&http, tasks, 2, Verify::Full, |_, _| {})
            .await
            .unwrap();
        assert_eq!(n, 0);
    }

    /// `n` tareas de archivos de 5 bytes, `d0000`, `d0001`…, repartidas en carpetas.
    fn tareas_de(server_uri: &str, dir: &Path, n: usize) -> Vec<DownloadTask> {
        (0..n)
            .map(|i| DownloadTask {
                url: format!("{server_uri}/f{i}"),
                dest: dir.join(format!("o/{:02}/f{i}", i % 7)),
                sha1: Some(sha1_hex(format!("d{i:04}").as_bytes())),
                size: Some(5),
            })
            .collect()
    }

    type Vistos = Arc<std::sync::Mutex<Vec<(u64, u64)>>>;

    /// Records each progress notice `(hechas, total)`.
    fn avisos() -> (Vistos, impl Fn(u64, u64) + Send + Sync + 'static) {
        let v = Arc::new(std::sync::Mutex::new(Vec::new()));
        let w = v.clone();
        (v, move |d, t| w.lock().unwrap().push((d, t)))
    }

    #[tokio::test]
    async fn si_ya_esta_todo_no_toca_la_red_y_el_progreso_llega_al_total() {
        let dir = tempfile::tempdir().unwrap();
        // Without network: if it tried to download something it would fail with "sin conexión"
        // (offline).
        let http = Http::new(dir.path().join("cache"), true);
        let tasks = tareas_de("http://127.0.0.1:9", dir.path(), 40);
        for t in &tasks {
            std::fs::create_dir_all(t.dest.parent().unwrap()).unwrap();
            std::fs::write(&t.dest, b"xxxxx").unwrap();
        }
        let (visto, progress) = avisos();
        let n = download_all(&http, tasks, 4, Verify::Size, progress)
            .await
            .unwrap();
        assert_eq!(n, 0);
        let visto = visto.lock().unwrap();
        assert_eq!(visto.last(), Some(&(40, 40)));
        assert!(visto.iter().all(|&(_, t)| t == 40), "{visto:?}");
        assert!(visto.windows(2).all(|w| w[0].0 < w[1].0), "{visto:?}");
    }

    #[tokio::test]
    async fn sin_tareas_no_avisa() {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), true);
        let (visto, progress) = avisos();
        let n = download_all(&http, vec![], 4, Verify::Size, progress)
            .await
            .unwrap();
        assert_eq!(n, 0);
        assert!(visto.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn con_full_y_sha1_conocido_ningun_archivo_se_da_por_bueno_por_stat() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = tareas_de("http://127.0.0.1:9", dir.path(), 40);
        for (i, t) in tasks.iter().enumerate() {
            std::fs::create_dir_all(t.dest.parent().unwrap()).unwrap();
            if i % 2 == 0 {
                std::fs::write(&t.dest, b"xxxxx").unwrap();
            }
        }
        let pendientes = pendientes_por_stat(tasks.clone(), 4, Verify::Full, |_| {})
            .await
            .unwrap();
        assert_eq!(pendientes, tasks);
        // Without a known SHA-1, the size is enough.
        let sin_sha1: Vec<_> = tasks
            .into_iter()
            .map(|t| DownloadTask { sha1: None, ..t })
            .collect();
        let pendientes = pendientes_por_stat(sin_sha1, 4, Verify::Full, |_| {})
            .await
            .unwrap();
        assert_eq!(pendientes.len(), 20);
    }

    #[tokio::test]
    async fn baja_solo_lo_que_falta_y_el_progreso_acaba_en_el_total() {
        let server = MockServer::start().await;
        for i in 0..10 {
            Mock::given(method("GET"))
                .and(path(format!("/f{i}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(format!("d{i:04}")))
                .expect(if i % 3 == 0 { 1 } else { 0 })
                .mount(&server)
                .await;
        }
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let tasks = tareas_de(&server.uri(), dir.path(), 10);
        for (i, t) in tasks.iter().enumerate() {
            std::fs::create_dir_all(t.dest.parent().unwrap()).unwrap();
            match i % 3 {
                // Missing (it is downloaded).
                0 if i % 2 == 0 => {}
                // With another size (it is downloaded).
                0 => std::fs::write(&t.dest, b"demasiado largo").unwrap(),
                _ => std::fs::write(&t.dest, format!("d{i:04}")).unwrap(),
            }
        }
        let (visto, progress) = avisos();
        let n = download_all(&http, tasks, 3, Verify::Size, progress)
            .await
            .unwrap();
        assert_eq!(n, 4);
        let visto = visto.lock().unwrap();
        // First the 6 that were already there (during the pass) and then one for each downloaded.
        assert!(
            visto.ends_with(&[(6, 10), (7, 10), (8, 10), (9, 10), (10, 10)]),
            "{visto:?}"
        );
        assert!(visto.windows(2).all(|w| w[0].0 < w[1].0), "{visto:?}");
    }

    #[tokio::test]
    async fn con_hash_completo_rebaja_lo_corrupto_del_mismo_tamano() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/f0"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("d0000"))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let tasks = tareas_de(&server.uri(), dir.path(), 1);
        std::fs::create_dir_all(tasks[0].dest.parent().unwrap()).unwrap();
        std::fs::write(&tasks[0].dest, b"XXXXX").unwrap();
        // By size it is considered good; with the full hash, not.
        let n = download_all(&http, tasks.clone(), 1, Verify::Size, |_, _| {})
            .await
            .unwrap();
        assert_eq!(n, 0);
        let n = download_all(&http, tasks.clone(), 1, Verify::Full, |_, _| {})
            .await
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(std::fs::read(&tasks[0].dest).unwrap(), b"d0000");
    }

    #[tokio::test]
    async fn hash_incorrecto_falla_sin_dejar_basura() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("malo"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let task = DownloadTask {
            url: format!("{}/x", server.uri()),
            dest: dir.path().join("x.jar"),
            sha1: Some(sha1_hex(b"bueno")),
            size: None,
        };
        let err = download_all(&http, vec![task], 4, Verify::Size, |_, _| {})
            .await
            .unwrap_err();
        assert!(matches!(err, Error::HashMismatch { .. }), "{err:?}");
        assert!(!dir.path().join("x.jar").exists());
        assert!(!dir.path().join("x.jar.part").exists());
    }

    /// A concurrency past what `Semaphore::new` accepts (a library caller that does not go
    /// through `Settings`) downloads like the highest allowed one instead of panicking.
    #[tokio::test]
    async fn concurrencia_enorme_no_entra_en_panico() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("bueno"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let task = DownloadTask {
            url: format!("{}/x", server.uri()),
            dest: dir.path().join("x.jar"),
            sha1: Some(sha1_hex(b"bueno")),
            size: None,
        };
        let n = download_all(&http, vec![task], usize::MAX, Verify::Size, |_, _| {})
            .await
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(std::fs::read(dir.path().join("x.jar")).unwrap(), b"bueno");
    }

    fn sha256_hex(data: &[u8]) -> String {
        hex::encode(sha2::Sha256::digest(data))
    }

    #[tokio::test]
    async fn un_error_de_tls_no_se_reintenta_al_descargar() {
        let dir = tempfile::tempdir().unwrap();
        let http = http_sin_reintentos(dir.path());
        let (url, count) = crate::net::servidor_texto_plano().await;
        let task = DownloadTask {
            url: url.clone(),
            dest: dir.path().join("a.jar"),
            sha1: None,
            size: None,
        };
        let err = download_one(&http, &task).await.unwrap_err();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
        assert_eq!(count.load(Ordering::SeqCst), 1, "{err}");

        let (url, count) = crate::net::servidor_texto_plano().await;
        let file = Sha256File {
            url: &url,
            sha256: "00",
            size: None,
        };
        let err = download_sha256(&http, &file, &dir.path().join("b.bin"), |_, _| {})
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
        assert_eq!(count.load(Ordering::SeqCst), 1, "{err}");
    }

    /// `Http` without retries of its own: each request that reaches the server is an attempt
    /// of `download_one`/`download_sha256`.
    fn http_sin_reintentos(dir: &Path) -> Http {
        Http::new(dir.join("cache"), false).with_retry(crate::net::RetryPolicy {
            max_attempts: 1,
            base_delay: std::time::Duration::ZERO,
            max_delay: std::time::Duration::ZERO,
        })
    }

    fn tarea(server: &MockServer, dest: PathBuf, data: Option<&[u8]>) -> DownloadTask {
        DownloadTask {
            url: format!("{}/f", server.uri()),
            dest,
            sha1: data.map(sha1_hex),
            size: data.map(|d| d.len() as u64),
        }
    }

    /// Names of the `.part` files left in `dir`.
    fn parts(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.ends_with(".part"))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A file whose name fits on the disk (255 bytes) is downloaded, however long it is.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_name_that_fits_on_the_disk_is_downloaded() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"hola"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        for len in [241, 242, 255] {
            // 3 bytes per character, as in Chinese.
            let name = format!(
                "{}{}.zip",
                "材".repeat((len - 4) / 3),
                "x".repeat((len - 4) % 3)
            );
            assert_eq!(name.len(), len);
            let dest = dir.path().join(name);
            std::fs::write(&dest, "fits").unwrap();
            std::fs::remove_file(&dest).unwrap();
            let task = tarea(&server, dest.clone(), Some(b"hola"));
            let r = download_one(&http_sin_reintentos(dir.path()), &task).await;
            assert!(r.is_ok(), "{len} bytes: {r:?}");
            assert_eq!(std::fs::read(&dest).unwrap(), b"hola");
        }
    }

    #[tokio::test]
    async fn download_one_reintenta_5xx() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .expect(ATTEMPTS as u64)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let task = tarea(&server, dir.path().join("f"), Some(b"hola"));
        let err = download_one(&http_sin_reintentos(dir.path()), &task)
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::HttpStatus { status: 503, .. }),
            "{err:?}"
        );
        assert!(!task.dest.exists());
        assert!(parts(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn download_one_se_recupera_tras_un_5xx() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("hola"))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let task = tarea(&server, dir.path().join("f"), Some(b"hola"));
        download_one(&http_sin_reintentos(dir.path()), &task)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&task.dest).unwrap(), b"hola");
    }

    #[tokio::test]
    async fn download_one_reintenta_hash_incorrecto() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("malo"))
            .expect(ATTEMPTS as u64)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let mut task = tarea(&server, dir.path().join("f"), Some(b"bueno"));
        task.size = None;
        let err = download_one(&http_sin_reintentos(dir.path()), &task)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::HashMismatch { .. }), "{err:?}");
        assert!(!task.dest.exists());
        assert!(parts(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn download_one_no_reintenta_404() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let task = tarea(&server, dir.path().join("f"), None);
        let err = download_one(&http_sin_reintentos(dir.path()), &task)
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::HttpStatus { status: 404, .. }),
            "{err:?}"
        );
        assert!(!task.dest.exists());
    }

    #[tokio::test]
    async fn download_one_sin_conexion_no_pide_nada() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("hola"))
            .expect(0)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), true);
        let task = tarea(&server, dir.path().join("f"), Some(b"hola"));
        let err = download_one(&http, &task).await.unwrap_err();
        assert!(
            matches!(&err, Error::Offline { url } if *url == task.url),
            "{err:?}"
        );
        assert!(!task.dest.exists());
    }

    #[tokio::test]
    async fn download_one_rechaza_tamano_incorrecto() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("hola"))
            .expect(ATTEMPTS as u64)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let task = DownloadTask {
            sha1: None,
            size: Some(10),
            ..tarea(&server, dir.path().join("f"), None)
        };
        let err = download_one(&http_sin_reintentos(dir.path()), &task)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::HashMismatch { expected, actual, .. }
                if expected == "10 bytes" && actual == "4 bytes"),
            "{err:?}"
        );
        assert!(!task.dest.exists());
        assert!(parts(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn is_valid_size_no_lee_el_contenido_y_full_si() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f");
        // Same size as "good" but other content: a corrupt file.
        std::fs::write(&dest, b"malo!").unwrap();
        let task = DownloadTask {
            url: String::new(),
            dest: dest.clone(),
            sha1: Some(sha1_hex(b"bueno")),
            size: Some(5),
        };
        assert!(is_valid(&task, Verify::Size).await);
        assert!(!is_valid(&task, Verify::Full).await);

        // The hash is compared case-insensitively.
        std::fs::write(&dest, b"bueno").unwrap();
        let mayus = DownloadTask {
            sha1: Some(sha1_hex(b"bueno").to_uppercase()),
            ..task.clone()
        };
        assert!(is_valid(&mayus, Verify::Full).await);

        // Without a known hash, `Full` stays at the size.
        let sin_hash = DownloadTask {
            sha1: None,
            ..task.clone()
        };
        assert!(is_valid(&sin_hash, Verify::Full).await);

        // Different size: invalid in both modes, without even reading.
        let otro_tamano = DownloadTask {
            size: Some(6),
            ..task.clone()
        };
        assert!(!is_valid(&otro_tamano, Verify::Size).await);
        assert!(!is_valid(&otro_tamano, Verify::Full).await);
    }

    /// With `Verify::Hash` a file with another size and its hash is fine: it is not downloaded
    /// again each time. The rest of the modes, and a task without a hash, stay strict.
    #[tokio::test]
    async fn con_el_hash_correcto_el_tamano_es_solo_una_pista() {
        for declarado in [3, 7] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(200).set_body_bytes("datos"))
                .mount(&server)
                .await;
            let dir = tempfile::tempdir().unwrap();
            let http = http_sin_reintentos(dir.path());
            let mut task = tarea(&server, dir.path().join("a.jar"), Some(b"datos"));
            task.size = Some(declarado);

            for verify in [Verify::Size, Verify::Full] {
                let err = download_all(&http, vec![task.clone()], 1, verify, |_, _| {}).await;
                assert!(matches!(err, Err(Error::HashMismatch { .. })), "{err:?}");
            }
            assert!(download_one(&http, &task).await.is_err());
            for bajados in [1, 0] {
                let n = download_all(&http, vec![task.clone()], 1, Verify::Hash, |_, _| {})
                    .await
                    .unwrap();
                assert_eq!(n, bajados);
            }
            assert!(!is_valid(&task, Verify::Size).await);
            std::fs::write(&task.dest, b"DATOS").unwrap();
            assert!(!is_valid(&task, Verify::Hash).await, "another content");

            task.sha1 = None;
            assert!(!is_valid(&task, Verify::Hash).await);
            let err = download_all(&http, vec![task], 1, Verify::Hash, |_, _| {}).await;
            assert!(matches!(err, Err(Error::HashMismatch { .. })), "{err:?}");
        }
    }

    #[tokio::test]
    async fn sha1_con_espacios_baja_y_cuenta_como_valido() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("datos"))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), false);
        let mut task = tarea(&server, dir.path().join("a.jar"), Some(b"datos"));
        task.sha1 = Some(format!("  {}\n", sha1_hex(b"datos")));
        download_one(&http, &task).await.unwrap();
        assert!(is_valid(&task, Verify::Full).await);
        let n = download_all(&http, vec![task], 1, Verify::Full, |_, _| {})
            .await
            .unwrap();
        assert_eq!(n, 0, "no debe volver a bajarlo en cada reparación");
    }

    #[tokio::test]
    async fn is_valid_rechaza_lo_que_no_es_un_archivo() {
        let dir = tempfile::tempdir().unwrap();
        let falta = DownloadTask {
            url: String::new(),
            dest: dir.path().join("no-existe"),
            sha1: None,
            size: None,
        };
        assert!(!is_valid(&falta, Verify::Size).await);
        let carpeta = DownloadTask {
            dest: dir.path().to_path_buf(),
            ..falta
        };
        assert!(!is_valid(&carpeta, Verify::Size).await);
        assert!(!is_valid(&carpeta, Verify::Full).await);
    }

    #[tokio::test]
    async fn download_sha256_informa_progreso_hasta_el_total() {
        // More than two `PROGRESS_STEP` so that there are intermediate notices.
        let data: Vec<u8> = (0..300 * 1024).map(|i| (i % 251) as u8).collect();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(data.clone()))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("java.tar.gz");
        let url = format!("{}/java", server.uri());
        let sha = sha256_hex(&data);
        let file = Sha256File {
            url: &url,
            sha256: &sha,
            size: Some(data.len() as u64),
        };
        let calls = std::sync::Mutex::new(Vec::new());
        download_sha256(&http_sin_reintentos(dir.path()), &file, &dest, |d, t| {
            calls.lock().unwrap().push((d, t));
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        let calls = calls.into_inner().unwrap();
        let n = data.len() as u64;
        assert!(calls.len() >= 2, "{calls:?}");
        assert!(calls.iter().all(|&(_, t)| t == n), "{calls:?}");
        assert!(calls.windows(2).all(|w| w[0].0 <= w[1].0), "{calls:?}");
        assert_eq!(calls.last(), Some(&(n, n)));
        assert!(parts(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn download_sha256_rechaza_tamano_y_hash_y_reintenta() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/tamano"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("hola"))
            .expect(ATTEMPTS as u64)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/hash"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("malo"))
            .expect(ATTEMPTS as u64)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = http_sin_reintentos(dir.path());
        let dest = dir.path().join("f");

        let url = format!("{}/tamano", server.uri());
        let sha = sha256_hex(b"hola");
        let file = Sha256File {
            url: &url,
            sha256: &sha,
            size: Some(10),
        };
        let err = download_sha256(&http, &file, &dest, |_, _| {})
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::HashMismatch { expected, .. } if expected == "10 bytes"),
            "{err:?}"
        );

        let url = format!("{}/hash", server.uri());
        let sha = sha256_hex(b"bueno");
        let file = Sha256File {
            url: &url,
            sha256: &sha,
            size: None,
        };
        let err = download_sha256(&http, &file, &dest, |_, _| {})
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::HashMismatch { expected, .. } if *expected == sha),
            "{err:?}"
        );
        assert!(!dest.exists());
        assert!(parts(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn download_sha256_no_reintenta_404() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let url = format!("{}/f", server.uri());
        let file = Sha256File {
            url: &url,
            sha256: "00",
            size: None,
        };
        let err = download_sha256(
            &http_sin_reintentos(dir.path()),
            &file,
            &dir.path().join("f"),
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, Error::HttpStatus { status: 404, .. }),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn download_sha256_crea_la_carpeta_de_destino() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("hola"))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("no/existe/aun/f.zip");
        let url = format!("{}/f", server.uri());
        let sha = sha256_hex(b"hola");
        let file = Sha256File {
            url: &url,
            sha256: &sha,
            size: Some(4),
        };
        download_sha256(&http_sin_reintentos(dir.path()), &file, &dest, |_, _| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"hola");
    }

    #[tokio::test]
    async fn download_sha256_sin_conexion_no_pide_nada() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("hola"))
            .expect(0)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().join("cache"), true);
        let url = format!("{}/f", server.uri());
        let sha = sha256_hex(b"hola");
        let file = Sha256File {
            url: &url,
            sha256: &sha,
            size: Some(4),
        };
        let dest = dir.path().join("f");
        let err = download_sha256(&http, &file, &dest, |_, _| {})
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::Offline { url: u } if *u == url),
            "{err:?}"
        );
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn download_all_descarga_una_vez_cada_destino() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("hola"))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let task = tarea(&server, dir.path().join("lib/f.jar"), Some(b"hola"));
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let c = calls.clone();
        let n = download_all(
            &http_sin_reintentos(dir.path()),
            vec![task.clone(), task.clone(), task],
            4,
            Verify::Size,
            move |d, t| c.lock().unwrap().push((d, t)),
        )
        .await
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(*calls.lock().unwrap(), vec![(1, 1)]);
    }

    #[tokio::test]
    async fn download_all_cuenta_tambien_los_que_ya_estaban() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes("hola"))
            .expect(3)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let tasks: Vec<_> = (0..5)
            .map(|i| tarea(&server, dir.path().join(format!("f{i}")), Some(b"hola")))
            .collect();
        std::fs::write(&tasks[1].dest, b"hola").unwrap();
        std::fs::write(&tasks[3].dest, b"hola").unwrap();
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let c = calls.clone();
        let n = download_all(
            &http_sin_reintentos(dir.path()),
            tasks,
            2,
            Verify::Full,
            move |d, t| c.lock().unwrap().push((d, t)),
        )
        .await
        .unwrap();
        assert_eq!(n, 3);
        let mut calls = calls.lock().unwrap().clone();
        calls.sort_unstable();
        assert_eq!(calls, (1..=5).map(|d| (d, 5)).collect::<Vec<_>>());
    }

    /// Hand-made HTTP server (wiremock cannot leave a body half-sent): `/lento` sends the
    /// headers and a few bytes and hangs; the rest answers 404 as soon as there is a `.part` in
    /// `dir`, that is, when the slow download is already writing.
    async fn servidor_a_medias(dir: PathBuf) -> String {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let dir = dir.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap();
                    if buf[..n].starts_with(b"GET /lento") {
                        sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 1000000\r\n\r\nabc")
                            .await
                            .unwrap();
                        std::future::pending::<()>().await;
                    }
                    for _ in 0..500 {
                        if !parts(&dir).is_empty() {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    let _ = sock
                        .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n")
                        .await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn download_all_no_deja_part_al_abortar_tras_un_error() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let base = servidor_a_medias(out.clone()).await;
        let tasks = vec![
            DownloadTask {
                url: format!("{base}/lento"),
                dest: out.join("a-lento.jar"),
                sha1: None,
                size: None,
            },
            DownloadTask {
                url: format!("{base}/roto"),
                dest: out.join("b-roto.jar"),
                sha1: None,
                size: None,
            },
        ];
        let err = download_all(
            &http_sin_reintentos(dir.path()),
            tasks,
            2,
            Verify::Size,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, Error::HttpStatus { status: 404, .. }),
            "{err:?}"
        );
        assert_eq!(parts(&out), Vec::<String>::new());
        assert!(!out.join("a-lento.jar").exists());
    }

    /// Dropped while its `rename` waits for a thread, the download still ends, with the new
    /// content: nobody deletes the `.part` under it.
    #[test]
    fn a_download_dropped_while_it_renames_still_lands() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(b"new"))
                .mount(&server)
                .await;
            server
        });
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out/x.jar");
        std::fs::create_dir(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, b"old").unwrap();
        let url = server.uri();
        let file = Sha256File {
            url: &url,
            sha256: &hex::encode(sha2::Sha256::digest(b"new")),
            size: Some(3),
        };
        // Everything is on the disk at the last notice: the `rename` is the only wait left.
        let written = std::cell::Cell::new(0);
        let ended = crate::testutil::drop_before_the_pool_starts(
            download_sha256_once(
                &http_sin_reintentos(dir.path()),
                &file,
                &dest,
                None,
                |done, _| written.set(done),
            ),
            || written.get() == 3,
        );
        assert!(ended.is_none(), "{ended:?}");
        assert_eq!(parts(dest.parent().unwrap()), Vec::<String>::new());
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    }
}
