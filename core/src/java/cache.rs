//! Java probe cache: `java -XshowSettings:properties -version` starts a whole JVM (tens of
//! ms) and each launch repeated it for the same old Java. The version, the vendor and
//! whether it is a 32-bit one are saved in `<datos>/cache/java-probe.json`.
//!
//! It must never give a wrong version, so the fingerprint is not only the executable:
//! `bin/java` is a small launcher and the version is set by the JVM in `lib/`. The
//! fingerprint combines size and mtime (ns) of the executable, of the `release` file and of
//! those that contain the JVM and the base classes; if any of them changes (or appears or
//! disappears), it is really probed. On Unix the fingerprint also includes the permissions,
//! so as not to accept a Java that can no longer be run. It always includes the processor: a
//! data folder copied to another computer brings this cache and a Java that may not run there.
//! A recently touched file is not saved: its mtime could repeat after another write. A `java`
//! without any of those files (a jenv/asdf/mise shim, the Windows `javapath` stub) is not saved
//! either: its version depends on the environment and the fingerprint would not see it change.
//! Only successful probes are saved; failures are always repeated.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{JavaInstall, JavaSource, parse_major, probe};
use crate::Result;
use crate::fsutil::{blocking, write_json};

const FORMAT: u32 = 2;
/// Maximum entries; when exceeded, those of Javas that no longer exist are dropped and, if
/// there are still too many, the first ones by path.
const MAX_ENTRIES: usize = 64;
/// A file modified less than this ago is not saved in the cache.
const RECENT: Duration = Duration::from_secs(5);
/// Files of the Java (relative to its home folder) that fix its version: metadata, modules
/// image (9+), `rt.jar` (8) and the JVM of each known layout (Linux, macOS and Windows).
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
    /// Fingerprint of the watched files when it was probed.
    stamp: String,
    version: String,
    vendor: Option<String>,
    is_32_bit: bool,
}

/// Fingerprint of a Java and whether it is too recent to save it.
struct Print {
    key: String,
    stamp: String,
    recent: bool,
}

/// Probe cache for one use (one Java search): it is loaded once, queried from several tasks
/// and saved at the end if something changed.
pub(crate) struct ProbeCache {
    file: PathBuf,
    entries: Mutex<BTreeMap<String, Entry>>,
    dirty: AtomicBool,
}

impl ProbeCache {
    /// Reads the cache; a missing, unreadable or other-format file is an empty cache.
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

    /// Like [`probe`], without launching the JVM if the Java has not changed since last time.
    pub(crate) async fn probe(&self, java: &Path) -> Result<JavaInstall> {
        let target = java.to_path_buf();
        // The fingerprint is taken before probing: if the Java changes during the probe, it will
        // not match next time.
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
                is_32_bit: hit.is_32_bit,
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
                is_32_bit: install.is_32_bit,
            },
        );
        self.dirty.store(true, Ordering::Release);
    }

    /// Saves the cache if it changed. A failure (read-only folder) does not matter.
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
            tracing::debug!(error = %e, "could not save the Java probe cache");
        }
    }
}

/// Key (canonical path) and fingerprint of the Java in `java`; `None` if it cannot be fixed
/// safely (non-UTF-8 path, no metadata, unreadable mtime, or no watched file next to the
/// executable: a launcher or shim).
fn fingerprint(java: &Path) -> Option<Print> {
    let exe = std::fs::canonicalize(java).ok()?;
    let key = exe.to_str()?.to_owned();
    let home = exe.parent()?.parent()?;
    let now = SystemTime::now();
    let mut stamp = format!("{};", std::env::consts::ARCH);
    let mut recent = false;
    let mut vigilados = 0;
    let files = std::iter::once(exe.clone()).chain(WATCHED.iter().map(|rel| home.join(rel)));
    for (i, path) in files.enumerate() {
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {
                let modified = meta.modified().ok()?;
                let nanos = modified.duration_since(UNIX_EPOCH).ok()?.as_nanos();
                // From the future (clock moved) also counts as recent.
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
            // The executable has to exist; the other files may be absent.
            _ if i == 0 => return None,
            _ => {}
        }
    }
    // Without any watched file there is nothing that reveals a version change.
    if vigilados == 0 {
        return None;
    }
    Some(Print { key, stamp, recent })
}

/// Helpers for the fingerprint tests, for all platforms.
#[cfg(test)]
mod auxiliares {
    use super::*;

    /// Fixed old instant (2023) so that no file counts as recent.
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

    /// Creates an empty file (and its folders) with the given date.
    pub(super) fn vacio(path: &Path, mtime: SystemTime) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        fijar_mtime(path, mtime);
    }
}

/// The fingerprint runs nothing: it is tested the same on Linux, macOS and Windows.
#[cfg(test)]
mod huella {
    use super::auxiliares::*;
    use super::*;

    fn huella(java: &Path) -> Print {
        fingerprint(java).expect("debía poder tomar la huella")
    }

    /// Known layouts: executable (from the root) and a watched file (from the home, which is the
    /// folder that contains `bin/`).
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

    /// Creates `exe` and `vigilado` (empty and old) under `raiz`; returns the executable.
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

            // If the date of the watched file changes, the fingerprint changes.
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
        // jenv/asdf/mise shims or the Windows `javapath` stub: only the executable, with nothing
        // that reveals the version they will end up launching.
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
        // Not even with the JVM files.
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

    /// On Windows the canonical path carries the `\\?\` prefix; the watched files are still
    /// found with `join("lib/modules")`.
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

    /// A fake Java (`<dir>/bin/java`) that records each run in `contador`.
    struct Falsa {
        home: PathBuf,
        bin: PathBuf,
        contador: PathBuf,
        /// If it exists, its content is the version it claims to be: the "environment" that changes
        /// what a shim launches without touching any file of the Java.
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
            // Like a real JDK; without any watched file it is not cached.
            falsa.auxiliar("release", "JAVA_VERSION=falsa", viejo(0));
            falsa
        }

        fn es_shim(&self) -> bool {
            WATCHED.iter().all(|rel| !self.home.join(rel).exists())
        }

        /// Leaves only the executable, like a jenv/asdf/mise shim.
        fn convertir_en_shim(&self) {
            for rel in WATCHED {
                let _ = std::fs::remove_file(self.home.join(rel));
            }
        }

        /// Rewrites the script; `relleno` changes its size and `mtime` its date.
        fn escribir(&self, version: &str, relleno: usize, mtime: SystemTime) {
            let script = format!(
                "#!/bin/sh\necho x >> '{}'\necho 'Property settings:' >&2\necho '    java.vendor = Falsa' >&2\nV=$(cat '{}' 2>/dev/null)\necho \"    java.version = ${{V:-{version}}}\" >&2\n# {}\n",
                self.contador.display(),
                self.entorno.display(),
                "r".repeat(relleno)
            );
            // Writing in place can collide with a thread that launches another process (ETXTBSY).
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

    /// How long to keep trying on ETXTBSY: longer than a whole probe, so that a slow machine
    /// does not leave one side of the test without an answer.
    fn plazo_etxtbsy() -> Duration {
        crate::java::PROBE_TIMEOUT * 3
    }

    /// Repeats `f` while the kernel answers ETXTBSY (a neighbouring thread just launched another
    /// process with the file open), up to `plazo`. Both sides of a comparison use this same
    /// criterion.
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

    /// Probes with the cache, retrying if the kernel answers ETXTBSY.
    async fn probar(cache: &ProbeCache, bin: &Path) -> Result<JavaInstall> {
        sin_etxtbsy(plazo_etxtbsy(), || cache.probe(bin)).await
    }

    /// Probes without cache, with the same retry criterion as `probar`.
    async fn sondear_real(bin: &Path) -> Result<JavaInstall> {
        sin_etxtbsy(plazo_etxtbsy(), || crate::java::probe(bin)).await
    }

    fn etxtbsy() -> crate::Error {
        crate::Error::Io {
            path: PathBuf::from("java"),
            source: std::io::Error::from_raw_os_error(26),
        }
    }

    // With the clock stopped: hundreds of 25 ms rounds without really waiting.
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

        // Another use (another launch): the cache comes from disk.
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

        // Another size.
        java.escribir("21.0.5.1", 0, viejo(0));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5.1");
        c.save().await;

        // Same size, other date.
        java.escribir("21.0.5.2", 0, viejo(60));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5.2");
        c.save().await;

        // Same size and only a few milliseconds of difference.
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

        // An update that leaves the launcher the same (same size and date) but changes the modules
        // image.
        java.escribir("21.0.9", 0, viejo(0));
        java.auxiliar("lib/modules", "imagen 21.0.9!", viejo(0));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.9");
        c.save().await;

        // Same with only the date of `release`, and with one that appears.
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

        // The shim launches one Java or another depending on the environment, without touching its
        // file.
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

        // `chmod -x` changes neither the size nor the date.
        std::fs::set_permissions(&java.bin, std::fs::Permissions::from_mode(0o644)).unwrap();
        let c = caché(dir.path()).await;
        assert!(probar(&c, &java.bin).await.is_err());
        assert_eq!(java.ejecuciones(), 1);

        // When the permission is given back it is probed again and works.
        std::fs::set_permissions(&java.bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5");
    }

    #[tokio::test]
    async fn los_fallos_no_se_guardan() {
        let dir = tempfile::tempdir().unwrap();
        let java = Falsa::nueva(dir.path(), "21.0.5");
        // Without properties or version: it is not a Java.
        std::fs::write(&java.bin, "#!/bin/sh\necho hola\n").unwrap();
        fijar_mtime(&java.bin, viejo(0));
        for _ in 0..2 {
            let c = caché(dir.path()).await;
            assert!(probar(&c, &java.bin).await.is_err());
            c.save().await;
        }
        // With the Java fixed, it is probed again and works.
        java.escribir("17.0.2", 0, viejo(0));
        let c = caché(dir.path()).await;
        assert_eq!(probar(&c, &java.bin).await.unwrap().major, 17);
        // And a path that does not exist still gives its usual error.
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
            r#"{"format":2,"entries":{"x":{"stamp":1}}}"#.to_owned(),
        ] {
            std::fs::write(&file, contenido).unwrap();
            let c = caché(dir.path()).await;
            assert_eq!(probar(&c, &java.bin).await.unwrap().version, "21.0.5");
            c.save().await;
            // What is saved is readable by the next use.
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
        // Returns the path that was requested, not the canonical one.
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
                    is_32_bit: false,
                },
            );
        }
        probar(&c, &viva.bin).await.unwrap();
        c.save().await;
        let guardado: Disk = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(guardado.entries.len(), 1);
    }

    /// End to end: `find_java` with a hand-chosen Java.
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
            // Each launch opens the core again, like the `shard` process.
            let core = abrir().await;
            // It keeps trying until the deadline: a single ETXTBSY is not "no Java".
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

    // --- property: never a version different from what the real probe would give ---

    #[derive(Debug, Clone)]
    enum Paso {
        /// Rewrites the executable with another version and another size (the date changes by
        /// itself).
        Reescribir(usize, usize),
        /// Changes the Java's modules image.
        Modulos(usize),
        /// Changes the version the executable reports without touching files of the Java.
        Entorno,
        /// Removes all the watched files (a shim) or puts `release` back.
        Shim(bool),
        /// Removes or restores the execute permission of the executable.
        Ejecutable(bool),
        /// Probes and compares with the real probe.
        Sondear,
        /// Saves and reloads the cache, as between two launches.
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
                // Each change carries its own date, always old.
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
                        // Only a shim changes version without any file changing.
                        Paso::Entorno if java.es_shim() => {
                            // A new version each time.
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
                            // Same result, also when the Java can no longer be run.
                            prop_assert_eq!(con_cache, real);
                        }
                    }
                }
                Ok(())
            })?;
        }
    }
}
