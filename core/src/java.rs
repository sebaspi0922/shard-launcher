//! Managed Java: detection of the installed ones, version probing and installation in
//! `<datos>/java/<major>/` from the first source that works (`sources`; docs/arquitectura.md §4).

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::task::JoinSet;

use crate::doctor::metadata::is_before;
use crate::events::{Event, ProgressUnit, TaskGuard};
use crate::fsutil::blocking;
use crate::install::next_task_id;
use crate::instance::{LoaderKind, rename_waiting};
use crate::launcher::Core;
use crate::meta::rules::Platform;
use crate::paths::{safe_join, single_segment};
use crate::{Error, Result};

mod cache;
mod sources;

use cache::ProbeCache;
use sources::{Failure, SOURCES, Source};

/// A Java that does not answer in time counts as missing, and the first start from a busy hard disk
/// is slow.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum depth when searching for `bin/java` inside a managed Java (on macOS it lives in
/// `Contents/Home/bin/java`).
const BIN_SEARCH_DEPTH: u32 = 3;
/// From this version on, a Java newer than the requested one is accepted (modern Minecraft
/// starts fine with a newer Java).
const MIN_MAJOR_FOR_NEWER: u32 = 17;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JavaSource {
    /// Chosen by hand in the settings.
    Override,
    /// Installed by the launcher in `<datos>/java/`.
    Managed,
    /// Found on the system (`JAVA_HOME`, `PATH`, usual folders).
    System,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JavaInstall {
    /// Ejecutable `bin/java` (`java.exe` en Windows).
    pub path: PathBuf,
    pub major: u32,
    /// Valor de `java.version` (`21.0.5`, `1.8.0_412`).
    pub version: String,
    pub vendor: Option<String>,
    pub source: JavaSource,
    /// A 32-bit JVM: it cannot reserve the memory a game is given by default.
    #[serde(skip)]
    pub is_32_bit: bool,
}

/// Major version of a `java.version` string: `1.8.0_412` → 8, `17.0.2` → 17, `21-ea` → 21.
pub fn parse_major(version: &str) -> Option<u32> {
    let v = version.trim();
    let (first, rest) = leading_number(v)?;
    if first == 1
        && let Some(after) = rest.strip_prefix('.')
    {
        // Esquema antiguo: 1.8.0_412 es Java 8.
        return leading_number(after).map(|(n, _)| n);
    }
    Some(first)
}

fn leading_number(s: &str) -> Option<(u32, &str)> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let n = s[..end].parse().ok()?;
    Some((n, &s[end..]))
}

/// Runs `java -XshowSettings:properties -version` and reads the version.
/// The returned `source` is `System`; the caller adjusts it.
pub async fn probe(java: &Path) -> Result<JavaInstall> {
    let mut cmd = Command::new(java);
    cmd.arg("-XshowSettings:properties")
        .arg("-version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = tokio::time::timeout(PROBE_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            Error::InvalidInput(format!(
                "{} did not answer in {} s",
                java.display(),
                PROBE_TIMEOUT.as_secs()
            ))
        })?
        .map_err(|e| Error::io(java, e))?;

    // The properties and the version go to stderr; stdout is also checked.
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stdout));

    let (version, vendor) = parse_probe_output(&text)
        .ok_or_else(|| Error::InvalidInput(format!("{} is not a valid Java", java.display())))?;
    let major = parse_major(&version).ok_or_else(|| {
        Error::InvalidInput(format!(
            "Java version not recognised in {}: {version:?}",
            java.display()
        ))
    })?;
    Ok(JavaInstall {
        path: java.to_path_buf(),
        major,
        version,
        vendor,
        source: JavaSource::System,
        is_32_bit: is_32_bit(&text),
    })
}

/// Whether the output of `-XshowSettings:properties` is from a 32-bit JVM.
fn is_32_bit(text: &str) -> bool {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .any(|(key, value)| key.trim() == "sun.arch.data.model" && value.trim() == "32")
}

/// Extracts `(java.version, java.vendor)` from the output of `-XshowSettings:properties`;
/// if there are no properties, the version comes from the `version "x"` line.
fn parse_probe_output(text: &str) -> Option<(String, Option<String>)> {
    let mut version = None;
    let mut vendor = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "java.version" if version.is_none() && !value.is_empty() => {
                version = Some(value.to_owned());
            }
            "java.vendor" if vendor.is_none() && !value.is_empty() => {
                vendor = Some(value.to_owned());
            }
            _ => {}
        }
    }
    if version.is_none() {
        version = text.lines().find_map(|line| {
            let rest = &line[line.find("version \"")? + "version \"".len()..];
            let v = &rest[..rest.find('"')?];
            (!v.is_empty()).then(|| v.to_owned())
        });
    }
    version.map(|v| (v, vendor))
}

fn exe_name() -> &'static str {
    if cfg!(windows) { "java.exe" } else { "java" }
}

/// Whether it is the headless Java 8 of a Linux distribution, which does not open the window of
/// LWJGL 2: the one of Ubuntu names an accessibility class that it does not bring, and the one of
/// RHEL has no `libawt_xawt.so`. In both, and in Arch, `libsplashscreen.so` comes only in the
/// full package. Without `libawt.so` the layout is another one and nothing is known.
fn is_headless_8(java: &Path) -> bool {
    let Ok(java) = std::fs::canonicalize(java) else {
        return false;
    };
    let Some(home) = java.parent().and_then(Path::parent) else {
        return false;
    };
    // `lib/<arch>`, inside `jre/` in a JDK.
    [home.join("jre/lib"), home.join("lib")]
        .iter()
        .filter_map(|lib| std::fs::read_dir(lib).ok())
        .flat_map(|entries| entries.flatten())
        .any(|e| {
            let arch = e.path();
            arch.join("libawt.so").is_file() && !arch.join("libsplashscreen.so").is_file()
        })
}

/// `bin/java` de un directorio home de JDK, o `Contents/Home/bin/java` (macOS).
fn java_in_home(home: &Path) -> Option<PathBuf> {
    [
        home.join("bin").join(exe_name()),
        home.join("Contents")
            .join("Home")
            .join("bin")
            .join(exe_name()),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Searches for `bin/java` going down up to `depth` levels (without following links).
fn find_java_bin(dir: &Path, depth: u32) -> Option<PathBuf> {
    let bin = dir.join("bin").join(exe_name());
    if bin.is_file() {
        return Some(bin);
    }
    if depth == 0 {
        return None;
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    subdirs.sort();
    subdirs
        .into_iter()
        .find_map(|sub| find_java_bin(&sub, depth - 1))
}

/// Where to look for Java on the system. Separate from `Core` so it can be tested.
#[derive(Debug, Clone, Default)]
pub(crate) struct SystemSearch {
    java_home: Option<OsString>,
    path: Option<OsString>,
    /// Carpetas cuyos hijos son instalaciones de JDK.
    roots: Vec<PathBuf>,
}

impl SystemSearch {
    pub(crate) fn from_env() -> Self {
        Self {
            java_home: std::env::var_os("JAVA_HOME"),
            path: std::env::var_os("PATH"),
            roots: common_roots(),
        }
    }

    /// Candidate executables, in priority order and without repeated paths.
    fn candidates(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(home) = self.java_home.as_ref().filter(|h| !h.is_empty())
            && let Some(bin) = java_in_home(Path::new(home))
        {
            out.push(bin);
        }
        if let Some(path) = &self.path {
            for dir in std::env::split_paths(path) {
                let bin = dir.join(exe_name());
                // On macOS /usr/bin/java is a shortcut that opens an install dialog.
                if cfg!(target_os = "macos") && bin == Path::new("/usr/bin/java") {
                    continue;
                }
                if bin.is_file() {
                    out.push(bin);
                }
            }
        }
        for root in &self.roots {
            let Ok(entries) = std::fs::read_dir(root) else {
                continue;
            };
            let mut homes: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            homes.sort();
            out.extend(homes.iter().filter_map(|h| java_in_home(h)));
        }
        out
    }
}

fn common_roots() -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        let pf = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        ["Java", "Eclipse Adoptium", "Microsoft", "Zulu"]
            .iter()
            .map(|d| pf.join(d))
            .collect()
    } else if cfg!(target_os = "macos") {
        let mut roots = vec![PathBuf::from("/Library/Java/JavaVirtualMachines")];
        if let Some(dirs) = directories::BaseDirs::new() {
            roots.push(dirs.home_dir().join("Library/Java/JavaVirtualMachines"));
        }
        roots
    } else {
        ["/usr/lib/jvm", "/usr/lib64/jvm", "/opt"]
            .iter()
            .map(PathBuf::from)
            .collect()
    }
}

#[derive(Debug, Clone)]
struct Candidate {
    path: PathBuf,
    source: JavaSource,
}

/// Probes the candidates in parallel, discarding duplicates (same canonical path; the first
/// wins) and those that are not a valid Java. Keeps the order.
async fn probe_candidates(cache: &Arc<ProbeCache>, candidates: Vec<Candidate>) -> Vec<JavaInstall> {
    let mut seen = HashSet::new();
    let mut set = JoinSet::new();
    for (i, cand) in candidates.into_iter().enumerate() {
        let key = std::fs::canonicalize(&cand.path).unwrap_or_else(|_| cand.path.clone());
        if !seen.insert(key) {
            continue;
        }
        let cache = Arc::clone(cache);
        set.spawn(async move {
            let found = match cache.probe(&cand.path).await {
                Ok(mut install) => {
                    install.source = cand.source;
                    Some(install)
                }
                Err(e) => {
                    tracing::debug!(java = %cand.path.display(), error = %e, "candidate discarded");
                    None
                }
            };
            (i, found)
        });
    }
    let mut found = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok((i, Some(install))) = joined {
            found.push((i, install));
        }
    }
    found.sort_by_key(|(i, _)| *i);
    found.into_iter().map(|(_, install)| install).collect()
}

/// `bin/java` of each managed Java, sorted by major version.
fn managed_bins(java_dir: &Path) -> Vec<(u32, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(java_dir) else {
        return Vec::new();
    };
    let mut out: Vec<(u32, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let major = e.file_name().to_str()?.parse::<u32>().ok()?;
            let bin = find_java_bin(&e.path(), BIN_SEARCH_DEPTH)?;
            Some((major, bin))
        })
        .collect();
    out.sort();
    out
}

impl Core {
    /// Managed, hand-chosen and system Java, without duplicates.
    pub async fn list_java(&self) -> Result<Vec<JavaInstall>> {
        self.list_java_with(&SystemSearch::from_env()).await
    }

    pub(crate) async fn list_java_with(&self, search: &SystemSearch) -> Result<Vec<JavaInstall>> {
        let overrides = self.settings().await.java_overrides;
        let java_dir = self.paths().java_dir();
        let search = search.clone();
        let (managed, system) =
            blocking(move || Ok((managed_bins(&java_dir), search.candidates()))).await?;

        let mut candidates: Vec<Candidate> = overrides
            .into_values()
            .map(|path| Candidate {
                path,
                source: JavaSource::Override,
            })
            .collect();
        candidates.extend(managed.into_iter().map(|(_, path)| Candidate {
            path,
            source: JavaSource::Managed,
        }));
        candidates.extend(system.into_iter().map(|path| Candidate {
            path,
            source: JavaSource::System,
        }));
        let cache = self.probe_cache().await;
        let found = probe_candidates(&cache, candidates).await;
        cache.save().await;
        Ok(found)
    }

    /// Looks for a Java for the major version `major`: the hand-chosen one, the managed one, a
    /// system one with that exact version and, from Java 17, the lowest one that is greater.
    /// Never a smaller one, nor a 32-bit one of the system when Shard is a 64-bit program.
    pub async fn find_java(&self, major: u32) -> Result<Option<JavaInstall>> {
        self.find_java_with(major, &SystemSearch::from_env()).await
    }

    pub(crate) async fn find_java_with(
        &self,
        major: u32,
        search: &SystemSearch,
    ) -> Result<Option<JavaInstall>> {
        self.find_java_for(major, search, false).await
    }

    /// With `lwjgl2`, a headless Java 8 of the system does not count: the window of LWJGL 2 does not
    /// open with it. A server and Minecraft 1.13 or newer do run.
    async fn find_java_for(
        &self,
        major: u32,
        search: &SystemSearch,
        lwjgl2: bool,
    ) -> Result<Option<JavaInstall>> {
        let cache = self.probe_cache().await;
        let found = self.find_java_cached(major, search, lwjgl2, &cache).await;
        cache.save().await;
        found
    }

    /// Probe cache of this core (`<datos>/cache/java-probe.json`).
    async fn probe_cache(&self) -> Arc<ProbeCache> {
        Arc::new(ProbeCache::load(self.paths().java_probe_cache_file()).await)
    }

    async fn find_java_cached(
        &self,
        major: u32,
        search: &SystemSearch,
        lwjgl2: bool,
        cache: &Arc<ProbeCache>,
    ) -> Result<Option<JavaInstall>> {
        // 1. Manual setting, only if it is exactly that version.
        if let Some(path) = self.settings().await.java_overrides.get(&major) {
            match cache.probe(path).await {
                Ok(mut install) if install.major == major => {
                    install.source = JavaSource::Override;
                    return Ok(Some(install));
                }
                Ok(install) => tracing::warn!(
                    java = %path.display(),
                    found = install.major,
                    "ignoring the chosen Java: this version needs Java {major}"
                ),
                Err(e) => {
                    tracing::warn!(java = %path.display(), error = %e, "ignoring the chosen Java")
                }
            }
        }

        // 2. Java gestionada.
        let java_dir = self.paths().java_dir();
        let managed = {
            let dir = java_dir.clone();
            blocking(move || Ok(managed_bins(&dir))).await?
        };
        if let Some((_, bin)) = managed.iter().find(|(m, _)| *m == major)
            && let Ok(mut install) = cache.probe(bin).await
            && install.major == major
        {
            install.source = JavaSource::Managed;
            return Ok(Some(install));
        }

        // 3. System with the exact version.
        let search = search.clone();
        let system = blocking(move || Ok(search.candidates())).await?;
        let mut system = probe_candidates(
            cache,
            system
                .into_iter()
                .map(|path| Candidate {
                    path,
                    source: JavaSource::System,
                })
                .collect(),
        )
        .await;
        system.retain(|j| !(cfg!(target_pointer_width = "64") && j.is_32_bit));
        system.retain(|j| !(lwjgl2 && j.major == 8 && is_headless_8(&j.path)));
        if let Some(install) = system.iter().find(|j| j.major == major) {
            return Ok(Some(install.clone()));
        }

        // 4. A newer one (the lowest), only for modern versions.
        if major >= MIN_MAJOR_FOR_NEWER {
            let managed = probe_candidates(
                cache,
                managed
                    .into_iter()
                    .filter(|(m, _)| *m > major)
                    .map(|(_, path)| Candidate {
                        path,
                        source: JavaSource::Managed,
                    })
                    .collect(),
            )
            .await;
            // The managed one goes first: it wins ties.
            return Ok(managed
                .into_iter()
                .chain(system)
                .filter(|j| j.major > major)
                .min_by_key(|j| j.major));
        }
        Ok(None)
    }

    /// Installs a JRE in `<datos>/java/<major>/`, from the first of [`SOURCES`] that works.
    pub async fn install_java(&self, major: u32) -> Result<JavaInstall> {
        self.install_java_task(major, next_task_id()).await
    }

    /// Like [`Core::install_java`], with the `task_id` of its progress events chosen by the
    /// caller (from [`crate::install::next_task_id`]), so that an interface knows which progress
    /// belongs to this install and not to a launch that also downloads Java.
    pub async fn install_java_task(&self, major: u32, task_id: u64) -> Result<JavaInstall> {
        self.install_java_de(None, SOURCES, major, task_id).await
    }

    /// Installs the Java that a game needs and is missing, for the instance `owner`: the download
    /// progress carries its id.
    pub(crate) async fn install_java_para(
        &self,
        owner: Option<&str>,
        major: u32,
    ) -> Result<JavaInstall> {
        let search = SystemSearch::from_env();
        self.install_missing_java(owner, SOURCES, major, &search, false)
            .await
    }

    /// Two launches at once may need the same one: the second waits and uses it.
    async fn install_missing_java(
        &self,
        owner: Option<&str>,
        sources: &[Source<'_>],
        major: u32,
        search: &SystemSearch,
        lwjgl2: bool,
    ) -> Result<JavaInstall> {
        let _java = self.java_lock(major).await;
        if let Some(java) = self.find_java_for(major, search, lwjgl2).await?
            && java.major == major
        {
            return Ok(java);
        }
        self.install_java_locked(owner, sources, major, next_task_id(), true)
            .await
    }

    /// One install per Java version at a time: they write the same folder.
    async fn java_lock(&self, major: u32) -> tokio::sync::OwnedMutexGuard<()> {
        self.inner
            .candados_instalacion
            .tomar(&format!("java:{major}"))
            .await
    }

    /// The suitable Java if it exists; otherwise, it installs it.
    pub async fn ensure_java(&self, major: u32) -> Result<JavaInstall> {
        match self.find_java(major).await? {
            Some(install) => Ok(install),
            None => self.install_java_para(None, major).await,
        }
    }

    /// The Java to start a Minecraft `mc` that asks for `major`, for the instance `owner`.
    ///
    /// Vanilla starts with a newer Java. A loader reads the classes of Java itself, so an old
    /// Forge breaks with one that came out after it: with mods it is the exact version, downloaded
    /// if it is missing. Without a network, or if the download fails, the newer one is tried, or a
    /// 32-bit one of the system, which starts the game with little memory, or a headless one.
    pub async fn java_for_game(
        &self,
        loader: LoaderKind,
        mc: &str,
        major: u32,
        owner: Option<&str>,
    ) -> Result<JavaInstall> {
        let search = SystemSearch::from_env();
        self.java_for_game_with(loader, mc, major, owner, &search, SOURCES)
            .await
    }

    async fn java_for_game_with(
        &self,
        loader: LoaderKind,
        mc: &str,
        major: u32,
        owner: Option<&str>,
        search: &SystemSearch,
        sources: &[Source<'_>],
    ) -> Result<JavaInstall> {
        let lwjgl2 = is_before(mc, "1.13");
        let found = self.find_java_for(major, search, lwjgl2).await?;
        if let Some(java) = &found
            && (java.major == major || loader == LoaderKind::Vanilla)
        {
            return Ok(java.clone());
        }
        let error = if self.http().is_offline() {
            Error::JavaRequired { major }
        } else {
            match self
                .install_missing_java(owner, sources, major, search, lwjgl2)
                .await
            {
                Ok(installed) => return Ok(installed),
                Err(e) => e,
            }
        };
        let other = match found {
            Some(newer) => Some(newer),
            // Only the 32-bit and the headless ones were left out.
            None => {
                let all = self.list_java_with(search).await?;
                all.into_iter().find(|j| j.major == major)
            }
        };
        let Some(other) = other else {
            return Err(error);
        };
        tracing::warn!(major, java = %other.path.display(), error = %error, "using a less suitable Java");
        Ok(other)
    }

    /// Tests: from a simulated Adoptium, without a second source.
    #[cfg(test)]
    async fn install_java_from(
        &self,
        api_base: &str,
        major: u32,
        task_id: u64,
    ) -> Result<JavaInstall> {
        self.install_java_de(None, &[Source::adoptium(api_base)], major, task_id)
            .await
    }

    /// Like [`Core::install_java_task`], with the instance that asks for the Java: its `Progress`
    /// events carry it in `owner`.
    async fn install_java_de(
        &self,
        owner: Option<&str>,
        sources: &[Source<'_>],
        major: u32,
        task_id: u64,
    ) -> Result<JavaInstall> {
        let _java = self.java_lock(major).await;
        self.install_java_locked(owner, sources, major, task_id, false)
            .await
    }

    /// `install_java_de` with the lock taken. With `missing`, a Java that another process
    /// installed in the meantime is kept: a game may be starting with it.
    async fn install_java_locked(
        &self,
        owner: Option<&str>,
        sources: &[Source<'_>],
        major: u32,
        task_id: u64,
        missing: bool,
    ) -> Result<JavaInstall> {
        if self.http().is_offline() {
            return Err(Error::Offline {
                url: sources.first().map(|s| s.api.into()).unwrap_or_default(),
            });
        }
        if major == 0 {
            return Err(Error::InvalidInput("the Java version cannot be 0".into()));
        }
        let events = self.inner.events.clone();
        let owner = owner.map(str::to_owned);
        let progress = move |done: u64, total: u64| {
            events.emit(Event::Progress {
                task_id,
                owner: owner.clone(),
                stage: "java".into(),
                done,
                total,
                unit: ProgressUnit::Bytes,
            });
        };

        let task = TaskGuard::new(&self.inner.events, task_id);
        let result = async {
            let mut failures = Vec::new();
            for (i, source) in sources.iter().enumerate() {
                let last = i + 1 == sources.len();
                match self
                    .install_from_source(source, last, major, missing, &progress)
                    .await
                {
                    Ok(java) => return Ok(java),
                    Err(Failure::Here(e)) => return Err(e),
                    Err(failure) => {
                        tracing::warn!(major, source = source.name(), %failure, "no Java from it");
                        failures.push((source.name(), failure));
                    }
                }
            }
            Err(sources::all_failed(major, failures))
        }
        .await;

        task.finish(&result);
        result
    }

    /// Downloads the Java `major` of `source`, checks it and puts it in its place. `last`: there
    /// is no other source to try, so it is worth being patient with this one.
    async fn install_from_source(
        &self,
        source: &Source<'_>,
        last: bool,
        major: u32,
        missing: bool,
        progress: impl Fn(u64, u64),
    ) -> std::result::Result<JavaInstall, Failure> {
        let http = self.http();
        let platform = sources::platform_for(major, Platform::current());
        let package = source.find(http, major, &platform, last).await?;
        let name = single_segment(&package.name)?.to_owned();

        let java_dir = self.paths().java_dir();
        let tmp = java_dir.join(".tmp");
        tokio::fs::create_dir_all(&tmp)
            .await
            .map_err(|e| Error::io(&tmp, e))?;
        // Names of its own: another process may be installing the same one.
        let unique = fastrand::u32(..);
        let archive = tmp.join(format!("{unique:08x}-{name}"));
        let extract = tmp.join(format!("extract-{unique:08x}"));

        let result = async {
            package.download(http, &archive, last, progress).await?;
            tokio::fs::create_dir_all(&extract)
                .await
                .map_err(|e| Error::io(&extract, e))?;
            {
                let (archive, extract) = (archive.clone(), extract.clone());
                blocking(move || extract_archive(&archive, &extract)).await?;
            }
            let root = single_top_dir(&extract).await?;
            let target = java_dir.join(major.to_string());
            // The rename does not replace a folder with something inside.
            if !missing || move_dir(&root, &target).await.is_err() {
                if missing && let Ok(java) = probe_managed(&target, major).await {
                    return Ok(java);
                }
                replace_dir(&root, &target, &tmp).await?;
            }
            probe_managed(&target, major).await
        }
        .await;

        let _ = tokio::fs::remove_file(&archive).await;
        let _ = tokio::fs::remove_dir_all(&extract).await;
        result
    }
}

/// The Java `major` just installed in `target`, checked by running it.
async fn probe_managed(target: &Path, major: u32) -> std::result::Result<JavaInstall, Failure> {
    let dir = target.to_path_buf();
    let bin = blocking(move || {
        let bin = find_java_bin(&dir, BIN_SEARCH_DEPTH).ok_or_else(|| {
            Error::InvalidInput(format!("the Java archive has no bin/{}", exe_name()))
        })?;
        set_executable(&bin)?;
        Ok(bin)
    })
    .await?;
    let mut install = probe(&bin).await.map_err(Failure::Here)?;
    if install.major != major {
        return Err(Failure::Failed(Error::InvalidInput(format!(
            "Java {major} was requested but {} is Java {}",
            bin.display(),
            install.major
        ))));
    }
    install.source = JavaSource::Managed;
    Ok(install)
}

// ---------------------------------------------------------------------------
// Extraction
// ---------------------------------------------------------------------------

/// Unpacks a `.zip` or `.tar.gz` into `dest` (which must exist).
pub(crate) fn extract_archive(archive: &Path, dest: &Path) -> Result<()> {
    let name = archive
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let root = std::fs::canonicalize(dest).map_err(|e| Error::io(dest, e))?;
    if name.ends_with(".zip") {
        extract_zip(archive, &root)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        extract_tar_gz(archive, &root)
    } else {
        Err(Error::InvalidInput(format!(
            "unsupported archive format: {name}"
        )))
    }
}

/// Destination of an archive entry inside `root`, creating its parent folders. `None` if the
/// entry is the root itself (`./`). Rejects `..`, absolute paths and any parent that, through
/// links, ends up outside `root`.
fn entry_target(root: &Path, rel: &str) -> Result<Option<PathBuf>> {
    if Path::new(rel)
        .components()
        .all(|c| matches!(c, Component::CurDir))
    {
        return Ok(None);
    }
    let out = safe_join(root, rel)?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        ensure_inside(root, parent)?;
    }
    Ok(Some(out))
}

fn ensure_inside(root: &Path, path: &Path) -> Result<()> {
    let real = std::fs::canonicalize(path).map_err(|e| Error::io(path, e))?;
    if real.starts_with(root) {
        Ok(())
    } else {
        Err(Error::InvalidPath(format!(
            "the entry escapes the destination directory: {}",
            path.display()
        )))
    }
}

fn make_dir(root: &Path, out: &Path) -> Result<()> {
    std::fs::create_dir_all(out).map_err(|e| Error::io(out, e))?;
    ensure_inside(root, out)
}

/// Creates a symbolic link whose target stays inside `root`. Only relative targets with `..`
/// at the start (`../../lib/x`) are accepted, which is what the JDKs use; this way the target
/// is computed without following other links.
#[cfg(unix)]
fn make_symlink(root: &Path, link: &Path, target: &str) -> Result<()> {
    let unsafe_link = || {
        Error::InvalidPath(format!(
            "unsafe symbolic link: {} -> {target:?}",
            link.display()
        ))
    };
    if target.is_empty() || target.contains('\0') {
        return Err(unsafe_link());
    }
    let parent = link.parent().ok_or_else(unsafe_link)?;
    let mut resolved = std::fs::canonicalize(parent).map_err(|e| Error::io(parent, e))?;
    let mut leading = true;
    for comp in Path::new(target).components() {
        match comp {
            Component::ParentDir if leading => {
                if !resolved.pop() {
                    return Err(unsafe_link());
                }
            }
            Component::Normal(c) => {
                leading = false;
                resolved.push(c);
            }
            Component::CurDir => {}
            _ => return Err(unsafe_link()),
        }
    }
    if !resolved.starts_with(root) {
        return Err(unsafe_link());
    }
    match std::fs::remove_file(link) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io(link, e)),
    }
    match std::os::unix::fs::symlink(target, link) {
        // The disk has no links (exFAT, FAT). A Java package uses them for repeated licences and
        // manuals, which it does not need to run: they are skipped, as on Windows.
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EPERM | libc::ENOTSUP | libc::ENOSYS)
            ) =>
        {
            tracing::debug!(link = %link.display(), "skipping a symbolic link: {e}");
            Ok(())
        }
        done => done.map_err(|e| Error::io(link, e)),
    }
}

#[cfg(not(unix))]
fn make_symlink(_root: &Path, link: &Path, _target: &str) -> Result<()> {
    tracing::debug!(link = %link.display(), "skipping a symbolic link");
    Ok(())
}

fn extract_tar_gz(archive: &Path, root: &Path) -> Result<()> {
    let file = File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(BufReader::new(file)));
    tar.set_preserve_permissions(true);
    tar.set_unpack_xattrs(false);
    let bad = |e: std::io::Error| Error::io(archive, e);

    for entry in tar.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        let rel = entry
            .path()
            .map_err(bad)?
            .to_str()
            .ok_or_else(|| Error::InvalidPath("entry name is not UTF-8".into()))?
            .to_owned();
        let Some(out) = entry_target(root, &rel)? else {
            continue;
        };
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            make_dir(root, &out)?;
        } else if kind.is_symlink() {
            let target = entry
                .link_name()
                .map_err(bad)?
                .and_then(|t| t.to_str().map(str::to_owned))
                .ok_or_else(|| Error::InvalidPath(format!("link without a target: {rel:?}")))?;
            make_symlink(root, &out, &target)?;
        } else if kind.is_hard_link() {
            let target = entry
                .link_name()
                .map_err(bad)?
                .and_then(|t| t.to_str().map(str::to_owned))
                .ok_or_else(|| Error::InvalidPath(format!("link without a target: {rel:?}")))?;
            let src = safe_join(root, &target)?;
            if std::fs::symlink_metadata(&src).is_ok_and(|m| m.is_symlink()) {
                // A hard link to a symbolic link would be the same link in another folder, and its
                // relative target would point somewhere else (maybe outside `root`). It is created
                // as a new link, validated from its own folder.
                let link = std::fs::read_link(&src).map_err(|e| Error::io(&src, e))?;
                let link = link
                    .to_str()
                    .ok_or_else(|| Error::InvalidPath(format!("link without a target: {rel:?}")))?;
                make_symlink(root, &out, link)?;
            } else {
                let _ = std::fs::remove_file(&out);
                // A disk without links (exFAT, FAT) gets a copy.
                if std::fs::hard_link(&src, &out).is_err() {
                    std::fs::copy(&src, &out).map_err(|e| Error::io(&out, e))?;
                }
            }
        } else if kind.is_file() {
            entry.unpack(&out).map_err(|e| Error::io(&out, e))?;
        }
        // Other types (devices, FIFOs, global headers) are not extracted.
    }
    Ok(())
}

fn extract_zip(archive: &Path, root: &Path) -> Result<()> {
    let file = File::open(archive).map_err(|e| Error::io(archive, e))?;
    let zip_err = |e: zip::result::ZipError| {
        Error::InvalidInput(format!("invalid zip ({}): {e}", archive.display()))
    };
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(zip_err)?;

    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(zip_err)?;
        let rel = entry.name().map_err(zip_err)?.into_owned();
        let Some(out) = entry_target(root, &rel)? else {
            continue;
        };
        if entry.is_dir() {
            make_dir(root, &out)?;
        } else if entry.is_symlink() {
            let mut target = String::new();
            std::io::Read::read_to_string(&mut entry, &mut target)
                .map_err(|e| Error::io(archive, e))?;
            make_symlink(root, &out, &target)?;
        } else {
            let mut dest = File::create(&out).map_err(|e| Error::io(&out, e))?;
            std::io::copy(&mut entry, &mut dest).map_err(|e| Error::io(&out, e))?;
            dest.flush().map_err(|e| Error::io(&out, e))?;
            drop(dest);
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))
                    .map_err(|e| Error::io(&out, e))?;
            }
        }
    }
    Ok(())
}

/// The only top-level directory of the extracted archive; if there are several entries, the
/// extraction directory itself.
async fn single_top_dir(extract: &Path) -> Result<PathBuf> {
    let mut entries = tokio::fs::read_dir(extract)
        .await
        .map_err(|e| Error::io(extract, e))?;
    let mut found = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|e| Error::io(extract, e))?
    {
        found.push(entry);
    }
    if let [only] = found.as_slice()
        && only.file_type().await.is_ok_and(|t| t.is_dir())
    {
        return Ok(only.path());
    }
    Ok(extract.to_path_buf())
}

/// Moves a Java. Right after it is extracted, an antivirus can have one of its files open.
async fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || rename_waiting(&from, &to)).await?
}

/// Puts `new` at `target`: sets the previous one aside, moves the new one and deletes the
/// old one.
async fn replace_dir(new: &Path, target: &Path, tmp: &Path) -> Result<()> {
    let old = if tokio::fs::symlink_metadata(target).await.is_ok() {
        let old = tmp.join(format!("old-{:08x}", fastrand::u32(..)));
        move_dir(target, &old)
            .await
            .map_err(|e| Error::io(target, e))?;
        Some(old)
    } else {
        None
    };
    if let Err(e) = move_dir(new, target).await {
        if let Some(old) = &old {
            let _ = move_dir(old, target).await;
        }
        return Err(Error::io(target, e));
    }
    if let Some(old) = old {
        let _ = tokio::fs::remove_dir_all(&old).await;
    }
    Ok(())
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).map_err(|e| Error::io(path, e))?;
    let mut perms = meta.permissions();
    perms.set_mode(perms.mode() | 0o111);
    std::fs::set_permissions(path, perms).map_err(|e| Error::io(path, e))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::Options;
    use crate::net::RetryPolicy;
    use crate::secrets::MemoryStore;
    use sha2::{Digest, Sha256};
    use std::sync::Arc;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    pub(super) async fn core(dir: &Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            retry: Some(RetryPolicy {
                max_attempts: 2,
                base_delay: Duration::from_millis(1),
                max_delay: Duration::from_millis(5),
            }),
            ..Options::default()
        })
        .await
        .unwrap()
    }

    // --- parse_major / probe output ---

    #[test]
    fn parse_major_cadenas_reales() {
        let casos = [
            ("1.8.0_412", Some(8)),
            ("1.8.0_292-b10", Some(8)),
            ("1.8.0-internal", Some(8)),
            ("1.7.0_80", Some(7)),
            ("1.8", Some(8)),
            ("9", Some(9)),
            ("9.0.4", Some(9)),
            ("10.0.2", Some(10)),
            ("11.0.22", Some(11)),
            ("11.0.22+7", Some(11)),
            ("16.0.1", Some(16)),
            ("17.0.2", Some(17)),
            ("17.0.2+8-LTS", Some(17)),
            ("21", Some(21)),
            ("21-ea", Some(21)),
            ("21.0.12.1", Some(21)),
            ("25", Some(25)),
            ("25.0.1", Some(25)),
            ("26-ea", Some(26)),
            ("  17.0.1 \n", Some(17)),
            ("10", Some(10)),
            ("", None),
            ("abc", None),
            ("-1", None),
            ("1.", None),
            ("1.x", None),
            ("ea", None),
            ("99999999999", None),
        ];
        for (input, esperado) in casos {
            assert_eq!(parse_major(input), esperado, "{input:?}");
        }
    }

    #[test]
    fn salida_con_propiedades() {
        let text = "Property settings:\n    java.vendor = Eclipse Adoptium\n    java.version = 21.0.5\n    java.version.date = 2024-10-15\n    java.vm.vendor = Eclipse Adoptium\n\nopenjdk version \"21.0.5\" 2024-10-15 LTS\n";
        assert_eq!(
            parse_probe_output(text),
            Some(("21.0.5".into(), Some("Eclipse Adoptium".into())))
        );
    }

    #[test]
    fn salida_solo_con_version() {
        assert_eq!(
            parse_probe_output("java version \"1.8.0_412\"\nJava(TM) SE Runtime Environment\n"),
            Some(("1.8.0_412".into(), None))
        );
        assert_eq!(
            parse_probe_output("openjdk version \"17.0.2\" 2022-01-18\n"),
            Some(("17.0.2".into(), None))
        );
        assert_eq!(parse_probe_output("bash: java: command not found"), None);
        assert_eq!(parse_probe_output(""), None);
    }

    // --- probing with a fake `java` ---

    /// Writes an executable script that imitates `java`. Retries if the kernel answers ETXTBSY
    /// (another thread launched a process while it was being written).
    #[cfg(unix)]
    fn fake_java(home: &Path, version: &str, vendor: Option<&str>) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = home.join("bin/java");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let vendor_line = vendor
            .map(|v| format!("echo '    java.vendor = {v}' >&2\n"))
            .unwrap_or_default();
        let script = format!(
            "#!/bin/sh\necho 'Property settings:' >&2\necho '    java.version = {version}' >&2\n{vendor_line}echo 'openjdk version \"{version}\"' >&2\n"
        );
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[cfg(unix)]
    async fn probe_retry(bin: &Path) -> Result<JavaInstall> {
        for _ in 0..20 {
            match probe(bin).await {
                Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                other => return other,
            }
        }
        probe(bin).await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_lee_la_version_de_un_java_falso() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_java(dir.path(), "21.0.5", Some("Eclipse Adoptium"));
        let install = probe_retry(&bin).await.unwrap();
        assert_eq!(install.major, 21);
        assert_eq!(install.version, "21.0.5");
        assert_eq!(install.vendor.as_deref(), Some("Eclipse Adoptium"));
        assert_eq!(install.path, bin);

        let bin8 = fake_java(&dir.path().join("j8"), "1.8.0_412", None);
        let install = probe_retry(&bin8).await.unwrap();
        assert_eq!(install.major, 8);
        assert_eq!(install.vendor, None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_rechaza_lo_que_no_es_java() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("java");
        std::fs::write(&fake, "#!/bin/sh\necho hola\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = loop {
            match probe(&fake).await {
                Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                other => break other.unwrap_err(),
            }
        };
        assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
        let err = probe(&dir.path().join("no-existe")).await.unwrap_err();
        assert!(matches!(err, Error::Io { .. }), "{err:?}");
    }

    // --- search ---

    #[cfg(unix)]
    struct Fixture {
        _dir: tempfile::TempDir,
        core: Core,
        data: PathBuf,
        root: PathBuf,
    }

    #[cfg(unix)]
    impl Fixture {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            let root = dir.path().join("jvm");
            std::fs::create_dir_all(&root).unwrap();
            Self {
                core: core(&data).await,
                data,
                root,
                _dir: dir,
            }
        }

        /// Only looks at `jvm/` (no real `PATH` or `JAVA_HOME`).
        fn search(&self) -> SystemSearch {
            SystemSearch {
                java_home: None,
                path: None,
                roots: vec![self.root.clone()],
            }
        }

        fn system(&self, name: &str, version: &str) -> PathBuf {
            fake_java(&self.root.join(name), version, None)
        }

        fn managed(&self, major: u32, sub: &str, version: &str) -> PathBuf {
            fake_java(
                &self.data.join("java").join(major.to_string()).join(sub),
                version,
                None,
            )
        }

        async fn find(&self, major: u32) -> Option<JavaInstall> {
            for _ in 0..20 {
                match self.core.find_java_with(major, &self.search()).await {
                    Ok(found) => return found,
                    Err(_) => tokio::time::sleep(Duration::from_millis(25)).await,
                }
            }
            panic!("find_java falló");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn find_java_prefiere_la_exacta_y_nunca_una_menor() {
        let f = Fixture::new().await;
        f.system("jdk-8", "1.8.0_412");
        f.system("jdk-17", "17.0.2");
        f.system("jdk-21", "21.0.5");
        f.system("jdk-25", "25");

        assert_eq!(f.find(8).await.unwrap().major, 8);
        let j17 = f.find(17).await.unwrap();
        assert_eq!((j17.major, j17.source), (17, JavaSource::System));
        assert_eq!(f.find(21).await.unwrap().major, 21);
        // Without the exact 21, the lowest one above it.
        std::fs::remove_dir_all(f.root.join("jdk-21")).unwrap();
        assert_eq!(f.find(21).await.unwrap().major, 25);
        // Java 9..16 do not accept a greater one.
        assert!(f.find(11).await.is_none());
        // Never a smaller one.
        assert!(f.find(26).await.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn find_java_acepta_mayor_solo_desde_17() {
        let f = Fixture::new().await;
        f.system("jdk-21", "21.0.5");
        f.system("jdk-25", "25");
        assert_eq!(f.find(17).await.unwrap().major, 21);
        assert_eq!(f.find(18).await.unwrap().major, 21);
        assert!(f.find(8).await.is_none());
        assert!(f.find(16).await.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn find_java_prefiere_la_gestionada_y_entiende_el_layout_de_macos() {
        let f = Fixture::new().await;
        f.system("jdk-21", "21.0.5");
        let bin = f.managed(21, "Contents/Home", "21.0.9");
        let found = f.find(21).await.unwrap();
        assert_eq!(found.source, JavaSource::Managed);
        assert_eq!(found.version, "21.0.9");
        assert_eq!(found.path, bin);

        // With a newer managed one and another from the system, the lowest wins.
        f.managed(25, "jdk-25-jre", "25.0.1");
        std::fs::remove_dir_all(f.data.join("java/21")).unwrap();
        std::fs::remove_dir_all(f.root.join("jdk-21")).unwrap();
        f.system("jdk-26", "26");
        let found = f.find(21).await.unwrap();
        assert_eq!((found.major, found.source), (25, JavaSource::Managed));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn find_java_override_solo_si_coincide_la_version() {
        let f = Fixture::new().await;
        let custom = fake_java(&f._dir.path().join("custom"), "17.0.9", Some("Zulu"));
        f.system("jdk-17", "17.0.2");
        f.core
            .update_settings(|s| {
                s.java_overrides.insert(17, custom.clone());
                s.java_overrides.insert(21, custom.clone());
            })
            .await
            .unwrap();

        let found = f.find(17).await.unwrap();
        assert_eq!(found.source, JavaSource::Override);
        assert_eq!(found.path, custom);
        // The override for 21 points to a 17: it is ignored and there is no valid 21.
        assert!(
            f.find(21)
                .await
                .is_none_or(|j| j.source != JavaSource::Override)
        );
    }

    /// The 32-bit Java 8 of java.com, first on the PATH of a 64-bit PC, cannot reserve the
    /// default memory (4096 MB): the 64-bit one goes, or none so that it is installed.
    #[cfg(all(unix, target_pointer_width = "64"))]
    #[tokio::test]
    async fn a_32_bit_java_of_the_system_is_not_chosen() {
        use std::os::unix::fs::PermissionsExt;
        // Lines of a real `java -XshowSettings:properties -version`.
        let with_bits = |home: &Path, arch: &str, bits: &str| {
            let bin = home.join("bin/java");
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            let script = format!(
                "#!/bin/sh\ncat >&2 <<'FIN'\nProperty settings:\n    java.vendor = Oracle Corporation\n    java.version = 1.8.0_401\n    os.arch = {arch}\n    sun.arch.data.model = {bits}\n\njava version \"1.8.0_401\"\nFIN\n"
            );
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            // Old and with its `release`: the second search takes it from the probe cache.
            std::fs::write(home.join("release"), "").unwrap();
            for file in [&bin, &home.join("release")] {
                let file = File::options().append(true).open(file).unwrap();
                file.set_modified(std::time::UNIX_EPOCH).unwrap();
            }
            bin
        };
        let f = Fixture::new().await;
        let java_32 = with_bits(&f.root.join("x86"), "x86", "32");
        let java_64 = with_bits(&f.root.join("x64"), "amd64", "64");
        // Both answer: neither is discarded for another reason.
        assert_eq!(probe_retry(&java_32).await.unwrap().major, 8);
        assert_eq!(probe_retry(&java_64).await.unwrap().major, 8);

        let find = async |dirs: &[&Path]| {
            let search = SystemSearch {
                java_home: None,
                path: std::env::join_paths(dirs).ok(),
                roots: Vec::new(),
            };
            let found = f.core.find_java_with(8, &search).await.unwrap();
            found.map(|j| j.path)
        };
        let (dir_32, dir_64) = (java_32.parent().unwrap(), java_64.parent().unwrap());
        assert_eq!(find(&[dir_32, dir_64]).await, Some(java_64));
        assert_eq!(find(&[dir_32]).await, None);

        // If the 64-bit one cannot be installed, it is better than nothing: with less memory the
        // game starts.
        let offline = Core::open(crate::Options {
            data_dir: Some(f.data.clone()),
            offline: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let search = SystemSearch {
            java_home: None,
            path: std::env::join_paths([dir_32]).ok(),
            roots: Vec::new(),
        };
        let sources = [Source::adoptium("http://127.0.0.1:1")];
        for core in [&offline, &f.core] {
            let java = async |major| {
                core.java_for_game_with(LoaderKind::Forge, "1.20.1", major, None, &search, &sources)
                    .await
            };
            assert_eq!(java(8).await.unwrap().path, java_32);
            assert!(java(17).await.is_err());
        }

        // One chosen by hand in the settings is used.
        let chosen = java_32.clone();
        f.core
            .update_settings(|s| {
                s.java_overrides.insert(8, chosen);
            })
            .await
            .unwrap();
        assert_eq!(find(&[]).await, Some(java_32));
    }

    /// With the headless Java 8 of a distribution the window of LWJGL 2 does not open: the game
    /// takes a full one, or Shard's own. A server does run with it.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_headless_java_8_of_the_system_does_not_start_the_game() {
        let server = MockServer::start().await;
        let bytes = fake_jre_tar_gz("1.8.0_412");
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/8/hotspot"))
            .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                &format!("{}/files/jre.tar.gz", server.uri()),
                "OpenJDK8U-jre.tar.gz",
                &bytes,
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/jre.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
        // What each package brings of the desktop.
        let ubuntu = ["libawt.so", "libawt_xawt.so", "libjawt.so"].as_slice();
        let rhel = ["libawt.so"].as_slice();
        let full = [ubuntu, &["libsplashscreen.so"]].concat();
        for libs in [ubuntu, rhel] {
            let f = Fixture::new().await;
            let java_8 = |name: &str, libs: &[&str]| {
                let arch = f.root.join(name).join("jre/lib/amd64");
                std::fs::create_dir_all(&arch).unwrap();
                for file in libs {
                    std::fs::write(arch.join(file), "").unwrap();
                }
                f.system(&format!("{name}/jre"), "1.8.0_514")
            };
            let headless = java_8("headless", libs);
            let full = java_8("full", &full);
            let unknown = java_8("unknown", &[]);
            // The PATH has a link to it, as in /usr/bin.
            let bin = f.root.join("usr-bin");
            std::fs::create_dir(&bin).unwrap();
            std::os::unix::fs::symlink(&headless, bin.join("java")).unwrap();
            for java in [&headless, &full, &unknown] {
                assert_eq!(probe_retry(java).await.unwrap().major, 8);
            }
            let search = |others: &[&Path]| SystemSearch {
                java_home: None,
                path: std::env::join_paths([&[bin.as_path()], others].concat()).ok(),
                roots: Vec::new(),
            };
            let game = async |others: &[&Path], api: &str| {
                let sources = [Source::adoptium(api)];
                f.core
                    .java_for_game_with(
                        LoaderKind::Vanilla,
                        "1.12.2",
                        8,
                        None,
                        &search(others),
                        &sources,
                    )
                    .await
                    .unwrap()
            };
            let nowhere = "http://127.0.0.1:1";

            // Minecraft 1.13 and newer (LWJGL 3) do open with it: nothing is downloaded.
            let uri = server.uri();
            let sources = [Source::adoptium(&uri)];
            let newer = f
                .core
                .java_for_game_with(
                    LoaderKind::Vanilla,
                    "1.16.5",
                    8,
                    None,
                    &search(&[]),
                    &sources,
                )
                .await
                .unwrap();
            assert_eq!(newer.path, bin.join("java"));

            for other in [&full, &unknown] {
                let found = game(&[other.parent().unwrap()], nowhere).await;
                assert_eq!(&found.path, other, "{libs:?}");
            }
            let for_server = f.core.find_java_with(8, &search(&[])).await.unwrap();
            assert_eq!(for_server.unwrap().path, bin.join("java"));
            // If its own cannot be downloaded, the headless one is better than nothing.
            assert_eq!(game(&[], nowhere).await.path, bin.join("java"));

            let mut java = game(&[], &server.uri()).await;
            for _ in 0..20 {
                if java.source == JavaSource::Managed {
                    break;
                }
                // An ETXTBSY of the fake `java` of the download: again.
                tokio::time::sleep(Duration::from_millis(25)).await;
                java = game(&[], &server.uri()).await;
            }
            assert_eq!(java.source, JavaSource::Managed, "{libs:?}: {java:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_java_une_fuentes_y_quita_duplicados() {
        let f = Fixture::new().await;
        let real = f.system("jdk-21", "21.0.5");
        std::os::unix::fs::symlink(f.root.join("jdk-21"), f.root.join("java-21-openjdk")).unwrap();
        f.system("jdk-17", "17.0.2");
        f.managed(8, "jre", "1.8.0_412");
        let mut search = f.search();
        // JAVA_HOME points to the same Java that is already in the folder.
        search.java_home = Some(f.root.join("jdk-21").into_os_string());
        // PATH with the same Java plus a directory without Java.
        search.path = std::env::join_paths([
            f.root.join("jdk-21/bin"),
            f.root.join("jdk-17/bin"),
            f.root.clone(),
        ])
        .ok();

        let mut list = Vec::new();
        for _ in 0..20 {
            match f.core.list_java_with(&search).await {
                Ok(l) if l.len() == 3 => {
                    list = l;
                    break;
                }
                _ => tokio::time::sleep(Duration::from_millis(25)).await,
            }
        }
        let majors: Vec<_> = list.iter().map(|j| (j.major, j.source)).collect();
        assert_eq!(
            majors,
            vec![
                (8, JavaSource::Managed),
                (21, JavaSource::System),
                (17, JavaSource::System)
            ]
        );
        assert_eq!(list[1].path, real);
    }

    // --- extraction ---

    type TarBuilder = tar::Builder<flate2::write::GzEncoder<Vec<u8>>>;
    type BuildTar = Box<dyn FnOnce(&mut TarBuilder)>;

    fn tar_gz(build: impl FnOnce(&mut tar::Builder<flate2::write::GzEncoder<Vec<u8>>>)) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        build(&mut builder);
        builder.into_inner().unwrap().finish().unwrap()
    }

    /// Adds an entry with the raw name (the `Builder` does not allow `..`).
    fn raw_entry(
        b: &mut tar::Builder<flate2::write::GzEncoder<Vec<u8>>>,
        name: &str,
        kind: tar::EntryType,
        link: Option<&str>,
        mode: u32,
        data: &[u8],
    ) {
        let mut h = tar::Header::new_gnu();
        h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_entry_type(kind);
        h.set_mode(mode);
        h.set_size(data.len() as u64);
        if let Some(link) = link {
            h.set_link_name(link).unwrap();
        }
        h.set_cksum();
        b.append(&h, data).unwrap();
    }

    fn write_archive(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn tar_extrae_y_conserva_permisos() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = tar_gz(|b| {
            raw_entry(b, "./", tar::EntryType::Directory, None, 0o755, b"");
            raw_entry(b, "jdk/", tar::EntryType::Directory, None, 0o755, b"");
            raw_entry(
                b,
                "jdk/bin/java",
                tar::EntryType::Regular,
                None,
                0o755,
                b"#!/bin/sh\n",
            );
            raw_entry(
                b,
                "jdk/release",
                tar::EntryType::Regular,
                None,
                0o644,
                b"x=1\n",
            );
            raw_entry(
                b,
                "jdk/legal/a.md",
                tar::EntryType::Regular,
                None,
                0o644,
                b"a",
            );
            raw_entry(
                b,
                "jdk/legal/b.md",
                tar::EntryType::Symlink,
                Some("a.md"),
                0o777,
                b"",
            );
            raw_entry(
                b,
                "jdk/legal/c.md",
                tar::EntryType::Symlink,
                Some("../release"),
                0o777,
                b"",
            );
            raw_entry(
                b,
                "jdk/legal/d.md",
                tar::EntryType::Link,
                Some("jdk/legal/a.md"),
                0o644,
                b"",
            );
        });
        let archive = write_archive(dir.path(), "x.tar.gz", &bytes);
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        extract_archive(&archive, &out).unwrap();

        assert_eq!(std::fs::read(out.join("jdk/release")).unwrap(), b"x=1\n");
        assert_eq!(std::fs::read(out.join("jdk/legal/d.md")).unwrap(), b"a");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(out.join("jdk/bin/java"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
            let mode = std::fs::metadata(out.join("jdk/release"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0);
            assert_eq!(std::fs::read(out.join("jdk/legal/b.md")).unwrap(), b"a");
            assert_eq!(std::fs::read(out.join("jdk/legal/c.md")).unwrap(), b"x=1\n");
        }
    }

    #[test]
    fn tar_rechaza_entradas_peligrosas() {
        let malos: Vec<(&str, BuildTar)> = vec![
            (
                "..",
                Box::new(|b| raw_entry(b, "../evil", tar::EntryType::Regular, None, 0o644, b"x")),
            ),
            (
                "interno ..",
                Box::new(|b| {
                    raw_entry(
                        b,
                        "a/../../evil",
                        tar::EntryType::Regular,
                        None,
                        0o644,
                        b"x",
                    )
                }),
            ),
            (
                "absoluta",
                Box::new(|b| raw_entry(b, "/tmp/evil", tar::EntryType::Regular, None, 0o644, b"x")),
            ),
            (
                "dir ..",
                Box::new(|b| raw_entry(b, "../dir/", tar::EntryType::Directory, None, 0o755, b"")),
            ),
        ];
        #[cfg(unix)]
        let malos = {
            let mut malos = malos;
            malos.push((
                "enlace absoluto",
                Box::new(|b| {
                    raw_entry(b, "d/l", tar::EntryType::Symlink, Some("/etc"), 0o777, b"")
                }),
            ));
            malos.push((
                "enlace que escapa",
                Box::new(|b| {
                    raw_entry(
                        b,
                        "d/l",
                        tar::EntryType::Symlink,
                        Some("../../x"),
                        0o777,
                        b"",
                    )
                }),
            ));
            malos.push((
                "enlace con .. intermedio",
                Box::new(|b| {
                    raw_entry(
                        b,
                        "d/l",
                        tar::EntryType::Symlink,
                        Some("a/../../../x"),
                        0o777,
                        b"",
                    )
                }),
            ));
            malos.push((
                "escribir a través de un enlace",
                Box::new(|b| {
                    raw_entry(b, "d/up", tar::EntryType::Symlink, Some(".."), 0o777, b"");
                    raw_entry(
                        b,
                        "d/up/up2",
                        tar::EntryType::Symlink,
                        Some("../../out-evil"),
                        0o777,
                        b"",
                    );
                }),
            ));
            malos.push((
                "enlace duro fuera",
                Box::new(|b| {
                    raw_entry(b, "h", tar::EntryType::Link, Some("../secret"), 0o644, b"")
                }),
            ));
            malos
        };
        for (what, build) in malos {
            let dir = tempfile::tempdir().unwrap();
            let archive = write_archive(dir.path(), "m.tar.gz", &tar_gz(build));
            let out = dir.path().join("sub/out");
            std::fs::create_dir_all(&out).unwrap();
            let err = extract_archive(&archive, &out).unwrap_err();
            assert!(matches!(err, Error::InvalidPath(_)), "{what}: {err:?}");
            assert!(!dir.path().join("evil").exists(), "{what}");
            assert!(!dir.path().join("sub/evil").exists(), "{what}");
            assert!(!dir.path().join("out-evil").exists(), "{what}");
        }
    }

    fn zip_bytes(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data, mode) in entries {
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
            if name.ends_with('/') {
                zip.add_directory(*name, opts).unwrap();
            } else {
                zip.start_file(*name, opts).unwrap();
                zip.write_all(data).unwrap();
            }
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn zip_extrae_y_conserva_permisos() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = zip_bytes(&[
            ("jdk/", b"", 0o755),
            ("jdk/bin/java.exe", b"MZ", 0o755),
            ("jdk/release", b"x=1\n", 0o644),
        ]);
        let archive = write_archive(dir.path(), "x.zip", &bytes);
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        extract_archive(&archive, &out).unwrap();
        assert_eq!(std::fs::read(out.join("jdk/bin/java.exe")).unwrap(), b"MZ");
        assert_eq!(std::fs::read(out.join("jdk/release")).unwrap(), b"x=1\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(out.join("jdk/bin/java.exe"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
        }
    }

    #[test]
    fn zip_rechaza_entradas_peligrosas() {
        for (what, name) in [
            ("..", "../evil"),
            ("interno ..", "a/../../evil"),
            ("absoluta", "/tmp/evil"),
            ("barra invertida", "..\\evil"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let archive = write_archive(dir.path(), "m.zip", &zip_bytes(&[(name, b"x", 0o644)]));
            let out = dir.path().join("sub/out");
            std::fs::create_dir_all(&out).unwrap();
            let err = extract_archive(&archive, &out).unwrap_err();
            assert!(matches!(err, Error::InvalidPath(_)), "{what}: {err:?}");
            assert!(!dir.path().join("evil").exists(), "{what}");
            assert!(!dir.path().join("sub/evil").exists(), "{what}");
        }
    }

    #[test]
    fn formato_desconocido() {
        let dir = tempfile::tempdir().unwrap();
        let archive = write_archive(dir.path(), "x.rar", b"x");
        let err = extract_archive(&archive, dir.path()).unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    }

    // --- install against a simulated server ---

    #[cfg(unix)]
    pub(super) fn fake_jre_tar_gz(version: &str) -> Vec<u8> {
        let script = format!(
            "#!/bin/sh\necho '    java.version = {version}' >&2\necho '    java.vendor = Eclipse Adoptium' >&2\n"
        );
        tar_gz(|b| {
            raw_entry(
                b,
                "jdk-fake-jre/",
                tar::EntryType::Directory,
                None,
                0o755,
                b"",
            );
            // Without the execute bit in the archive: `install_java` sets it.
            raw_entry(
                b,
                "jdk-fake-jre/bin/java",
                tar::EntryType::Regular,
                None,
                0o644,
                script.as_bytes(),
            );
            raw_entry(
                b,
                "jdk-fake-jre/release",
                tar::EntryType::Regular,
                None,
                0o644,
                b"x=1\n",
            );
        })
    }

    pub(super) fn asset_json(link: &str, name: &str, bytes: &[u8]) -> String {
        serde_json::json!([{
            "binary": { "package": {
                "link": link,
                "name": name,
                "checksum": hex::encode(Sha256::digest(bytes)),
                "size": bytes.len(),
            }},
            "release_name": "jdk-21.0.5+11",
        }])
        .to_string()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn el_progreso_de_java_lleva_la_instancia_que_la_pide() {
        let server = MockServer::start().await;
        let bytes = fake_jre_tar_gz("21.0.5");
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/21/hotspot"))
            .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                &format!("{}/files/jre.tar.gz", server.uri()),
                "OpenJDK21U-jre_x64_linux_hotspot_21.0.5_11.tar.gz",
                &bytes,
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/jre.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut events = core.subscribe();
        let task = next_task_id();
        for _ in 0..20 {
            match core
                .install_java_de(
                    Some("survival"),
                    &[Source::adoptium(&server.uri())],
                    21,
                    task,
                )
                .await
            {
                Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                other => {
                    other.unwrap();
                    break;
                }
            }
        }
        let mut progresos = 0;
        while let Ok(ev) = events.try_recv() {
            if let Event::Progress { owner, .. } = ev {
                assert_eq!(owner.as_deref(), Some("survival"));
                progresos += 1;
            }
        }
        assert!(progresos > 0, "sin progreso");
    }

    /// The fake JRE 21 in `server`. The second download of its archive takes `second`.
    #[cfg(unix)]
    async fn mount_java_21(server: &MockServer, second: Duration) {
        let bytes = fake_jre_tar_gz("21.0.5");
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/21/hotspot"))
            .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                &format!("{}/files/jre.tar.gz", server.uri()),
                "OpenJDK21U-jre_x64_linux_hotspot_21.0.5_11.tar.gz",
                &bytes,
            )))
            .mount(server)
            .await;
        let archive = ResponseTemplate::new(200).set_body_bytes(bytes);
        Mock::given(method("GET"))
            .and(path("/files/jre.tar.gz"))
            .respond_with(archive.clone())
            .up_to_n_times(1)
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/jre.tar.gz"))
            .respond_with(archive.set_delay(second))
            .mount(server)
            .await;
    }

    #[cfg(unix)]
    fn is_etxtbsy(r: &Result<JavaInstall>) -> bool {
        matches!(r, Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26))
    }

    /// Two instances launched at once that need the same missing Java: it is downloaded once and
    /// both start with it.
    #[cfg(unix)]
    #[tokio::test]
    async fn two_launches_that_need_the_same_java_both_get_it() {
        for _ in 0..20 {
            let server = MockServer::start().await;
            mount_java_21(&server, Duration::ZERO).await;
            let dir = tempfile::tempdir().unwrap();
            let core = core(dir.path()).await;
            let (search, uri) = (SystemSearch::default(), server.uri());
            let only = [Source::adoptium(&uri)];
            let launch = |who| {
                core.java_for_game_with(LoaderKind::Fabric, "1.21.1", 21, Some(who), &search, &only)
            };
            let (a, b) = tokio::join!(launch("survival"), launch("skyblock"));
            // ETXTBSY of the fake `java`: again.
            if is_etxtbsy(&a) || is_etxtbsy(&b) {
                continue;
            }
            assert_eq!(a.unwrap(), b.unwrap());
            let requests = server.received_requests().await.unwrap();
            let downloads = requests
                .iter()
                .filter(|r| r.url.path() == "/files/jre.tar.gz")
                .count();
            assert_eq!(downloads, 1);
            return;
        }
        panic!("always ETXTBSY");
    }

    /// The first check of a healthy Java on a busy hard disk takes 11 s (of a simulated clock): Play
    /// uses it, instead of taking it as missing and downloading it again.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_installed_java_is_used_and_not_downloaded_again() {
        let f = Fixture::new().await;
        let bin = f.managed(21, "", "21.0.5");
        let (started, go) = (f.root.join("started"), f.root.join("go"));
        let wait = format!(
            "#!/bin/sh\necho > '{}'\nwhile ! rm '{}' 2>/dev/null; do sleep 0.01; done\n",
            started.display(),
            go.display()
        );
        let script = std::fs::read_to_string(&bin).unwrap();
        std::fs::write(&bin, script.replacen("#!/bin/sh\n", &wait, 1)).unwrap();
        // Once without waiting, for the ETXTBSY. It is too recent for the probe cache.
        std::fs::write(&go, "").unwrap();
        probe_retry(&bin).await.unwrap();
        std::fs::remove_file(&started).unwrap();

        let _clock = crate::testutil::clock_by_hand();
        let search = f.search();
        // Without sources: a download would be an error.
        let play = f
            .core
            .java_for_game_with(LoaderKind::Vanilla, "1.21.1", 21, None, &search, &[]);
        let disk = async {
            loop {
                while std::fs::remove_file(&started).is_err() {
                    std::thread::sleep(Duration::from_millis(2));
                    tokio::task::yield_now().await;
                }
                let _ = std::fs::remove_file(&go);
                tokio::time::advance(Duration::from_secs(11)).await;
                std::fs::write(&go, "").unwrap();
            }
        };
        let java = tokio::select! {
            java = play => java,
            () = disk => unreachable!(),
        };
        assert_eq!(java.unwrap().path, bin);
    }

    /// An Apple Silicon Mac that got everything from an Intel one (Migration Assistant, Time
    /// Machine), without Rosetta: same path, sizes, dates and permissions, and the Java that was
    /// downloaded there does not run here. Play downloads the one that does. Here «of another
    /// processor» is a script whose interpreter is not on this computer.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_java_brought_from_a_computer_with_another_processor_is_replaced() {
        let server = MockServer::start().await;
        mount_java_21(&server, Duration::ZERO).await;
        let uri = server.uri();
        let only = [Source::adoptium(&uri)];
        let search = SystemSearch::default();
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("shard");
        let play = async |core: &Core| {
            for _ in 0..20 {
                let java = core
                    .java_for_game_with(LoaderKind::Vanilla, "1.21.1", 21, None, &search, &only)
                    .await;
                if !is_etxtbsy(&java) {
                    return java.unwrap();
                }
            }
            panic!("always ETXTBSY");
        };

        // The old computer: its Java, from months ago, answered once and that is saved.
        let old = core(&data).await;
        let java = play(&old).await.path;
        let processor = dir.path().join("old-processor");
        std::os::unix::fs::symlink("/bin/sh", &processor).unwrap();
        let script = std::fs::read_to_string(&java).unwrap();
        let script = script.replacen("/bin/sh", processor.to_str().unwrap(), 1);
        std::fs::write(&java, script).unwrap();
        let months_ago = std::time::SystemTime::now() - Duration::from_secs(90 * 24 * 3600);
        for file in [&java, &data.join("java/21/release")] {
            let file = std::fs::File::options().write(true).open(file).unwrap();
            file.set_modified(months_ago).unwrap();
        }
        probe_retry(&java).await.unwrap();
        assert_eq!(play(&old).await.path, java);
        let saved = old.paths().java_probe_cache_file();
        let text = std::fs::read_to_string(&saved).unwrap();
        assert!(text.contains("21.0.5"), "{text}");
        drop(old);

        // The new one: the saved answers are of another processor.
        std::fs::remove_file(&processor).unwrap();
        std::fs::write(&saved, text.replace(std::env::consts::ARCH, "another")).unwrap();
        probe(&java).await.unwrap_err();

        let java = play(&core(&data).await).await;
        let runs = probe_retry(&java.path).await;
        assert!(
            runs.is_ok(),
            "Play opens the game with {java:?}, which does not run here: {}",
            runs.unwrap_err()
        );
    }

    /// The same from two processes (the app and the CLI), which do not wait for each other: the
    /// one that ends later keeps the Java that is there, because a game may be starting with it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_java_that_another_process_just_installed_is_kept() {
        for _ in 0..20 {
            let server = MockServer::start().await;
            mount_java_21(&server, Duration::from_millis(400)).await;
            let dir = tempfile::tempdir().unwrap();
            let (app, cli) = (core(dir.path()).await, core(dir.path()).await);
            let (search, uri) = (SystemSearch::default(), server.uri());
            let only = [Source::adoptium(&uri)];
            let mark = dir.path().join("java/21/first");
            let launch = async |core: &Core| {
                let java = core
                    .java_for_game_with(LoaderKind::Fabric, "1.21.1", 21, None, &search, &only)
                    .await;
                let kept = mark.exists();
                if java.is_ok() {
                    std::fs::write(&mark, "").unwrap();
                }
                (java, kept)
            };
            let ((a, a_kept), (b, b_kept)) = tokio::join!(launch(&app), launch(&cli));
            if is_etxtbsy(&a) || is_etxtbsy(&b) {
                continue;
            }
            assert_eq!(a.unwrap(), b.unwrap());
            assert!(a_kept || b_kept, "the second one replaced the first");
            let left = std::fs::read_dir(dir.path().join("java/.tmp")).unwrap();
            assert_eq!(left.count(), 0);
            return;
        }
        panic!("always ETXTBSY");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn instala_desde_un_servidor_simulado() {
        let server = MockServer::start().await;
        let bytes = fake_jre_tar_gz("21.0.5");
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/21/hotspot"))
            .and(query_param("image_type", "jre"))
            .and(query_param("vendor", "eclipse"))
            .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                &format!("{}/files/jre.tar.gz", server.uri()),
                "OpenJDK21U-jre_x64_linux_hotspot_21.0.5_11.tar.gz",
                &bytes,
            )))
            // At least once: the loop below asks again after an ETXTBSY.
            .expect(1..)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/jre.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut events = core.subscribe();
        // A previous install is replaced.
        let old = dir.path().join("java/21");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("viejo.txt"), "x").unwrap();

        // The task id is chosen by the caller: its events carry that id.
        let task = next_task_id();
        let mut install = None;
        for _ in 0..20 {
            match core.install_java_from(&server.uri(), 21, task).await {
                Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                other => {
                    install = Some(other.unwrap());
                    break;
                }
            }
        }
        let install = install.unwrap();
        assert_eq!(install.major, 21);
        assert_eq!(install.source, JavaSource::Managed);
        assert_eq!(install.vendor.as_deref(), Some("Eclipse Adoptium"));
        assert_eq!(install.path, dir.path().join("java/21/bin/java"));
        assert!(!old.join("viejo.txt").exists());
        assert!(dir.path().join("java/21/release").exists());
        // No leftovers in .tmp.
        let rest: Vec<_> = std::fs::read_dir(dir.path().join("java/.tmp"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(rest.is_empty(), "{rest:?}");

        let mut last = None;
        let mut finished = false;
        while let Ok(ev) = events.try_recv() {
            match ev {
                Event::Progress {
                    task_id,
                    owner,
                    stage,
                    done,
                    total,
                    unit,
                } => {
                    assert_eq!(
                        (task_id, stage.as_str(), unit),
                        (task, "java", ProgressUnit::Bytes)
                    );
                    assert_eq!(owner, None, "sin instancia que la pida");
                    last = Some((done, total));
                }
                Event::TaskFinished { task_id, ok, .. } => {
                    assert_eq!(task_id, task);
                    finished = ok;
                }
                _ => {}
            }
        }
        let size = fake_jre_tar_gz("21.0.5").len() as u64;
        assert_eq!(last, Some((size, size)));
        assert!(finished);
    }

    /// From here on this thread, and the ones it starts, cannot make links: the system answers
    /// `EPERM`, as Linux does on an exFAT or FAT disk.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn disk_without_links() {
        const RET: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
        let step = |code: u16, k: u32, jt: u8| libc::sock_filter { code, jt, jf: 0, k };
        // The number of the call is the first field of `seccomp_data`.
        let mut steps = vec![step(
            (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
            0,
            0,
        )];
        let calls = [
            libc::SYS_symlink,
            libc::SYS_symlinkat,
            libc::SYS_link,
            libc::SYS_linkat,
        ];
        for (i, call) in calls.iter().enumerate() {
            let to_refuse = (calls.len() - i) as u8;
            let jump = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
            steps.push(step(jump, *call as u32, to_refuse));
        }
        steps.push(step(RET, libc::SECCOMP_RET_ALLOW, 0));
        steps.push(step(RET, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32, 0));
        let filter = libc::sock_fprog {
            len: steps.len() as u16,
            filter: steps.as_mut_ptr(),
        };
        // SAFETY: `filter` points to `steps`, alive during the call, which copies it.
        let done = unsafe {
            libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
                && libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &filter) == 0
        };
        assert!(done, "{}", std::io::Error::last_os_error());
    }

    /// The data folder on a disk shared with Windows (exFAT): it has no links, and the ones in a
    /// Java package are repeated licences. That Java is installed all the same.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn java_is_installed_on_a_disk_without_links() {
        let test = async {
            let bytes = tar_gz(|b| {
                let script = b"#!/bin/sh\necho '    java.version = 21.0.5' >&2\n";
                let file = tar::EntryType::Regular;
                raw_entry(b, "jdk-jre/bin/java", file, None, 0o755, script);
                let license = "jdk-jre/legal/java.base/LICENSE";
                raw_entry(b, license, file, None, 0o644, b"GPL");
                raw_entry(
                    b,
                    "jdk-jre/legal/java.logging/LICENSE",
                    tar::EntryType::Symlink,
                    Some("../java.base/LICENSE"),
                    0o777,
                    b"",
                );
                let copy = "jdk-jre/legal/COPY";
                raw_entry(b, copy, tar::EntryType::Link, Some(license), 0o644, b"");
            });
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/v3/assets/latest/21/hotspot"))
                .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                    &format!("{}/files/jre.tar.gz", server.uri()),
                    "jre.tar.gz",
                    &bytes,
                )))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/files/jre.tar.gz"))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
                .mount(&server)
                .await;
            let dir = tempfile::tempdir().unwrap();
            let e = std::os::unix::fs::symlink("a", dir.path().join("b")).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EPERM));

            let core = core(dir.path()).await;
            let mut installed = core.install_java_from(&server.uri(), 21, 1).await;
            while is_etxtbsy(&installed) {
                tokio::time::sleep(Duration::from_millis(25)).await;
                installed = core.install_java_from(&server.uri(), 21, 1).await;
            }
            let installed = installed.expect("the Java is installed");
            assert_eq!(installed.major, 21);
            let home = Path::new(&installed.path).ancestors().nth(2).unwrap();
            assert_eq!(std::fs::read(home.join("legal/COPY")).unwrap(), b"GPL");
        };
        std::thread::spawn(move || {
            disk_without_links();
            tokio::runtime::Runtime::new().unwrap().block_on(test);
        })
        .join()
        .unwrap();
    }

    /// Cut while it downloads, the install closes its task; left alone, with its error.
    #[tokio::test]
    async fn a_java_install_closes_its_task_once() {
        use crate::testutil::{closes, drop_at_first_progress, vaciar};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/21/hotspot"))
            .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                &format!("{}/files/jre.tar.gz", server.uri()),
                "jre.tar.gz",
                b"what was published",
            )))
            .mount(&server)
            .await;
        // Another content: the hash does not match, so it is asked again after a wait.
        Mock::given(method("GET"))
            .and(path("/files/jre.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"what is served!!!!"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let uri = server.uri();
        let install = || core.install_java_from(&uri, 21, next_task_id());

        let events = drop_at_first_progress(&core, install()).await;
        assert_eq!(closes(&events), [(false, None)]);

        let mut rx = core.subscribe();
        let error = install().await.unwrap_err().to_string();
        assert_eq!(closes(&vaciar(&mut rx)), [(false, Some(error))]);
    }

    /// With mods the loader has to understand the classes of Java itself: an old Forge does not
    /// start with the Java 25 that a newer game left installed.
    #[cfg(unix)]
    #[tokio::test]
    async fn con_mods_se_instala_la_java_exacta_aunque_haya_una_mayor() {
        let server = MockServer::start().await;
        let bytes = fake_jre_tar_gz("17.0.2");
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/17/hotspot"))
            .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                &format!("{}/files/jre.tar.gz", server.uri()),
                "OpenJDK17U-jre.tar.gz",
                &bytes,
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/jre.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
        let f = Fixture::new().await;
        f.managed(25, "jdk-25-jre", "25.0.1");
        let java = async |loader, api: &str| {
            f.core
                .java_for_game_with(
                    loader,
                    "1.20.1",
                    17,
                    None,
                    &f.search(),
                    &[Source::adoptium(api)],
                )
                .await
                .unwrap()
                .major
        };

        // Vanilla starts fine with a newer one: nothing is downloaded.
        assert_eq!(java(LoaderKind::Vanilla, &server.uri()).await, 25);
        assert!(server.received_requests().await.unwrap().is_empty());

        // If the exact one cannot be downloaded, the newer one is still better than nothing.
        assert_eq!(java(LoaderKind::Forge, "http://127.0.0.1:1").await, 25);

        let mut major = 0;
        for _ in 0..20 {
            // An ETXTBSY of the fake `java` also ends in the newer one: again.
            major = java(LoaderKind::Forge, &server.uri()).await;
            if major == 17 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(major, 17);
        // Installed: the next start does not ask for it again.
        let before = server.received_requests().await.unwrap().len();
        assert_eq!(java(LoaderKind::Fabric, &server.uri()).await, 17);
        assert_eq!(server.received_requests().await.unwrap().len(), before);
    }

    /// The Java that an older Shard downloaded from Adoptium still serves: it is not downloaded
    /// again from the source that is now the first.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_installed_java_is_kept_whoever_it_came_from() {
        let server = MockServer::start().await;
        let f = Fixture::new().await;
        let home = f.data.join("java/21/jdk-21.0.5+11-jre");
        let bin = fake_java(&home, "21.0.5", Some("Eclipse Adoptium"));
        // Waits out an ETXTBSY of the fake `java`: the search would take it for a missing Java.
        probe_retry(&bin).await.unwrap();
        let uri = server.uri();
        for loader in [LoaderKind::Vanilla, LoaderKind::Fabric] {
            let java = f
                .core
                .java_for_game_with(
                    loader,
                    "1.21.1",
                    21,
                    None,
                    &f.search(),
                    &[Source::azul(&uri)],
                )
                .await
                .unwrap();
            assert_eq!(java.path, bin);
            assert_eq!(java.vendor.as_deref(), Some("Eclipse Adoptium"));
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// Without a network a newer Java is used, as before.
    #[cfg(unix)]
    #[tokio::test]
    async fn con_mods_y_sin_red_vale_una_java_mayor() {
        let f = Fixture::new().await;
        let offline = Core::open(crate::Options {
            data_dir: Some(f.data.clone()),
            offline: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let java = async || {
            offline
                .java_for_game_with(LoaderKind::Forge, "1.20.1", 17, None, &f.search(), SOURCES)
                .await
        };
        assert!(matches!(
            java().await,
            Err(Error::JavaRequired { major: 17 })
        ));
        f.managed(21, "jdk-21-jre", "21.0.5");
        let mut found = java().await;
        for _ in 0..20 {
            if found.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
            found = java().await;
        }
        assert_eq!(found.unwrap().major, 21);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sin_jre_prueba_con_jdk() {
        let server = MockServer::start().await;
        let bytes = fake_jre_tar_gz("17.0.2");
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/17/hotspot"))
            .and(query_param("image_type", "jre"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
            // At least once: the loop below asks again after an ETXTBSY.
            .expect(1..)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/17/hotspot"))
            .and(query_param("image_type", "jdk"))
            .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                &format!("{}/files/jdk.tar.gz", server.uri()),
                "jdk.tar.gz",
                &bytes,
            )))
            .expect(1..)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/jdk.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut result = None;
        for _ in 0..20 {
            match core
                .install_java_from(&server.uri(), 17, next_task_id())
                .await
            {
                Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                other => {
                    result = Some(other);
                    break;
                }
            }
        }
        assert_eq!(result.unwrap().unwrap().major, 17);
    }

    #[tokio::test]
    async fn plataforma_sin_java_da_un_error_claro() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let err = core(dir.path())
            .await
            .install_java_from(&server.uri(), 99, next_task_id())
            .await
            .unwrap_err();
        match err {
            Error::InvalidInput(msg) => {
                assert!(msg.contains("Java 99") && msg.contains("404"), "{msg}")
            }
            other => panic!("{other:?}"),
        }
        assert!(!dir.path().join("java/99").exists());
    }

    #[tokio::test]
    async fn checksum_incorrecto_falla_sin_instalar() {
        let server = MockServer::start().await;
        let bytes = b"contenido".to_vec();
        let json = serde_json::json!([{
            "binary": { "package": {
                "link": format!("{}/files/x.tar.gz", server.uri()),
                "name": "x.tar.gz",
                "checksum": hex::encode(Sha256::digest(b"otra cosa")),
                "size": bytes.len(),
            }}
        }]);
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/21/hotspot"))
            .respond_with(ResponseTemplate::new(200).set_body_string(json.to_string()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/x.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let err = core(dir.path())
            .await
            .install_java_from(&server.uri(), 21, next_task_id())
            .await
            .unwrap_err();
        assert!(matches!(err, Error::HashMismatch { .. }), "{err:?}");
        assert!(!dir.path().join("java/21").exists());
        let rest = std::fs::read_dir(dir.path().join("java/.tmp"))
            .unwrap()
            .count();
        assert_eq!(rest, 0);
    }

    #[tokio::test]
    async fn nombre_de_paquete_inseguro() {
        let server = MockServer::start().await;
        let json = asset_json(&format!("{}/f", server.uri()), "../../evil.tar.gz", b"x");
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/21/hotspot"))
            .respond_with(ResponseTemplate::new(200).set_body_string(json))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let err = core(dir.path())
            .await
            .install_java_from(&server.uri(), 21, next_task_id())
            .await
            .unwrap_err();
        assert!(matches!(err, Error::InvalidPath(_)), "{err:?}");
    }

    /// An antivirus or the indexer has a file of the freshly extracted Java open for a moment: the
    /// folder is moved when it lets go, instead of throwing away the whole download.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn the_extracted_java_waits_for_whoever_has_it_open() {
        const LAST: &str = "jdk-fake-jre/release";
        let names: Vec<String> = (0..400)
            .map(|i| format!("jdk-fake-jre/legal/{i}.txt"))
            .collect();
        let mut entries: Vec<(&str, &[u8], u32)> = vec![
            ("jdk-fake-jre/", b"", 0o755),
            ("jdk-fake-jre/bin/java.exe", b"not a program", 0o755),
        ];
        entries.extend(names.iter().map(|n| (n.as_str(), b"x".as_slice(), 0o644)));
        entries.push((LAST, b"x=1\n", 0o644));
        let bytes = zip_bytes(&entries);
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v3/assets/latest/21/hotspot"))
            .respond_with(ResponseTemplate::new(200).set_body_string(asset_json(
                &format!("{}/files/jre.zip", server.uri()),
                "OpenJDK21U-jre_x64_windows_hotspot_21.0.5_11.zip",
                &bytes,
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/files/jre.zip"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let tmp = dir.path().join("java/.tmp");
        // Reads java.exe as soon as it is there, and lets go 300 ms after the last file is written.
        let scanner = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let mut held = None;
            while start.elapsed() < Duration::from_secs(30) {
                let extract = std::fs::read_dir(&tmp).ok().and_then(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.path())
                        .find(|p| p.to_string_lossy().contains("extract-"))
                });
                if let Some(extract) = extract {
                    if held.is_none() {
                        held = File::open(extract.join("jdk-fake-jre/bin/java.exe")).ok();
                    }
                    if held.is_some() && extract.join(LAST).exists() {
                        std::thread::sleep(Duration::from_millis(300));
                        return true;
                    }
                }
                std::thread::yield_now();
            }
            false
        });
        // The java.exe of the test does not run: what matters is that the Java is in its place.
        let result = core
            .install_java_from(&server.uri(), 21, next_task_id())
            .await;
        assert!(scanner.join().unwrap(), "nobody had java.exe open");
        assert!(
            dir.path().join("java/21/release").is_file(),
            "the extracted Java was thrown away: {:?}",
            result.err()
        );
    }

    #[tokio::test]
    async fn sin_conexion_no_instala() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let err = core.install_java(21).await.unwrap_err();
        assert!(matches!(err, Error::Offline { .. }), "{err:?}");
    }

    /// Really installs Java 21 (network). `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore = "downloads ~50 MB"]
    async fn instala_java_21_real() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let install = core.install_java(21).await.unwrap();
        println!("{install:#?}");
        assert_eq!(install.major, 21);
        assert_eq!(install.source, JavaSource::Managed);
        assert!(install.path.starts_with(dir.path().join("java/21")));
        // It finds it afterwards as managed.
        let found = core.find_java(21).await.unwrap().unwrap();
        assert_eq!(found.source, JavaSource::Managed);
        assert_eq!(found.version, install.version);
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, tricky_path};

    proptest! {
        #![proptest_config(config(256))]

        #[test]
        fn versiones_y_salidas_de_java(
            v in prop_oneof!["\\PC{0,20}", "1?\\.?[0-9]{1,12}([._+-][0-9a-z]{0,4}){0,3}"],
            text in "\\PC{0,80}",
        ) {
            let _ = parse_major(&v);
            let _ = parse_probe_output(&text);
            let _ = parse_probe_output(&format!("version \"{v}\"\njava.version={v}"));
        }
    }

    proptest! {
        #![proptest_config(config(64))]

        /// The entries of a downloaded JDK are not written outside the folder.
        #[test]
        fn entradas_del_jdk_dentro(rel in tricky_path()) {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("jdk");
            std::fs::create_dir(&root).unwrap();
            let root = std::fs::canonicalize(&root).unwrap();
            if let Ok(Some(out)) = entry_target(&root, &rel) {
                prop_assert!(out.starts_with(&root));
            }
            for e in std::fs::read_dir(tmp.path()).unwrap().flatten() {
                prop_assert_eq!(e.file_name(), "jdk");
            }
        }
    }
}

#[cfg(test)]
mod props_extraccion;
