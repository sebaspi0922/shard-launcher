//! Caché del sondeo de Java: `java -XshowSettings:properties -version` arranca
//! una JVM entera (decenas de ms) y cada lanzamiento lo repetía para la misma
//! Java de siempre. Se guarda `(versión, proveedor)` en `<datos>/cache/java-probe.json`.
//!
//! Nunca debe dar una versión equivocada, así que la huella no es solo el
//! ejecutable: `bin/java` es un lanzador pequeño y la versión la fija la JVM
//! de `lib/`. La huella junta tamaño y mtime (ns) del ejecutable, del archivo
//! `release` y de los que contienen la JVM y las clases base; si cualquiera
//! cambia (o aparece o desaparece), se sondea de verdad. En Unix la huella
//! incluye también los permisos, para no aceptar una Java que ya no se puede
//! ejecutar. Un archivo tocado hace poco no se guarda: su mtime podría
//! repetirse tras otra escritura. Un `java` sin ninguno de esos archivos
//! (un shim de jenv/asdf/mise, el stub `javapath` de Windows) tampoco se
//! guarda: su versión depende del entorno y la huella no la vería cambiar.
//! Solo se guardan sondeos que salieron bien; los fallos se repiten siempre.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{JavaInstall, JavaSource, parse_major, probe};
use crate::Result;
use crate::fsutil::{blocking, write_json};

const FORMAT: u32 = 1;
/// Entradas máximas; al pasar se descartan las de Javas que ya no existen y,
/// si aún sobran, las primeras por ruta.
const MAX_ENTRIES: usize = 64;
/// Un archivo modificado hace menos que esto no se guarda en la caché.
const RECENT: Duration = Duration::from_secs(5);
/// Archivos de la Java (relativos a su carpeta home) que fijan su versión:
/// metadatos, imagen de módulos (9+), `rt.jar` (8) y la JVM de cada
/// disposición conocida (Linux, macOS y Windows).
const WATCHED: &[&str] = &[
    "release",
    "lib/modules",
    "lib/rt.jar",
    "jre/lib/rt.jar",
    "lib/server/libjvm.so",
    "lib/server/libjvm.dylib",
    "bin/server/jvm.dll",
    "jre/lib/server/libjvm.so",
    "jre/lib/amd64/server/libjvm.so",
    "jre/lib/aarch64/server/libjvm.so",
    "jre/bin/server/jvm.dll",
];

#[derive(Debug, Default, Serialize, Deserialize)]
struct Disk {
    format: u32,
    entries: BTreeMap<String, Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    /// Huella de los archivos vigilados cuando se sondeó.
    stamp: String,
    version: String,
    vendor: Option<String>,
}

/// Huella de una Java y si es demasiado reciente para guardarla.
struct Print {
    key: String,
    stamp: String,
    recent: bool,
}

/// Caché de sondeos de un uso (una búsqueda de Java): se carga una vez, se
/// consulta desde varias tareas y se guarda al final si cambió algo.
pub(crate) struct ProbeCache {
    file: PathBuf,
    entries: Mutex<BTreeMap<String, Entry>>,
    dirty: AtomicBool,
}

impl ProbeCache {
    /// Lee la caché; un archivo ausente, ilegible o de otro formato es una caché vacía.
    pub(crate) async fn load(file: PathBuf) -> Self {
        let disk = crate::fsutil::read_json::<Disk>(&file)
            .await
            .ok()
            .flatten()
            .filter(|d| d.format == FORMAT)
            .unwrap_or_default();
        Self {
            file,
            entries: Mutex::new(disk.entries),
            dirty: AtomicBool::new(false),
        }
    }

    /// Como [`probe`], sin lanzar la JVM si la Java no ha cambiado desde la última vez.
    pub(crate) async fn probe(&self, java: &Path) -> Result<JavaInstall> {
        let target = java.to_path_buf();
        // La huella se toma antes de sondear: si la Java cambia durante el
        // sondeo, la siguiente vez no coincidirá.
        let print = blocking(move || Ok(fingerprint(&target)))
            .await
            .ok()
            .flatten();
        if let Some(print) = &print
            && let Some(hit) = self.lookup(print)
            && let Some(major) = parse_major(&hit.version)
        {
            return Ok(JavaInstall {
                path: java.to_path_buf(),
                major,
                version: hit.version,
                vendor: hit.vendor,
                source: JavaSource::System,
            });
        }
        let install = probe(java).await?;
        if let Some(print) = print
            && !print.recent
        {
            self.store(print, &install);
        }
        Ok(install)
    }

    fn lookup(&self, print: &Print) -> Option<Entry> {
        let entries = self.entries.lock().ok()?;
        entries
            .get(&print.key)
            .filter(|e| e.stamp == print.stamp)
            .cloned()
    }

    fn store(&self, print: Print, install: &JavaInstall) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.insert(
            print.key,
            Entry {
                stamp: print.stamp,
                version: install.version.clone(),
                vendor: install.vendor.clone(),
            },
        );
        self.dirty.store(true, Ordering::Release);
    }

    /// Guarda la caché si cambió. Un fallo (carpeta de solo lectura) no importa.
    pub(crate) async fn save(&self) {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let mut entries = match self.entries.lock() {
            Ok(e) => e.clone(),
            Err(_) => return,
        };
        if entries.len() > MAX_ENTRIES {
            entries.retain(|key, _| Path::new(key).exists());
            while entries.len() > MAX_ENTRIES {
                entries.pop_first();
            }
        }
        let disk = Disk {
            format: FORMAT,
            entries,
        };
        if let Err(e) = write_json(&self.file, &disk).await {
            tracing::debug!(error = %e, "no se pudo guardar la caché del sondeo de Java");
        }
    }
}

/// Clave (ruta canónica) y huella de la Java en `java`; `None` si no se puede
/// fijar con seguridad (ruta no UTF-8, sin metadatos, mtime ilegible, o sin
/// ningún archivo vigilado junto al ejecutable: un lanzador o shim).
fn fingerprint(java: &Path) -> Option<Print> {
    let exe = std::fs::canonicalize(java).ok()?;
    let key = exe.to_str()?.to_owned();
    let home = exe.parent()?.parent()?;
    let now = SystemTime::now();
    let mut stamp = String::new();
    let mut recent = false;
    let mut vigilados = 0;
    let files = std::iter::once(exe.clone()).chain(WATCHED.iter().map(|rel| home.join(rel)));
    for (i, path) in files.enumerate() {
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {
                let modified = meta.modified().ok()?;
                let nanos = modified.duration_since(UNIX_EPOCH).ok()?.as_nanos();
                // Del futuro (reloj movido) también cuenta como reciente.
                recent |= now
                    .duration_since(modified)
                    .map_or(true, |age| age < RECENT);
                stamp.push_str(&format!("{i}:{}:{nanos}", meta.len()));
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    stamp.push_str(&format!(":{:o}", meta.permissions().mode()));
                }
                stamp.push(';');
                vigilados += usize::from(i > 0);
            }
            // El ejecutable tiene que existir; el resto de archivos puede no estar.
            _ if i == 0 => return None,
            _ => {}
        }
    }
    // Sin ningún archivo vigilado no hay nada que delate un cambio de versión.
    if vigilados == 0 {
        return None;
    }
    Some(Print { key, stamp, recent })
}

/// Ayudas de los tests de la huella, para todas las plataformas.
#[cfg(test)]
mod auxiliares {
    use super::*;

    /// Instante fijo y viejo (2023) para que ningún archivo cuente como reciente.
    pub(super) fn viejo(segundos_mas: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_700_000_000 + segundos_mas)
    }

    pub(super) fn fijar_mtime(path: &Path, t: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    /// Crea un archivo vacío (y sus carpetas) con la fecha dada.
    pub(super) fn vacio(path: &Path, mtime: SystemTime) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        fijar_mtime(path, mtime);
    }
}

/// La huella no ejecuta nada: se prueba igual en Linux, macOS y Windows.
#[cfg(test)]
mod huella {
    use super::auxiliares::*;
    use super::*;

    fn huella(java: &Path) -> Print {
        fingerprint(java).expect("debía poder tomar la huella")
    }

    /// Disposiciones conocidas: ejecutable (desde la raíz) y un archivo
    /// vigilado (desde el home, que es la carpeta que contiene `bin/`).
    const DISPOSICIONES: &[(&str, &str, &str)] = &[
        ("linux", "bin/java", "lib/server/libjvm.so"),
        ("linux, solo modules", "bin/java", "lib/modules"),
        ("macos", "Contents/Home/bin/java", "lib/server/libjvm.dylib"),
        ("macos, release", "Contents/Home/bin/java", "release"),
        ("windows", "bin/java.exe", "bin/server/jvm.dll"),
        ("windows, java 8", "bin/java.exe", "jre/bin/server/jvm.dll"),
        ("java 8 en jre/", "jre/bin/java", "lib/rt.jar"),
        (
            "java 8 completa",
            "bin/java",
            "jre/lib/amd64/server/libjvm.so",
        ),
    ];

    /// Crea `exe` y `vigilado` (vacíos y viejos) bajo `raiz`; devuelve el ejecutable.
    fn montar(raiz: &Path, exe: &str, vigilado: &str) -> (PathBuf, PathBuf) {
        let java = raiz.join(exe);
        let home = java.parent().unwrap().parent().unwrap().to_path_buf();
        vacio(&java, viejo(0));
        let archivo = home.join(vigilado);
        vacio(&archivo, viejo(0));
        (java, archivo)
    }

    #[test]
    fn toma_la_huella_en_cada_disposicion() {
        for (nombre, exe, vigilado) in DISPOSICIONES {
            let dir = tempfile::tempdir().unwrap();
            let (java, archivo) = montar(dir.path(), exe, vigilado);

            let antes = huella(&java);
            assert_eq!(
                Path::new(&antes.key),
                std::fs::canonicalize(&java).unwrap(),
                "{nombre}"
            );
            assert!(!antes.recent, "{nombre}");

            // Si cambia la fecha del archivo vigilado, cambia la huella.
            fijar_mtime(&archivo, viejo(60));
            assert_ne!(huella(&java).stamp, antes.stamp, "{nombre}");
        }
    }

    #[test]
    fn cada_archivo_vigilado_cuenta() {
        for rel in WATCHED {
            let dir = tempfile::tempdir().unwrap();
            let java = dir.path().join("jdk/bin/java");
            vacio(&java, viejo(0));
            let archivo = dir.path().join("jdk").join(rel);
            vacio(&archivo, viejo(0));

            let antes = huella(&java);
            fijar_mtime(&archivo, viejo(60));
            assert_ne!(huella(&java).stamp, antes.stamp, "{rel}: su fecha");
            std::fs::write(&archivo, "otro tamaño").unwrap();
            fijar_mtime(&archivo, viejo(0));
            assert_ne!(huella(&java).stamp, antes.stamp, "{rel}: su tamaño");
        }
    }

    #[test]
    fn un_lanzador_sin_archivos_vigilados_no_tiene_huella() {
        // Shims de jenv/asdf/mise o el stub `javapath` de Windows: solo el
        // ejecutable, sin nada que delate la versión que acabarán lanzando.
        for exe in ["bin/java", "shims/java", "Oracle/Java/javapath/java.exe"] {
            let dir = tempfile::tempdir().unwrap();
            let java = dir.path().join(exe);
            vacio(&java, viejo(0));
            assert!(fingerprint(&java).is_none(), "{exe}");
        }
    }

    #[test]
    fn sin_ejecutable_no_hay_huella() {
        let dir = tempfile::tempdir().unwrap();
        assert!(fingerprint(&dir.path().join("bin/java")).is_none());
        // Ni siquiera con los archivos de la JVM.
        vacio(&dir.path().join("lib/modules"), viejo(0));
        assert!(fingerprint(&dir.path().join("bin/java")).is_none());
    }

    #[test]
    fn un_archivo_vigilado_reciente_marca_la_huella_como_reciente() {
        let dir = tempfile::tempdir().unwrap();
        let (java, archivo) = montar(dir.path(), "bin/java", "release");
        assert!(!huella(&java).recent);
        fijar_mtime(&archivo, SystemTime::now());
        assert!(huella(&java).recent);
    }

    /// En Windows la ruta canónica lleva el prefijo `\\?\`; los archivos
    /// vigilados se siguen encontrando con `join("lib/modules")`.
    #[cfg(windows)]
    #[test]
    fn la_clave_canonica_con_prefijo_verbatim_encuentra_los_archivos() {
        let dir = tempfile::tempdir().unwrap();
        let (java, archivo) = montar(dir.path(), "bin/java.exe", "lib/modules");
        let antes = huella(&java);
        assert!(antes.key.starts_with(r"\\?\"), "{}", antes.key);
        assert!(
            antes.stamp.contains(";2:"),
            "lib/modules debía contar: {}",
            antes.stamp
        );
        fijar_mtime(&archivo, viejo(60));
        assert_ne!(huella(&java).stamp, antes.stamp);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::auxiliares::*;
    use super::*;
    use crate::java::SystemSearch;
    use crate::launcher::{Core, Options};
    use crate::secrets::MemoryStore;
    use proptest::prelude::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    /// Una Java falsa (`<dir>/bin/java`) que anota cada ejecución en `contador`.
    struct Falsa {
        home: PathBuf,
        bin: PathBuf,
        contador: PathBuf,
        /// Si existe, su contenido es la versión que dice ser: el «entorno»
        /// que cambia lo que lanza un shim sin tocar ningún archivo de la Java.
        entorno: PathBuf,
    }

    impl Falsa {
        fn nueva(dir: &Path, version: &str) -> Self {
            let falsa = Self {
                home: dir.join("jdk"),
                bin: dir.join("jdk/bin/java"),
                contador: dir.join("ejecuciones"),
                entorno: dir.join("entorno"),
            };
            std::fs::create_dir_all(falsa.bin.parent().unwrap()).unwrap();
            falsa.escribir(version, 0, viejo(0));
            // Como un JDK de verdad; sin ningún archivo vigilado no se cachea.
            falsa.auxiliar("release", "JAVA_VERSION=falsa", viejo(0));
            falsa
        }

        fn es_shim(&self) -> bool {
            WATCHED.iter().all(|rel| !self.home.join(rel).exists())
        }

        /// Deja solo el ejecutable, como un shim de jenv/asdf/mise.
        fn convertir_en_shim(&self) {
            for rel in WATCHED {
                let _ = std::fs::remove_file(self.home.join(rel));
            }
        }

        /// Reescribe el script; `relleno` cambia su tamaño y `mtime` su fecha.
        fn escribir(&self, version: &str, relleno: usize, mtime: SystemTime) {
            let script = format!(
                "#!/bin/sh\necho x >> '{}'\necho 'Property settings:' >&2\necho '    java.vendor = Falsa' >&2\nV=$(cat '{}' 2>/dev/null)\necho \"    java.version = ${{V:-{version}}}\" >&2\n# {}\n",
                self.contador.display(),
                self.entorno.display(),
                "r".repeat(relleno)
            );
            // Escribir en sitio puede chocar con un hilo que lance otro proceso (ETXTBSY).
            let _ = std::fs::remove_file(&self.bin);
            std::fs::write(&self.bin, script).unwrap();
            std::fs::set_permissions(&self.bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            fijar_mtime(&self.bin, mtime);
        }

        /// Archivo auxiliar de la Java (`lib/modules`, `release`...).
        fn auxiliar(&self, rel: &str, contenido: &str, mtime: SystemTime) {
            let p = self.home.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, contenido).unwrap();
            fijar_mtime(&p, mtime);
        }

        fn ejecuciones(&self) -> usize {
            std::fs::read_to_string(&self.contador)
                .map(|t| t.lines().count())
                .unwrap_or(0)
        }
    }

    /// Cuánto se insiste con ETXTBSY: más que un sondeo entero, para que una
    /// máquina lenta no deje a un lado del test sin respuesta.
    fn plazo_etxtbsy() -> Duration {
        crate::java::PROBE_TIMEOUT * 3
    }

    /// Repite `f` mientras el kernel responda ETXTBSY (un hilo vecino acaba de
    /// lanzar otro proceso con el archivo abierto), hasta `plazo`. Los dos
    /// lados de una comparación usan este mismo criterio.
    async fn sin_etxtbsy<T, F, Fut>(plazo: Duration, mut f: F) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let limite = tokio::time::Instant::now() + plazo;
        loop {
            match f().await {
                Err(crate::Error::Io { source, .. })
                    if source.raw_os_error() == Some(26)
                        && tokio::time::Instant::now() < limite =>
                {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                otro => return otro,
            }
        }
    }

    /// Sondea con la caché reintentando si el kernel responde ETXTBSY.
    async fn probar(cache: &ProbeCache, bin: &Path) -> Result<JavaInstall> {
        sin_etxtbsy(plazo_etxtbsy(), || cache.probe(bin)).await
    }

    /// Sondea sin caché, con el mismo criterio de reintento que `probar`.
    async fn sondear_real(bin: &Path) -> Result<JavaInstall> {
        sin_etxtbsy(plazo_etxtbsy(), || crate::java::probe(bin)).await
    }

    fn etxtbsy() -> crate::Error {
        crate::Error::Io {
            path: PathBuf::from("java"),
            source: std::io::Error::from_raw_os_error(26),
        }
    }

    // Con la hora parada: cientos de vueltas de 25 ms sin esperar de verdad.
    #[tokio::test(start_paused = true)]
    async fn etxtbsy_se_reintenta_mas_de_un_segundo() {
        let mut quedan = 200;
        let r = sin_etxtbsy(plazo_etxtbsy(), || {
            quedan -= 1;
            let fallo = quedan > 0;
            async move { if fallo { Err(etxtbsy()) } else { Ok(7) } }
        })
        .await;
        assert_eq!(r.unwrap(), 7);
    }

    #[tokio::test(start_paused = true)]
    async fn etxtbsy_sin_fin_acaba_devolviendo_el_error() {
        let r: Result<()> = sin_etxtbsy(Duration::from_secs(1), || async { Err(etxtbsy()) }).await;
        assert!(matches!(r, Err(crate::Error::Io { .. })), "{r:?}");
    }

    async fn caché(dir: &Path) -> ProbeCache {
        ProbeCache::load(dir.join("cache/java-probe.json")).await
    }

    #[tokio::test]
    async fn no_relanza_la_java_si_no_cambio() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");

        let c = caché(dir.path()).await;
        let primera = probar(&c, &java.bin).await.unwrap();
        c.save().await;
        assert_eq!(java.ejecuciones(), 1);

        // Otro uso (otro lanzamiento): la caché viene del disco.
        let c = caché(dir.path()).await;
        let segunda = probar(&c, &java.bin).await.unwrap();
        assert_eq!(java.ejecuciones(), 1, "no debía lanzar la Java otra vez");
        assert_eq!(segunda, primera);
        assert_eq!(segunda.version, "21.0.5");
        assert_eq!(segunda.major, 21);
        assert_eq!(segunda.vendor.as_deref(), Some("Falsa"));
        assert_eq!(segunda.path, java.bin);
        assert_eq!(segunda.source, JavaSource::System);
    }

    #[tokio::test]
    async fn una_java_recien_tocada_no_se_guarda() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        fijar_mtime(&java.bin, SystemTime::now());

        let c = caché(dir.path()).await;
        probar(&c, &java.bin).await.unwrap();
        c.save().await;
        let c = caché(dir.path()).await;
        probar(&c, &java.bin).await.unwrap();
        assert_eq!(java.ejecuciones(), 2);
        assert!(!dir.path().join("cache/java-probe.json").exists());
    }

    #[tokio::test]
    async fn sin_cambios_en_la_caché_no_escribe_nada() {
        let dir = tempfile::tempdir().unwrap();
        caché(dir.path()).await.save().await;
        assert!(!dir.path().join("cache").exists());
    }

    #[tokio::test]
    async fn otra_version_en_el_mismo_sitio_se_nota() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5");
        c.save().await;

        // Otro tamaño.
        java.escribir("21.0.5.1", 0, viejo(0));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5.1");
        c.save().await;

        // Mismo tamaño, otra fecha.
        java.escribir("21.0.5.2", 0, viejo(60));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5.2");
        c.save().await;

        // Mismo tamaño y solo unos milisegundos de diferencia.
        java.escribir("21.0.5.3", 0, viejo(60) + Duration::from_millis(7));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5.3");
    }

    #[tokio::test]
    async fn la_jvm_de_lib_tambien_cuenta() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        java.auxiliar("lib/modules", "imagen 21.0.5", viejo(0));
        java.auxiliar("release", "JAVA_VERSION=21.0.5", viejo(0));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5");
        c.save().await;
        assert_eq!(java.ejecuciones(), 1);

        // Actualización que deja el lanzador igual (mismo tamaño y fecha)
        // pero cambia la imagen de módulos.
        java.escribir("21.0.9", 0, viejo(0));
        java.auxiliar("lib/modules", "imagen 21.0.9!", viejo(0));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.9");
        c.save().await;

        // Igual con solo la fecha del `release`, y con uno que aparece.
        java.escribir("21.0.8", 0, viejo(0));
        java.auxiliar("release", "JAVA_VERSION=21.0.5", viejo(30));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.8");
        c.save().await;
        java.escribir("21.0.7", 0, viejo(0));
        java.auxiliar("lib/server/libjvm.so", "jvm", viejo(0));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.7");
    }

    #[tokio::test]
    async fn un_shim_sin_archivos_vigilados_siempre_se_sondea() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        java.convertir_en_shim();

        // El shim lanza una Java u otra según el entorno, sin tocar su archivo.
        for (vuelta, version) in ["21.0.5", "17.0.9", "21.0.9"].into_iter().enumerate() {
            java.escribir(version, 0, viejo(0));
            let c = caché(dir.path()).await;
            assert_eq!(probar(&c, &java.bin).await.unwrap().version, version);
            c.save().await;
            assert_eq!(java.ejecuciones(), vuelta + 1);
        }
        assert!(!dir.path().join("cache/java-probe.json").exists());
    }

    #[tokio::test]
    async fn una_java_que_deja_de_ser_ejecutable_no_sale_de_la_cache() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        let c = caché(dir.path()).await;
        probar(&c, &java.bin).await.unwrap();
        c.save().await;

        // `chmod -x` no cambia ni el tamaño ni la fecha.
        std::fs::set_permissions(&java.bin, std::fs::Permissions::from_mode(0o644)).unwrap();
        let c = caché(dir.path()).await;
        assert!(probar(&c, &java.bin).await.is_err());
        assert_eq!(java.ejecuciones(), 1);

        // Al devolverle el permiso vuelve a sondearse y a funcionar.
        std::fs::set_permissions(&java.bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5");
    }

    #[tokio::test]
    async fn los_fallos_no_se_guardan() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        // Sin propiedades ni versión: no es una Java.
        std::fs::write(&java.bin, "#!/bin/sh\necho hola\n").unwrap();
        fijar_mtime(&java.bin, viejo(0));
        for _ in 0..2 {
            let c = caché(dir.path()).await;
            assert!(probar(&c, &java.bin).await.is_err());
            c.save().await;
        }
        // Arreglada la Java, se sondea otra vez y funciona.
        java.escribir("17.0.2", 0, viejo(0));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().major, 17);
        // Y una ruta que no existe sigue dando su error de siempre.
        let err = c.probe(&dir.path().join("no-existe")).await.unwrap_err();
        assert!(matches!(err, crate::Error::Io { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn una_cache_ilegible_o_de_otro_formato_se_ignora() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        let file = dir.path().join("cache/java-probe.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for contenido in [
            "no es json".to_owned(),
            String::new(),
            r#"{"format":99,"entries":{}}"#.to_owned(),
            r#"{"format":1,"entries":{"x":{"stamp":1}}}"#.to_owned(),
        ] {
            std::fs::write(&file, contenido).unwrap();
            let c = caché(dir.path()).await;
            assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5");
            c.save().await;
            // Lo guardado es legible por el siguiente uso.
            let antes = java.ejecuciones();
            let c = caché(dir.path()).await;
            probar(&c, &java.bin).await.unwrap();
            assert_eq!(java.ejecuciones(), antes);
        }
    }

    #[tokio::test]
    async fn una_entrada_con_version_que_no_se_entiende_se_vuelve_a_sondear() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        let c = caché(dir.path()).await;
        probar(&c, &java.bin).await.unwrap();
        c.save().await;
        let file = dir.path().join("cache/java-probe.json");
        let roto = std::fs::read_to_string(&file)
            .unwrap()
            .replace("21.0.5", "basura");
        std::fs::write(&file, roto).unwrap();
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5");
        assert_eq!(java.ejecuciones(), 2);
    }

    #[tokio::test]
    async fn un_enlace_simbolico_comparte_la_entrada_de_su_destino() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        let enlace = dir.path().join("enlaces/java");
        std::fs::create_dir_all(enlace.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&java.bin, &enlace).unwrap();

        let c = caché(dir.path()).await;
        probar(&c, &java.bin).await.unwrap();
        c.save().await;
        let c = caché(dir.path()).await;
        let por_enlace = probar(&c, &enlace).await.unwrap();
        assert_eq!(java.ejecuciones(), 1);
        // Devuelve la ruta que se pidió, no la canónica.
        assert_eq!(por_enlace.path, enlace);
    }

    #[tokio::test]
    async fn pasado_el_tope_se_descartan_las_javas_que_ya_no_existen() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cache/java-probe.json");
        let viva = Falsa::nueva(dir.path(), "21.0.5");
        let c = caché(dir.path()).await;
        for i in 0..MAX_ENTRIES + 5 {
            c.store(
                Print {
                    key: format!("/no/existe/{i}/bin/java"),
                    stamp: "s".into(),
                    recent: false,
                },
                &JavaInstall {
                    path: PathBuf::new(),
                    major: 21,
                    version: "21".into(),
                    vendor: None,
                    source: JavaSource::System,
                },
            );
        }
        probar(&c, &viva.bin).await.unwrap();
        c.save().await;
        let guardado: Disk = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(guardado.entries.len(), 1);
    }

    /// De punta a punta: `find_java` con una Java elegida a mano.
    #[tokio::test]
    async fn find_java_no_relanza_la_java_entre_lanzamientos() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        let datos = dir.path().join("datos");
        let abrir = || async {
            Core::open(Options {
                data_dir: Some(datos.clone()),
                secrets: Some(Arc::new(MemoryStore::default())),
                offline: true,
                ..Options::default()
            })
            .await
            .unwrap()
        };
        let busqueda = SystemSearch {
            java_home: None,
            path: None,
            roots: Vec::new(),
        };
        let core = abrir().await;
        core.update_settings(|s| {
            s.java_overrides.insert(21, java.bin.clone());
        })
        .await
        .unwrap();

        let mut vistas = Vec::new();
        for _ in 0..3 {
            // Cada lanzamiento abre el núcleo de nuevo, como el proceso `shard`.
            let core = abrir().await;
            // Se insiste hasta el plazo: un ETXTBSY suelto no es "sin Java".
            let limite = tokio::time::Instant::now() + plazo_etxtbsy();
            while tokio::time::Instant::now() < limite {
                match core.find_java_with(21, &busqueda).await {
                    Ok(Some(found)) => {
                        vistas.push(found);
                        break;
                    }
                    _ => tokio::time::sleep(Duration::from_millis(25)).await,
                }
            }
        }
        assert_eq!(vistas.len(), 3);
        assert!(vistas.windows(2).all(|w| w[0] == w[1]), "{vistas:?}");
        assert_eq!(vistas[0].source, JavaSource::Override);
        assert_eq!(vistas[0].version, "21.0.5");
        assert_eq!(java.ejecuciones(), 1);
        assert!(datos.join("cache/java-probe.json").is_file());
    }

    // --- propiedad: nunca una versión distinta de la que daría el sondeo real ---

    #[derive(Debug, Clone)]
    enum Paso {
        /// Reescribe el ejecutable con otra versión y otro tamaño (la fecha cambia sola).
        Reescribir(usize, usize),
        /// Cambia la imagen de módulos de la Java.
        Modulos(usize),
        /// Cambia la versión que dice el ejecutable sin tocar archivos de la Java.
        Entorno,
        /// Quita todos los archivos vigilados (un shim) o vuelve a poner `release`.
        Shim(bool),
        /// Quita o devuelve el permiso de ejecución del ejecutable.
        Ejecutable(bool),
        /// Sondea y compara con el sondeo real.
        Sondear,
        /// Guarda y vuelve a cargar la caché, como entre dos lanzamientos.
        Recargar,
    }

    const VERSIONES: [&str; 5] = ["1.8.0_412", "17.0.2", "21.0.5", "21.0.9", "25"];

    fn paso() -> impl Strategy<Value = Paso> {
        prop_oneof![
            (0..VERSIONES.len(), 0..4usize).prop_map(|(v, r)| Paso::Reescribir(v, r)),
            (0..VERSIONES.len()).prop_map(Paso::Modulos),
            Just(Paso::Entorno),
            any::<bool>().prop_map(Paso::Shim),
            any::<bool>().prop_map(Paso::Ejecutable),
            Just(Paso::Sondear),
            Just(Paso::Sondear),
            Just(Paso::Recargar),
        ]
    }

    proptest! {
        #![proptest_config(crate::proptest_util::config(128))]

        #[test]
        fn la_cache_siempre_coincide_con_el_sondeo_real(
            empieza_como_shim in any::<bool>(),
            pasos in proptest::collection::vec(paso(), 1..14),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let java = Falsa::nueva(dir.path(), "21.0.5");
                if empieza_como_shim {
                    java.convertir_en_shim();
                }
                let mut c = caché(dir.path()).await;
                // Cada cambio lleva una fecha propia, siempre vieja.
                let mut reloj = 0;
                let mut cambios_de_entorno = 0;
                let mut tiempo = || {
                    reloj += 1;
                    viejo(reloj)
                };
                for paso in pasos {
                    match paso {
                        Paso::Reescribir(v, relleno) => {
                            java.escribir(VERSIONES[v], relleno, tiempo());
                        }
                        Paso::Modulos(v) => {
                            java.auxiliar("lib/modules", VERSIONES[v], tiempo());
                        }
                        // Solo un shim cambia de versión sin que cambie ningún archivo.
                        Paso::Entorno if java.es_shim() => {
                            // Una versión nueva cada vez.
                            cambios_de_entorno += 1;
                            std::fs::write(&java.entorno, format!("21.0.{cambios_de_entorno}"))
                                .unwrap();
                        }
                        Paso::Entorno => {}
                        Paso::Shim(true) => java.convertir_en_shim(),
                        Paso::Shim(false) => {
                            java.auxiliar("release", VERSIONES[0], tiempo());
                        }
                        Paso::Ejecutable(si) => {
                            let modo = if si { 0o755 } else { 0o644 };
                            std::fs::set_permissions(
                                &java.bin,
                                std::fs::Permissions::from_mode(modo),
                            )
                            .unwrap();
                        }
                        Paso::Recargar => {
                            c.save().await;
                            c = caché(dir.path()).await;
                        }
                        Paso::Sondear => {
                            let real = sondear_real(&java.bin).await.ok();
                            let con_cache = probar(&c, &java.bin).await.ok();
                            // Mismo resultado, también cuando la Java ya no se puede ejecutar.
                            prop_assert_eq!(con_cache, real);
                        }
                    }
                }
                Ok(())
            })?;
        }
    }
}
