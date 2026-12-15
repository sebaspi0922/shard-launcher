//! SHA-1 de los archivos de contenido instalados, con caché en memoria.
//!
//! Abrir la pestaña Contenido pide el SHA-1 de cada jar (iconos, versiones
//! nuevas) y hasta ahora se releía todo en cada apertura. Aquí se recuerda el
//! hash de cada archivo mientras no cambie, y lo que falta se calcula en
//! paralelo. El resultado es siempre el SHA-1 del contenido actual del archivo:
//! la caché solo vale si coinciden la ruta canónica, el tamaño, la fecha de
//! modificación en nanosegundos y (en Unix) el inodo; y no se guarda el hash de
//! un archivo tocado hace menos de [`MARGEN_RECIENTE`] (una fecha con poca
//! resolución no distinguiría una segunda escritura del mismo tamaño, ni la que
//! llega mientras se lee).
//!
//! Límite conocido: no se nota un archivo que cambia de contenido sin cambiar
//! de tamaño, de fecha ni de inodo. Pasa al reescribirlo en el sitio
//! restaurándole a mano la misma fecha, y también al borrarlo y crear otro con
//! el mismo nombre, tamaño y fecha: en Windows siempre (no hay inodo) y en
//! Unix cuando el sistema de archivos reutiliza el inodo recién liberado (ext4
//! lo hace). Lo normal, copiar o actualizar un jar, cambia al menos la fecha.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinSet;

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
}

impl Sello {
    /// `None` si no se puede conocer (el llamador calcula el hash sin caché).
    fn de(ruta: &Path) -> Option<Self> {
        let ruta = std::fs::canonicalize(ruta).ok()?;
        let meta = std::fs::metadata(&ruta).ok()?;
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
        let inodo = {
            use std::os::unix::fs::MetadataExt;
            Some(meta.ino())
        };
        #[cfg(not(unix))]
        let inodo = None;
        Some(Self {
            ruta,
            len: meta.len(),
            mtime_ns,
            inodo,
        })
    }

    /// Se puede fiar de este sello para recordar un hash.
    fn es_estable(&self) -> bool {
        let ahora = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        // También rechaza las fechas en el futuro.
        ahora.saturating_sub(self.mtime_ns) >= MARGEN_RECIENTE.as_nanos() && self.mtime_ns <= ahora
    }
}

/// Caché de SHA-1 por archivo; vive en el [`Core`].
#[derive(Default)]
pub(crate) struct HashCache {
    hashes: std::sync::Mutex<HashMap<PathBuf, (Sello, String)>>,
    /// Una tanda a la vez: dos pestañas que piden lo mismo no lo hashean dos veces.
    tanda: Mutex<()>,
    /// Archivos leídos de verdad (para comprobar en las pruebas que no se repiten).
    #[cfg(test)]
    leidos: std::sync::atomic::AtomicUsize,
}

impl HashCache {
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
}

impl Core {
    /// SHA-1 de cada archivo, en el mismo orden y con los mismos errores que
    /// llamar a [`sha1_file`] uno por uno, pero sin releer los que no
    /// cambiaron desde la última vez y leyendo los demás en paralelo.
    pub(crate) async fn sha1_cached(&self, paths: &[PathBuf]) -> Vec<Result<String>> {
        let cache = &self.inner.hashes;
        let _tanda = cache.tanda.lock().await;

        let mut out: Vec<Option<Result<String>>> = (0..paths.len()).map(|_| None).collect();
        let mut faltan: Vec<(usize, PathBuf, Option<Sello>)> = Vec::new();
        for (i, (ruta, sello)) in sellos(paths).await.into_iter().enumerate() {
            match sello.as_ref().and_then(|s| cache.buscar(s)) {
                Some(hash) => out[i] = Some(Ok(hash)),
                None => faltan.push((i, ruta, sello)),
            }
        }

        let permisos = Arc::new(Semaphore::new(
            std::thread::available_parallelism()
                .map_or(4, usize::from)
                .min(MAX_PARALELO),
        ));
        let mut tareas = JoinSet::new();
        for (i, ruta, sello) in faltan {
            #[cfg(test)]
            cache
                .leidos
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let permisos = permisos.clone();
            tareas.spawn(async move {
                let _permiso = permisos.acquire().await;
                let hash = sha1_file(&ruta).await;
                (i, sello, hash)
            });
        }
        while let Some(res) = tareas.join_next().await {
            let (i, sello, hash) = match res {
                Ok(t) => t,
                Err(e) => {
                    // Un pánico en una tarea: el resto de huecos se rellena abajo.
                    tracing::warn!(error = %e, "tarea de SHA-1 interrumpida");
                    continue;
                }
            };
            if let (Ok(h), Some(antes)) = (&hash, sello) {
                // Si cambia mientras se lee, su sello (hecho antes) ya no coincidirá.
                if antes.es_estable() {
                    cache.guardar(antes, h.clone());
                }
            }
            out[i] = Some(hash);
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
    use crate::proptest_util::config;
    use crate::secrets::MemoryStore;
    use crate::{Core, Options};

    fn sha1_hex(data: &[u8]) -> String {
        hex::encode(Sha1::digest(data))
    }

    async fn core(dir: &Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap()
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

    #[tokio::test]
    async fn un_archivo_recien_escrito_no_se_recuerda() {
        // Con fechas de poca resolución, dos escrituras seguidas del mismo
        // tamaño parecerían la misma: se lee siempre. Depende del reloj: solo
        // pasa si entre escribir y hashear hay menos de MARGEN_RECIENTE, así
        // que en una máquina muy cargada podría fallar; el rechazo estable
        // (fecha futura) lo cubre el test de al lado.
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        // Misma fecha (de ahora) y mismo tamaño en las dos escrituras.
        let ahora = SystemTime::now();
        std::fs::write(&a, b"aaaa").unwrap();
        poner_fecha(&a, ahora);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"aaaa"));
        std::fs::write(&a, b"bbbb").unwrap();
        poner_fecha(&a, ahora);
        assert_eq!(uno(&core, &a).await.unwrap(), sha1_hex(b"bbbb"));
        assert_eq!(leidos(&core), 2);
    }

    #[tokio::test]
    async fn un_archivo_con_fecha_en_el_futuro_no_se_recuerda() {
        // No depende del reloj de pared: una fecha futura nunca es estable.
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = dir.path().join("a.jar");
        let futuro = SystemTime::now() + Duration::from_secs(3600);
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

    #[tokio::test]
    async fn dos_peticiones_a_la_vez_leen_cada_archivo_una_sola_vez() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let rutas: Vec<PathBuf> = (0..12)
            .map(|i| {
                let r = dir.path().join(format!("m{i}.jar"));
                escribir_viejo(&r, format!("mod {i}").as_bytes(), i);
                r
            })
            .collect();
        let (x, y) = tokio::join!(core.sha1_cached(&rutas), core.sha1_cached(&rutas));
        for (i, (x, y)) in x.iter().zip(&y).enumerate() {
            let esperado = sha1_hex(format!("mod {i}").as_bytes());
            assert_eq!(
                (x.as_ref().unwrap(), y.as_ref().unwrap()),
                (&esperado, &esperado)
            );
        }
        assert_eq!(leidos(&core), 12);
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
