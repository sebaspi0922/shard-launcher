//! Caché del sondeo de Java: `java -XshowSettings:properties -version` arranca
//! una JVM entera (decenas de ms) y cada lanzamiento lo repetía para la misma
//! Java de siempre. Se guarda `(versión, proveedor)` en `<datos>/cache/java-probe.json`.
//!
//! Nunca debe dar una versión equivocada, así que la huella no es solo el
//! ejecutable: `bin/java` es un lanzador pequeño y la versión la fija la JVM
//! de `lib/`. La huella junta tamaño y mtime (ns) del ejecutable, del archivo
//! `release` y de los que contienen la JVM y las clases base; si cualquiera
//! cambia (o aparece o desaparece), se sondea de verdad. Un archivo tocado
//! hace poco no se guarda: su mtime podría repetirse tras otra escritura.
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
/// fijar con seguridad (ruta no UTF-8, sin metadatos, mtime ilegible).
fn fingerprint(java: &Path) -> Option<Print> {
    let exe = std::fs::canonicalize(java).ok()?;
    let key = exe.to_str()?.to_owned();
    let home = exe.parent()?.parent()?;
    let now = SystemTime::now();
    let mut stamp = String::new();
    let mut recent = false;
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
                stamp.push_str(&format!("{i}:{}:{nanos};", meta.len()));
            }
            // El ejecutable tiene que existir; el resto de archivos puede no estar.
            _ if i == 0 => return None,
            _ => {}
        }
    }
    Some(Print { key, stamp, recent })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::java::SystemSearch;
    use crate::launcher::{Core, Options};
    use crate::secrets::MemoryStore;
    use proptest::prelude::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    /// Instante fijo y viejo (2023) para que ningún archivo cuente como reciente.
    fn viejo(segundos_mas: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_700_000_000 + segundos_mas)
    }

    fn fijar_mtime(path: &Path, t: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    /// Una Java falsa (`<dir>/bin/java`) que anota cada ejecución en `contador`.
    struct Falsa {
        home: PathBuf,
        bin: PathBuf,
        contador: PathBuf,
    }

    impl Falsa {
        fn nueva(dir: &Path, version: &str) -> Self {
            let falsa = Self {
                home: dir.join("jdk"),
                bin: dir.join("jdk/bin/java"),
                contador: dir.join("ejecuciones"),
            };
            std::fs::create_dir_all(falsa.bin.parent().unwrap()).unwrap();
            falsa.escribir(version, 0, viejo(0));
            falsa
        }

        /// Reescribe el script; `relleno` cambia su tamaño y `mtime` su fecha.
        fn escribir(&self, version: &str, relleno: usize, mtime: SystemTime) {
            let script = format!(
                "#!/bin/sh\necho x >> '{}'\necho 'Property settings:' >&2\necho '    java.vendor = Falsa' >&2\necho '    java.version = {version}' >&2\n# {}\n",
                self.contador.display(),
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

    /// Sondea con la caché reintentando si el kernel responde ETXTBSY.
    async fn probar(cache: &ProbeCache, bin: &Path) -> Result<JavaInstall> {
        for _ in 0..40 {
            match cache.probe(bin).await {
                Err(crate::Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                otro => return otro,
            }
        }
        cache.probe(bin).await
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
            for _ in 0..40 {
                match core.find_java_with(21, &busqueda).await {
                    Ok(found) if found.is_some() => {
                        vistas.push(found.unwrap());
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
            Just(Paso::Sondear),
            Just(Paso::Sondear),
            Just(Paso::Recargar),
        ]
    }

    proptest! {
        #![proptest_config(crate::proptest_util::config(24))]

        #[test]
        fn la_cache_siempre_coincide_con_el_sondeo_real(
            pasos in proptest::collection::vec(paso(), 1..10),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let java = Falsa::nueva(dir.path(), "21.0.5");
                let mut c = caché(dir.path()).await;
                // Cada cambio lleva una fecha propia, siempre vieja.
                let mut reloj = 0;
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
                        Paso::Recargar => {
                            c.save().await;
                            c = caché(dir.path()).await;
                        }
                        Paso::Sondear => {
                            let real = loop {
                                match crate::java::probe(&java.bin).await {
                                    Err(crate::Error::Io { source, .. })
                                        if source.raw_os_error() == Some(26) =>
                                    {
                                        tokio::time::sleep(Duration::from_millis(25)).await;
                                    }
                                    otro => break otro.unwrap(),
                                }
                            };
                            let con_cache = probar(&c, &java.bin).await.unwrap();
                            prop_assert_eq!(con_cache, real);
                        }
                    }
                }
                Ok(())
            })?;
        }
    }
}
