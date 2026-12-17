//! Descargas en paralelo con verificación de hash, `.part` + rename y reintentos.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use sha1::{Digest, Sha1};
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::fsutil::blocking;
use crate::net::{Http, check_status};
use crate::{Error, Result};

const ATTEMPTS: u32 = 3;
/// Espera base entre intentos (se multiplica por el número de intento). Corta en
/// los tests para que los reintentos no los alarguen.
const RETRY_DELAY: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 1 } else { 300 });
/// Cada cuántos bytes se informa del progreso en las descargas grandes.
const PROGRESS_STEP: u64 = 128 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadTask {
    pub url: String,
    pub dest: PathBuf,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

/// Cómo se decide que un archivo existente es válido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verify {
    /// Existe y, si se conoce, coincide el tamaño. Rápido: para cada arranque.
    Size,
    /// Se calcula el SHA-1 de lo que hay en disco. Para reparar.
    Full,
}

/// Comprueba si `task.dest` ya es válido.
pub async fn is_valid(task: &DownloadTask, verify: Verify) -> bool {
    let Ok(meta) = tokio::fs::metadata(&task.dest).await else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    if let Some(size) = task.size
        && meta.len() != size
    {
        return false;
    }
    match (verify, &task.sha1) {
        (Verify::Full, Some(expected)) => sha1_file(&task.dest)
            .await
            .is_ok_and(|h| h.eq_ignore_ascii_case(expected.trim())),
        _ => true,
    }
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

/// SHA-1 que un Maven publica en `<url>.sha1`. Solo un 404 vale como «no hay
/// hash» (`None`); cualquier otra cosa (5xx, 403, una página de error con 200,
/// un texto que no es un SHA-1) es un error: no se puede decir que el archivo
/// no tenga hash si la respuesta no lo asegura.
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
        .ok_or_else(|| Error::InvalidInput(format!("{sha_url}: la respuesta no es un SHA-1")))
}

/// Descarga un archivo verificando el hash al vuelo.
pub async fn download_one(http: &Http, task: &DownloadTask) -> Result<()> {
    retrying(http, &task.url, || {
        stream_to_part::<Sha1>(
            http,
            &task.url,
            &task.dest,
            task.sha1.as_deref(),
            task.size,
            |_, _| {},
        )
    })
    .await
}

/// Repite `attempt` mientras falle con un error de [`is_retryable`], hasta
/// `ATTEMPTS` veces y esperando más cada vez. Sin red no lo intenta.
async fn retrying<F, Fut>(http: &Http, url: &str, mut attempt: F) -> Result<()>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    if http.is_offline() {
        return Err(Error::Offline {
            url: url.to_owned(),
        });
    }
    let mut last_err = None;
    for n in 1..=ATTEMPTS {
        match attempt().await {
            Ok(()) => return Ok(()),
            Err(e) => {
                let retry = is_retryable(&e);
                tracing::debug!(url = %url, attempt = n, error = %e, "descarga fallida");
                last_err = Some(e);
                if !retry {
                    break;
                }
                tokio::time::sleep(RETRY_DELAY * n).await;
            }
        }
    }
    Err(last_err.expect("al menos un intento"))
}

/// Baja `url` a un `.part` junto a `dest`, comprueba el hash (`expected`, en
/// hexadecimal, si se conoce) y después el tamaño, y lo mueve a `dest`. Si se
/// conoce el tamaño, deja de leer en cuanto el cuerpo lo pasa (o lo anuncia más
/// grande): un flujo sin fin no llena el disco.
/// `progress(escritos, total)` se llama cada `PROGRESS_STEP` bytes y al acabar.
async fn stream_to_part<D: Digest>(
    http: &Http,
    url: &str,
    dest: &Path,
    expected: Option<&str>,
    size: Option<u64>,
    progress: impl Fn(u64, u64),
) -> Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| Error::InvalidPath(dest.display().to_string()))?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| Error::io(parent, e))?;
    let part = part_path(dest);
    let _guard = PartGuard(part.clone());

    let resp = http.send(|c| c.get(url)).await?;
    let mut resp = check_status(resp)?;
    if let Some(size) = size
        && let Some(anunciado) = resp.content_length()
        && anunciado > size
    {
        return Err(tamano_distinto(url, size, anunciado));
    }
    let total = size.or(resp.content_length()).unwrap_or(0);

    // Sin `.await` entre el guardia y la creación: con `tokio::fs::File::create`
    // un aborto mientras el pool creaba el archivo borraba antes de que
    // existiera y el `.part` quedaba huérfano.
    let out = std::fs::File::create(&part).map_err(|e| Error::io(&part, e))?;
    let mut out = tokio::fs::File::from_std(out);
    let mut hasher = D::new();
    let mut written = 0u64;
    let mut reported = 0u64;
    async {
        while let Some(chunk) = resp.chunk().await? {
            written += chunk.len() as u64;
            if let Some(size) = size
                && written > size
            {
                return Err(tamano_distinto(url, size, written));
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
        tokio::fs::rename(&part, dest)
            .await
            .map_err(|e| Error::io(dest, e))
    }
    .await
}

fn tamano_distinto(url: &str, esperado: u64, recibido: u64) -> Error {
    Error::HashMismatch {
        url: url.to_owned(),
        expected: format!("{esperado} bytes"),
        actual: format!("{recibido} bytes"),
    }
}

/// Errores que vale la pena repetir: de red (salvo TLS y certificados), 5xx y
/// hashes que no coinciden.
fn is_retryable(e: &Error) -> bool {
    match e {
        Error::Network(e) => !crate::net::is_permanent(e),
        Error::HashMismatch { .. } => true,
        Error::HttpStatus { status, .. } => *status >= 500,
        _ => false,
    }
}

/// Borra el `.part` al soltarse. Así no queda basura ni si la descarga falla ni
/// si se aborta a medias (`download_all` aborta las demás tras el primer error);
/// tras el `rename` ya no existe y no hace nada.
struct PartGuard(PathBuf);

impl Drop for PartGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn part_path(dest: &Path) -> PathBuf {
    // Único por descarga: dos descargas del mismo destino a la vez no se pisan.
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{:08x}.part", fastrand::u32(..)));
    dest.with_file_name(name)
}

/// Archivo con SHA-256 conocido (Java de Adoptium, actualizaciones).
#[derive(Debug, Clone, Copy)]
pub struct Sha256File<'a> {
    pub url: &'a str,
    /// En hexadecimal.
    pub sha256: &'a str,
    pub size: Option<u64>,
}

/// Descarga un archivo grande con progreso en bytes y comprobación de
/// SHA-256 (y tamaño, si se conoce) antes de moverlo a `dest`. Reintenta
/// errores de red, 5xx y hashes que no coinciden.
pub async fn download_sha256(
    http: &Http,
    file: &Sha256File<'_>,
    dest: &Path,
    progress: impl Fn(u64, u64),
) -> Result<()> {
    retrying(http, file.url, || {
        stream_to_part::<sha2::Sha256>(
            http,
            file.url,
            dest,
            Some(file.sha256),
            file.size,
            &progress,
        )
    })
    .await
}

/// Si `task.dest` se da por válido solo mirando el disco (un `stat`): existe,
/// es un archivo y, si se conoce, coincide el tamaño.
fn valido_por_stat(task: &DownloadTask) -> bool {
    std::fs::metadata(&task.dest)
        .is_ok_and(|meta| meta.is_file() && task.size.is_none_or(|size| meta.len() == size))
}

/// Cada cuántos archivos mirados avisa un hilo de los que ya estaban bien.
const AVISO_CADA: usize = 64;

/// Quita de `tasks` lo que [`valido_por_stat`] da por bueno, conservando el
/// orden (con `Verify::Full` y algún SHA-1 conocido, nada). Hasta `concurrency` hilos de bloqueo (no una tarea por archivo) van
/// tomando el siguiente archivo de la lista hasta acabarla, así que el trabajo
/// se reparte sobre la marcha como con el semáforo de las descargas: con
/// `stat` caros (disco en frío, antivirus, red), aunque solo sea en una parte
/// de los archivos, ningún hilo se queda con un montón de ellos.
/// `al_avanzar(n)` se llama, durante la pasada, con cada `n` > 0 archivos más
/// que ya estaban bien.
async fn pendientes_por_stat(
    tasks: Vec<DownloadTask>,
    concurrency: usize,
    verify: Verify,
    mut al_avanzar: impl FnMut(u64),
) -> Result<Vec<DownloadTask>> {
    // Con `Verify::Full`, lo que tiene SHA-1 hay que leerlo (lo hace
    // `is_valid`) y no basta un `stat`. Si hay algo así, todo va como antes por
    // `is_valid`: la pasada solo retrasaría el inicio de los hashes, que son
    // lo que cuesta (y daría un `stat` de más a cada uno).
    if verify == Verify::Full && tasks.iter().any(|t| t.sha1.is_some()) {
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
                    // Si ya nadie espera (se soltó el futuro), no sigue.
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
    // Se cierra cuando acaban todos los hilos.
    drop(avisos);
    while let Some(n) = recibidos.recv().await {
        al_avanzar(n);
    }
    while let Some(hilo) = hilos.join_next().await {
        hilo.map_err(|e| Error::InvalidInput(format!("tarea interrumpida: {e}")))?;
    }
    Ok(Arc::unwrap_or_clone(tasks)
        .into_iter()
        .zip(validos.iter())
        .filter(|(_, valido)| !valido.load(Ordering::Relaxed))
        .map(|(t, _)| t)
        .collect())
}

/// Desde cuántas tareas compensa ordenar por clave en vez de comparar rutas.
const MIN_PARA_CLAVE: usize = 64;

/// Ordena por `dest` (el orden de [`Path`]) y quita los destinos repetidos,
/// dejando el primero de cada uno.
fn ordenar_por_destino(tasks: &mut Vec<DownloadTask>) {
    if tasks.len() < MIN_PARA_CLAVE || !ordenar_por_clave(tasks) {
        tasks.sort_by(|a, b| a.dest.cmp(&b.dest));
    }
    tasks.dedup_by(|a, b| a.dest == b.dest);
}

/// ¿Es `trozo` un nombre de carpeta o archivo normal (ni vacío, ni `.`, ni
/// `..`, ni con NUL)? Lo que no lo es hace que `Path` ordene distinto que los
/// bytes.
#[cfg(unix)]
fn nombre_normal(trozo: &[u8]) -> bool {
    !trozo.is_empty() && trozo != b"." && trozo != b".." && !trozo.contains(&0)
}

/// Como `tasks.sort_by(|a, b| a.dest.cmp(&b.dest))`, pero sin comparar
/// componentes de `Path` en cada paso: con miles de rutas largas que solo se
/// distinguen al final (los assets), esa comparación era lo que más costaba de
/// `download_all`. Ordena por los 8 primeros bytes de lo que las rutas no
/// comparten y solo desempata con `Path::cmp`.
///
/// En Unix, si el resto de cada ruta tiene componentes normales (sin `//`, `.`,
/// `..`, NUL ni `/` al final), `Path` ordena como los bytes con `/` por debajo
/// de cualquier otro. Si alguna no es así, o no comparten ni un `/`, devuelve
/// `false` sin tocar nada.
#[cfg(unix)]
fn ordenar_por_clave(tasks: &mut Vec<DownloadTask>) -> bool {
    use std::os::unix::ffi::OsStrExt;
    fn bytes(t: &DownloadTask) -> &[u8] {
        t.dest.as_os_str().as_bytes()
    }
    // Lo común a todas, recortado hasta su último `/`: ahí empieza un
    // componente igual en todas, así que da igual cómo sea y solo cuenta el resto.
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
            .map(|&(_, i)| viejas[i].take().expect("cada una una vez")),
    );
    true
}

/// Fuera de Unix `Path` entiende más separadores y prefijos: se compara como siempre.
#[cfg(not(unix))]
#[allow(clippy::ptr_arg)]
fn ordenar_por_clave(_: &mut Vec<DownloadTask>) -> bool {
    false
}

/// Descarga lo que falte de `tasks` con `concurrency` descargas a la vez.
/// Primero mira el disco con unos pocos hilos (no una tarea por archivo) y
/// solo crea tareas para lo que falta o hay que hashear.
/// `progress(hechas, total)` se llama durante esa pasada a medida que se ven
/// archivos que ya estaban bien, y luego tras cada archivo descargado o
/// comprobado con hash.
/// Devuelve el número de archivos descargados.
pub async fn download_all(
    http: &Http,
    tasks: Vec<DownloadTask>,
    concurrency: usize,
    verify: Verify,
    progress: impl Fn(u64, u64) + Send + Sync + 'static,
) -> Result<usize> {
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
    let semaphore = Arc::new(Semaphore::new(concurrency.max(1)));
    let mut set = JoinSet::new();

    for task in pendientes {
        let http = http.clone();
        let semaphore = semaphore.clone();
        let done = done.clone();
        let progress = progress.clone();
        set.spawn(async move {
            let _permit = semaphore.acquire_owned().await.expect("semáforo abierto");
            let downloaded = if is_valid(&task, verify).await {
                false
            } else {
                download_one(&http, &task).await?;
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
                first_err.get_or_insert(Error::InvalidInput(format!("tarea de descarga: {e}")));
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
        // Segunda vez: nada que descargar (expect(1) lo comprueba al soltar el servidor).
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

    /// Anota cada aviso de progreso `(hechas, total)`.
    fn avisos() -> (Vistos, impl Fn(u64, u64) + Send + Sync + 'static) {
        let v = Arc::new(std::sync::Mutex::new(Vec::new()));
        let w = v.clone();
        (v, move |d, t| w.lock().unwrap().push((d, t)))
    }

    #[tokio::test]
    async fn si_ya_esta_todo_no_toca_la_red_y_el_progreso_llega_al_total() {
        let dir = tempfile::tempdir().unwrap();
        // Sin red: si intentara bajar algo fallaría con «sin conexión».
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
        // Sin SHA-1 conocido, el tamaño sí basta.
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
                // Falta (se baja).
                0 if i % 2 == 0 => {}
                // Con otro tamaño (se baja).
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
        // Primero los 6 que ya estaban (durante la pasada) y luego uno por cada bajado.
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
        // Por tamaño se da por bueno; con el hash completo, no.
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

    /// `Http` sin reintentos propios: cada petición que llega al servidor es un
    /// intento de `download_one`/`download_sha256`.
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

    /// Nombres de los `.part` que queden en `dir`.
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
        // Mismo tamaño que "bueno" pero otro contenido: un archivo corrupto.
        std::fs::write(&dest, b"malo!").unwrap();
        let task = DownloadTask {
            url: String::new(),
            dest: dest.clone(),
            sha1: Some(sha1_hex(b"bueno")),
            size: Some(5),
        };
        assert!(is_valid(&task, Verify::Size).await);
        assert!(!is_valid(&task, Verify::Full).await);

        // El hash se compara sin distinguir mayúsculas.
        std::fs::write(&dest, b"bueno").unwrap();
        let mayus = DownloadTask {
            sha1: Some(sha1_hex(b"bueno").to_uppercase()),
            ..task.clone()
        };
        assert!(is_valid(&mayus, Verify::Full).await);

        // Sin hash conocido, `Full` se queda en el tamaño.
        let sin_hash = DownloadTask {
            sha1: None,
            ..task.clone()
        };
        assert!(is_valid(&sin_hash, Verify::Full).await);

        // Tamaño distinto: inválido en los dos modos, sin llegar a leer.
        let otro_tamano = DownloadTask {
            size: Some(6),
            ..task.clone()
        };
        assert!(!is_valid(&otro_tamano, Verify::Size).await);
        assert!(!is_valid(&otro_tamano, Verify::Full).await);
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
        // Más de dos `PROGRESS_STEP` para que haya avisos intermedios.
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

    /// Servidor HTTP a mano (wiremock no sabe dejar un cuerpo a medias):
    /// `/lento` manda las cabeceras y unos bytes y se queda colgado; el resto
    /// responde 404 en cuanto hay un `.part` en `dir`, es decir, cuando la
    /// descarga lenta ya está escribiendo.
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
}
