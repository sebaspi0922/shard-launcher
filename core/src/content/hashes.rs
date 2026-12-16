//! SHA-1 de los archivos de contenido instalados, con caché en memoria.
//!
//! Abrir la pestaña Contenido pide el SHA-1 de cada jar (iconos, versiones
//! nuevas) y hasta ahora se releía todo en cada apertura. Aquí se recuerda el
//! hash de cada archivo mientras no cambie, y lo que falta se calcula en
//! paralelo (con un tope común a todas las peticiones, sin que unas esperen a
//! otras: lo que piden dos a la vez se lee una sola vez). El resultado es
//! siempre el SHA-1 del contenido actual del archivo: la caché solo vale si
//! coinciden la ruta canónica, el tamaño, la fecha de modificación en
//! nanosegundos y (en Unix) el inodo y la fecha de cambio; y no se guarda el
//! hash de un archivo tocado hace menos de [`MARGEN_RECIENTE`] (una fecha con
//! poca resolución no distinguiría una segunda escritura del mismo tamaño, ni
//! la que llega mientras se lee).
//!
//! Límite conocido: no se nota un archivo que cambia de contenido sin que
//! cambie nada de lo que se mira. En Unix se mira también la fecha de cambio
//! de los metadatos (`ctime`), que el sistema pone al escribir y que no se
//! puede restaurar a mano: reescribir un jar en el sitio y devolverle su
//! fecha (`cp -p`, fechas de un zip) la cambia, y borrar y crear otro con el
//! mismo nombre, tamaño y fecha también (el archivo nuevo tiene `ctime` nuevo,
//! aunque el inodo se reutilice). En Windows la biblioteca estándar no da esa
//! fecha, así que ahí sí se escapan dos casos: reescribir el jar en el sitio
//! con el mismo tamaño y restaurándole la misma fecha, y borrarlo y crear otro
//! con el mismo nombre, tamaño y fecha (no hay inodo que lo delate). Para que
//! un fallo así no quede guardado, [`Core::sha1_fresco`] lee siempre del disco
//! (identificar archivos lo usa, porque persiste el hash en `content.json`).
//! Lo normal, copiar o actualizar un jar, cambia al menos la fecha.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::{OnceCell, Semaphore};
use tokio::task::JoinSet;

use super::manage::{InstalledContent, disk_path};
use crate::Result;
use crate::download::sha1_file;
use crate::fsutil::blocking;
use crate::launcher::Core;

/// Un archivo tocado hace menos de esto no se guarda en la caché.
const MARGEN_RECIENTE: Duration = Duration::from_secs(2);
/// Tope de archivos recordados; al pasarlo se vacía (se rehace sola).
const MAX_ENTRADAS: usize = 20_000;
/// Archivos que se leen a la vez como mucho.
const MAX_PARALELO: usize = 8;

/// Lo que identifica una versión del archivo en disco.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sello {
    ruta: PathBuf,
    len: u64,
    mtime_ns: u128,
    /// Inodo (solo Unix).
    inodo: Option<u64>,
    /// Fecha de cambio de los metadatos (`ctime`, ns; solo Unix): se mueve con
    /// toda escritura aunque se restaure la fecha de modificación.
    cambio_ns: Option<u128>,
}

impl Sello {
    /// `None` si no se puede conocer (el llamador calcula el hash sin caché).
    fn de(ruta: &Path) -> Option<Self> {
        let ruta = std::fs::canonicalize(ruta).ok()?;
        // Se abre el archivo (y se miran los datos del archivo abierto): si no
        // se puede leer no hay sello, y el hash se pide al disco para dar el
        // mismo error de siempre en vez de uno recordado.
        let meta = std::fs::File::open(&ruta).ok()?.metadata().ok()?;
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
        #[cfg(not(unix))]
        let (inodo, cambio_ns) = (None, None);
        Some(Self {
            ruta,
            len: meta.len(),
            mtime_ns,
            inodo,
            cambio_ns,
        })
    }

    /// Se puede fiar de este sello para recordar un hash: la más reciente de
    /// las dos fechas (modificación y cambio) ya quedó atrás del margen.
    fn es_estable(&self, ahora_ns: u128) -> bool {
        fecha_estable(self.mtime_ns.max(self.cambio_ns.unwrap_or(0)), ahora_ns)
    }
}

/// Una fecha de modificación (ns desde la época) vale para recordar el hash si
/// es anterior a `ahora` en al menos [`MARGEN_RECIENTE`]; una futura, no.
fn fecha_estable(mtime_ns: u128, ahora_ns: u128) -> bool {
    ahora_ns
        .checked_sub(mtime_ns)
        .is_some_and(|edad| edad >= MARGEN_RECIENTE.as_nanos())
}

/// Una lectura en curso, a la que se suman los que piden el mismo archivo.
type Celda = Arc<OnceCell<Option<String>>>;

/// Caché de SHA-1 por archivo; vive en el [`Core`].
pub(crate) struct HashCache {
    hashes: std::sync::Mutex<HashMap<PathBuf, (Sello, String)>>,
    /// Lecturas en curso por ruta canónica: quien pide un archivo que ya se
    /// está leyendo espera ese resultado en vez de leerlo otra vez, sin
    /// bloquear a quien pide otros archivos.
    en_curso: std::sync::Mutex<HashMap<PathBuf, (Sello, Celda)>>,
    /// Lecturas simultáneas, para todas las peticiones juntas.
    permisos: Semaphore,
    /// Archivos leídos de verdad (para comprobar en las pruebas que no se repiten).
    #[cfg(test)]
    leidos: std::sync::atomic::AtomicUsize,
    /// Cuánto se adelanta el reloj en las pruebas (ns): los archivos recién
    /// escritos tienen `ctime` de ahora, y así se hacen "viejos" sin esperar.
    #[cfg(test)]
    adelanto_ns: std::sync::atomic::AtomicU64,
}

impl Default for HashCache {
    fn default() -> Self {
        Self {
            hashes: std::sync::Mutex::default(),
            en_curso: std::sync::Mutex::default(),
            permisos: Semaphore::new(
                std::thread::available_parallelism()
                    .map_or(4, usize::from)
                    .min(MAX_PARALELO),
            ),
            #[cfg(test)]
            leidos: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            adelanto_ns: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

/// Quita la lectura en curso al terminar (o al cancelarse).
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
    /// Solo pruebas: adelanta el reloj de la caché (los archivos recién
    /// escritos tienen `ctime` de ahora; así pasan a ser viejos sin esperar).
    #[cfg(test)]
    pub(crate) fn adelantar_reloj(&self, d: Duration) {
        self.adelanto_ns.fetch_add(
            u64::try_from(d.as_nanos()).unwrap(),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    /// Solo pruebas: deja en la caché un hash (equivocado) con el sello de ahora
    /// del archivo, como un cambio que el sello no llega a ver.
    #[cfg(test)]
    pub(crate) fn envenenar(&self, ruta: &Path, hash: &str) {
        self.guardar(Sello::de(ruta).unwrap(), hash.into());
    }

    /// La hora de ahora, en ns desde la época.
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
        if hashes.len() >= MAX_ENTRADAS {
            hashes.clear();
        }
        hashes.insert(sello.ruta.clone(), (sello, hash));
    }

    /// Se suma a la lectura en curso de este archivo o abre una nueva (y
    /// entonces devuelve quien la cierra).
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

    /// Lee el archivo de verdad, de a `MAX_PARALELO` como mucho.
    async fn leer(&self, ruta: &Path) -> Result<String> {
        // El semáforo no se cierra nunca: `acquire` solo falla si se cierra.
        let _permiso = self.permisos.acquire().await;
        #[cfg(test)]
        self.leidos
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        sha1_file(ruta).await
    }

    /// Lee el archivo sin mirar lo recordado y deja el resultado en la caché
    /// (si el sello es estable), así que corrige una entrada que se haya quedado vieja.
    async fn calcular_fresco(&self, ruta: &Path, sello: Option<Sello>) -> Result<String> {
        let hash = self.leer(ruta).await?;
        if let Some(sello) = sello
            && sello.es_estable(self.ahora_ns())
        {
            self.guardar(sello, hash.clone());
        }
        Ok(hash)
    }

    /// El hash de un archivo que no estaba en la caché.
    async fn calcular(&self, ruta: &Path, sello: Option<Sello>) -> Result<String> {
        let Some(sello) = sello else {
            return self.leer(ruta).await;
        };
        // Otra petición pudo terminarlo mientras esta esperaba.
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
                    // Si cambia mientras se lee, su sello (hecho antes) ya no coincidirá.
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
            // La lectura a la que se sumó falló: se lee aquí, con su propio error.
            (None, None) => self.leer(ruta).await,
        }
    }
}

impl Core {
    /// SHA-1 de cada archivo, en el mismo orden y con los mismos errores que
    /// llamar a [`sha1_file`] uno por uno, pero sin releer los que no
    /// cambiaron desde la última vez y leyendo los demás en paralelo. Las
    /// peticiones a la vez no se esperan entre sí: solo comparten la lectura
    /// de los archivos que piden los dos.
    pub(crate) async fn sha1_cached(&self, paths: &[PathBuf]) -> Vec<Result<String>> {
        self.sha1_en_paralelo(paths, false).await
    }

    /// Como [`Core::sha1_cached`], pero lee siempre del disco (y deja lo leído
    /// en la caché). Para lo que guarda el hash en disco: un error de la caché
    /// no debe quedar persistido.
    pub(crate) async fn sha1_fresco(&self, paths: &[PathBuf]) -> Vec<Result<String>> {
        self.sha1_en_paralelo(paths, true).await
    }

    async fn sha1_en_paralelo(&self, paths: &[PathBuf], fresco: bool) -> Vec<Result<String>> {
        let cache = &self.inner.hashes;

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
                // Un pánico en una tarea: su hueco se rellena abajo.
                Err(e) => tracing::warn!(error = %e, "tarea de SHA-1 interrumpida"),
            }
        }
        drop(tareas);

        let mut resultado = Vec::with_capacity(paths.len());
        for (i, r) in out.into_iter().enumerate() {
            resultado.push(match r {
                Some(r) => r,
                // La tarea no terminó: se hace como antes, sin caché.
                None => sha1_file(&paths[i]).await,
            });
        }
        resultado
    }
}

impl Core {
    /// El SHA-1 de cada archivo de contenido de la instancia, en orden, con el
    /// primer error por posición (ruta no válida o archivo ilegible): el mismo
    /// que daría hacerlo de uno en uno. Más allá de una ruta no válida no se
    /// lee nada. `fresco` salta lo recordado (ver [`Core::sha1_fresco`]).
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

/// El sello de cada ruta (una sola pasada fuera del hilo asíncrono).
async fn sellos(paths: &[PathBuf]) -> Vec<(PathBuf, Option<Sello>)> {
    let copia = paths.to_vec();
    let hecho = blocking(move || {
        Ok(copia
            .into_iter()
            .map(|p| (p.clone(), Sello::de(&p)))
            .collect())
    });
    // Si la tarea falla no hay sellos: todo se calcula sin caché.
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
    use sha1::{Digest, Sha1};

    use super::*;
    use crate::content::ContentKind;
    use crate::proptest_util::config;
    use crate::secrets::MemoryStore;
    use crate::{Core, Options};

    fn sha1_hex(data: &[u8]) -> String {
        hex::encode(Sha1::digest(data))
    }

    /// Un núcleo cuyo reloj de la caché va una hora adelantado: los archivos
    /// que crean las pruebas (con `ctime` de ahora) ya cuentan como viejos.
    async fn core(dir: &Path) -> Core {
        let core = Core::open(Options {
            data_dir: Some(dir.to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        core.inner.hashes.adelantar_reloj(Duration::from_secs(3600));
        core
    }

    /// Una fecha antigua (fuera del margen reciente) más `segundos`; la misma
    /// en cada llamada, para poder repetirla en dos archivos.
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

    /// Escribe `datos` y deja el archivo con una fecha antigua (cacheable).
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
        // Con un "ahora" fijo: no depende del reloj de pared.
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
        // Una fecha futura nunca es estable (comprueba que la caché consulta
        // `es_estable` al guardar). Un día por delante: más que el reloj
        // adelantado del núcleo de prueba, sea cual sea la hora de la máquina.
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

    #[cfg(unix)]
    #[tokio::test]
    async fn sustituir_por_otro_archivo_con_el_mismo_tamano_y_fecha_da_el_hash_nuevo() {
        // Como al copiar un jar conservando su fecha: otro inodo, todo lo demás igual.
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

    /// Reescribe `ruta` en el sitio (mismo inodo) con `datos` y le devuelve la
    /// fecha de modificación de antes, como `cp -p` o las fechas de un zip.
    /// Espera a que la fecha de cambio avance (el reloj del sistema de archivos
    /// puede ir a saltos de varios ms).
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
        // Mismo inodo, mismo tamaño y misma fecha de modificación: solo la fecha
        // de cambio delata la escritura.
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
        // Fecha de modificación vieja pero cambio de hace un momento (como tras
        // restaurar la fecha a mano): no se recuerda hasta pasado el margen.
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
        // Se estropea la entrada a propósito: como un cambio que el sello no ve.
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
        // Como al pedir el hash de uno en uno (lo que hacía `main`): un archivo
        // ilegible antes de una ruta no válida da el error de E/S; después, el de ruta.
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let game_dir = dir.path();
        std::fs::create_dir_all(game_dir.join("mods")).unwrap();
        escribir_viejo(&game_dir.join("mods/ok.jar"), b"ok", 0);
        let ok = contenido(ContentKind::Mod, "ok.jar");
        let falta = contenido(ContentKind::Mod, "falta.jar");
        // Un modpack no tiene ruta en disco.
        let modpack = contenido(ContentKind::Modpack, "pack");
        // La ruta como la arma el código (en Windows, con `\`), no a mano.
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
        // Con fecha distinta, como en la realidad: con la misma, el mismo
        // tamaño y un inodo reutilizado (o sin inodo, en Windows) el sello
        // coincidiría y no habría forma de notarlo.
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
        // Quitar el permiso no cambia ruta, tamaño, fecha ni inodo.
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&a).is_ok() {
            return; // root (o similar) lo lee igual: nada que probar.
        }
        let error = sha1_file(&a).await.unwrap_err().to_string();
        let r = uno(&core, &a).await;
        // Se restaura antes de comprobar, para que el directorio se pueda borrar.
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(r.unwrap_err().to_string(), error);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"contenido"));
    }

    /// Dos peticiones a la vez, la primera con los archivos `0..hasta_x` y la
    /// segunda con `desde_y..total`. Las lecturas se retienen hasta que las dos
    /// han salido a pedirlas, así que se solapan siempre (con archivos pequeños,
    /// una acabaría antes de que la otra empezara).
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
        // Una petición se queda esperando para leer (todos los permisos retenidos)...
        let permisos = &core.inner.hashes.permisos;
        let todos = permisos
            .acquire_many(permisos.available_permits() as u32)
            .await;
        let detenida = tokio::spawn({
            let (core, ruta) = (core.clone(), rutas[1].clone());
            async move { core.sha1_cached(&[ruta]).await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        // ...y otra, con otro archivo, no tiene por qué esperarla.
        let r = tokio::time::timeout(Duration::from_secs(5), core.sha1_cached(&rutas[..1])).await;
        assert!(r.expect("esperó a la otra petición")[0].is_ok());
        drop(todos);
        assert!(detenida.await.unwrap()[0].is_ok());
    }

    #[derive(Debug, Clone)]
    enum Op {
        /// Escribe `datos` en el sitio.
        Escribir {
            archivo: usize,
            datos: Vec<u8>,
        },
        /// Sustituye el archivo por otro nuevo (como al actualizar un mod).
        Reemplazar {
            archivo: usize,
            datos: Vec<u8>,
        },
        Borrar(usize),
        Consultar,
    }

    fn op() -> impl Strategy<Value = Op> {
        // Pocos bytes: así se repite el tamaño (y el contenido) a menudo.
        let datos = prop::collection::vec(0u8..2, 0..3);
        prop_oneof![
            4 => (0..3usize, datos.clone())
                .prop_map(|(archivo, datos)| Op::Escribir { archivo, datos }),
            2 => (0..3usize, datos).prop_map(|(archivo, datos)| Op::Reemplazar { archivo, datos }),
            1 => (0..3usize).prop_map(Op::Borrar),
            4 => Just(Op::Consultar),
        ]
    }

    /// Con cualquier secuencia de escribir, reemplazar, borrar y consultar, el
    /// hash que se da es siempre el del contenido que hay en ese momento.
    #[test]
    fn el_hash_es_siempre_el_del_contenido_actual() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let core = rt.block_on(core(dir.path()));
        let caso = std::cell::Cell::new(0u32);
        TestRunner::new(config(96))
            .run(&prop::collection::vec(op(), 1..24), |ops| {
                caso.set(caso.get() + 1);
                let base = dir.path().join(format!("caso{}", caso.get()));
                std::fs::create_dir_all(&base).unwrap();
                let ruta = |a: usize| base.join(format!("m{a}.jar"));
                let mut modelo: [Option<Vec<u8>>; 3] = [None, None, None];
                let mut reloj = 100u64;
                // Cada escritura trae su fecha (antigua, para que se recuerde).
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
                        Op::Consultar => {
                            let rutas: Vec<PathBuf> = (0..3).map(ruta).collect();
                            let r = rt.block_on(core.sha1_cached(&rutas));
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
