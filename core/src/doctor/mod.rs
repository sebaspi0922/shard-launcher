//! Doctor: diagnosis of instances that do not start or close by themselves.
//! `analyze` is a pure function over text (tested without disk); `Core::diagnose`
//! gathers the data and `Core::apply_fix` (in `fixes`) applies the fixes.

mod alternatives;
pub(crate) mod autofix;
pub mod bisect;
mod closing;
mod damaged;
mod ending;
mod fabric_messages;
mod fixes;
pub mod identify;
mod loading;
pub mod metadata;
mod next_step;
mod played;
mod resolve;
mod rules;
mod server;
pub(crate) mod settled;
mod signatures;
pub mod version;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub use autofix::{ActionResult, FixPlan, PlannedAction, UndoInfo};
pub use bisect::{BisectOutcome, BisectReport, BisectStep};
pub use damaged::DamagedConfig;
pub use fixes::FixAction;
pub(crate) use fixes::REGENERABLE_FILES;
pub use identify::{Identification, IdentifiedFile, Origin};
pub use metadata::{JarMeta, ModMeta};
pub use resolve::PlannedChange;
pub(crate) use resolve::{read_jars, read_jars_for};
pub use rules::Evidence;

use crate::instance::LoaderKind;
use crate::launcher::Core;
use crate::logs::latest_log;
use crate::sessions::Ending;
use crate::{Error, Result};

/// How much is read from the end of `latest.log`.
const LOG_TAIL_BYTES: u64 = 400 * 1024;
/// Maximum read from a crash report or an `hs_err`.
const REPORT_MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Java,
    Memory,
    JvmArgs,
    ModConflict,
    MissingDependency,
    CorruptedFile,
    GraphicsDriver,
    Loader,
    Account,
    Network,
    System,
    WorldCorruption,
    Unknown,
}

/// The order of the variants is the presentation order (most serious first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    Warning,
    Info,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Critical => "critical",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnosis {
    /// Unique identifier within the report (for `--fix`).
    pub id: String,
    /// Type of signature; stable, the UI uses it to translate.
    pub kind: String,
    pub category: Category,
    pub severity: Severity,
    pub title: String,
    pub explanation: String,
    /// Porcentaje de confianza (0-100).
    pub confidence: u8,
    pub culprit: Option<String>,
    pub params: BTreeMap<String, String>,
    pub fix: Option<FixAction>,
    /// What to try, in order, if `fix` is not possible.
    #[serde(skip)]
    pub alternatives: Vec<FixAction>,
    /// The line from the crash report or the log that proves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
}

impl Diagnosis {
    pub(crate) fn new(
        kind: &str,
        category: Category,
        severity: Severity,
        confidence: u8,
        title: impl Into<String>,
        explanation: impl Into<String>,
    ) -> Self {
        Self {
            id: kind.to_owned(),
            kind: kind.to_owned(),
            category,
            severity,
            title: title.into(),
            explanation: explanation.into(),
            confidence: confidence.min(100),
            culprit: None,
            params: BTreeMap::new(),
            fix: None,
            alternatives: Vec::new(),
            evidence: None,
        }
    }

    pub(crate) fn culprit(mut self, culprit: impl Into<String>) -> Self {
        self.culprit = Some(culprit.into());
        self
    }

    pub(crate) fn param(mut self, key: &str, value: impl ToString) -> Self {
        self.params.insert(key.to_owned(), value.to_string());
        self
    }

    pub(crate) fn fix(mut self, fix: FixAction) -> Self {
        self.fix = Some(fix);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModFile {
    /// Nombre real en disco (`.jar` o `.jar.disabled`).
    pub file_name: String,
    pub enabled: bool,
}

/// Everything `analyze` needs; it does not touch the disk.
#[derive(Debug, Clone)]
pub struct DoctorInput {
    pub crash_text: Option<String>,
    pub hs_err_text: Option<String>,
    pub log_tail: Option<String>,
    /// How the process ended, if the launcher saw it.
    pub ending: Option<Ending>,
    /// The launcher was asked to close it, and then there is no `ending`.
    pub stop_requested: bool,
    /// The log, before the part in `log_tail` too, says that a player joined a world, and no mark
    /// of a crash comes after.
    pub joined: bool,
    /// The mods, Minecraft and the loader are still the ones that the last game started with.
    pub same_setup: bool,
    pub mods: Vec<ModFile>,
    pub loader: LoaderKind,
    /// Memoria efectiva de la instancia.
    pub memory_mb: u32,
    pub total_memory_mb: Option<u64>,
    /// Effective JVM arguments (the instance's or the global ones).
    pub jvm_args: Vec<String>,
    pub required_java: Option<u32>,
    /// Metadata read from the jars (`None` if they were not read).
    pub jars: Option<Vec<JarMeta>>,
    pub mc: Option<String>,
    pub loader_version: Option<String>,
    /// Files that Modrinth or CurseForge know (according to the cache).
    pub identified: Vec<String>,
    /// Archivos de `resourcepacks/` y `shaderpacks/`.
    pub resource_packs: Vec<String>,
    pub shader_packs: Vec<String>,
    /// Shader elegido (`config/iris.properties` u `optionsshaders.txt`).
    pub shader_pack: Option<String>,
    /// Fixes applied since the last game.
    pub applied: Vec<FixAction>,
    /// Fixes of the last day that did not help: applied before the last game, or not possible.
    pub tried: Vec<FixAction>,
    /// Mods were put in, taken out or renamed since the last game.
    pub mods_changed: bool,
    /// Files of `config/` that cannot be right: empty, full of zeros or JSON that ends too early.
    pub damaged_configs: Vec<DamagedConfig>,
    /// Worlds whose `level.dat` and its copy cannot be read.
    pub damaged_worlds: Vec<String>,
    /// The enabled mods that arrived last, if they are few (see [`next_step`]).
    pub last_added: Vec<String>,
}

impl Default for DoctorInput {
    fn default() -> Self {
        Self {
            crash_text: None,
            hs_err_text: None,
            log_tail: None,
            ending: None,
            stop_requested: false,
            joined: false,
            same_setup: false,
            mods: Vec::new(),
            loader: LoaderKind::Vanilla,
            memory_mb: 4096,
            total_memory_mb: None,
            jvm_args: Vec::new(),
            required_java: None,
            jars: None,
            mc: None,
            loader_version: None,
            identified: Vec::new(),
            resource_packs: Vec::new(),
            shader_packs: Vec::new(),
            shader_pack: None,
            applied: Vec::new(),
            tried: Vec::new(),
            mods_changed: false,
            damaged_configs: Vec::new(),
            damaged_worlds: Vec::new(),
            last_added: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    /// No serious problems or warnings (the `info` ones do not count).
    pub healthy: bool,
    pub diagnoses: Vec<Diagnosis>,
    pub crash_excerpt: Option<String>,
    pub crash_report_path: Option<PathBuf>,
}

/// Analyzes the gathered data. Result sorted by severity and confidence.
pub fn analyze(input: &DoctorInput) -> Vec<Diagnosis> {
    let ctx = signatures::Ctx::new(input);
    let mut found = signatures::run_text(&ctx);
    server::client_code_on_server(input, &mut found);
    rules::mod_compiled_for_newer_java(input, &mut found);
    let played = played::played(input, ctx.crashed);
    if played {
        found.retain(|d| {
            use Category::{Java, JvmArgs, Loader, MissingDependency, ModConflict};
            let starting = [Java, JvmArgs, Loader, MissingDependency, ModConflict];
            d.severity != Severity::Critical || !starting.contains(&d.category)
        });
    }
    rules::opengl_hint(input, &mut found);
    // The log does not change until the next game: what was fixed since then is not repeated.
    let before = found.len();
    found.retain(|d| !settled::finding(d, input));
    let mut settled = ctx.settled.get() || found.len() < before;
    // A class of Forge that this build does not have looks like a broken install, or like OptiFine.
    let lacks_it = |d: &Diagnosis| {
        matches!(
            d.kind.as_str(),
            "loader_install_broken" | "optifine_incompatibility" | "forge_mod_resolution_failed"
        )
    };
    // «The world failed» does not say why: a mod named by the error is a better answer.
    // Nor is an animal of the game to blame if the error is in the code of a mod.
    let vague = |d: &Diagnosis| {
        d.kind == "world_tick_crash_unknown"
            || d.kind == "mixin_crash_unknown"
            || d.kind == "verify_error" && d.culprit.is_none()
            || d.kind == "world_tick_crash_known" && !d.params.contains_key("mod_file")
    };
    let explained = |found: &[Diagnosis]| {
        (found.iter()).any(|d| d.severity == Severity::Critical && !vague(d) && !lacks_it(d))
    };
    if ctx.crashed
        && !settled
        && !explained(&found)
        && let Some(d) = rules::forge_lacks(input)
    {
        found.retain(|f| !vague(f) && !lacks_it(f));
        found.push(d);
    }
    rules::damaged_configs(input, ctx.crashed, &mut found);
    found.extend(rules::damaged_worlds(input));
    if ctx.crashed
        && !settled
        && input.applied.is_empty()
        && !found
            .iter()
            .any(|d| d.severity == Severity::Critical && !vague(d))
        && !signatures::no_graphics_memory(&ctx)
        && !rules::of_the_computer(input)
        && !loading::platform_failed(input)
    {
        // No clear cause: does the error point to a specific mod?
        if let Some(d) = rules::block_id_conflict(input)
            .or_else(|| loading::diagnose(input))
            .or_else(|| rules::missing_library(input))
            .or_else(|| rules::missing_class_of_installed_mod(input))
            .or_else(|| rules::mod_code_crash(input))
        {
            for v in found.iter_mut().filter(|f| vague(f)) {
                v.confidence = v.confidence.min(d.confidence.saturating_sub(10));
            }
            found.push(d);
        }
    }
    signatures::fallback_mod_loading(&ctx, &mut found);
    let closed_badly = ctx.crashed || input.ending.is_some_and(|e| e.is_failure());
    if found.is_empty() && closed_badly && !input.applied.is_empty() {
        settled = true;
    }
    if found.is_empty() && closed_badly && !settled {
        found.push(ending::unexplained(input));
    }
    // Whatever else is wrong, the player saw it freeze.
    if input.ending.is_some_and(|e| e.froze)
        && !settled
        && !found.iter().any(|d| d.kind == "closed_while_frozen")
    {
        found.push(ending::frozen());
    }
    rules::resource_packs(input, &mut found);
    rules::shaders(input, &mut found);
    found.extend(signatures::run_static(input));
    if let (Some(jars), Some(mc)) = (&input.jars, &input.mc) {
        let target = metadata::Target {
            mc,
            loader: input.loader,
            loader_version: input.loader_version.as_deref(),
        };
        let refute = played && input.same_setup;
        let check = metadata::check(jars, &target, &input.identified).into_iter();
        // What the log already explains is not repeated.
        for d in check.filter_map(|d| if refute { played::refuted(d) } else { Some(d) }) {
            let repeated = found.iter().any(|f| {
                same_cause(&f.kind, &d.kind)
                    && (f.culprit.is_none() || f.culprit == d.culprit || d.culprit.is_none())
            });
            if !repeated {
                found.push(d);
            }
        }
    }

    if settled && found.iter().all(|d| d.severity == Severity::Info) {
        found.push(settled::play_again());
    }

    found.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| b.confidence.cmp(&a.confidence))
            .then_with(|| a.kind.cmp(&b.kind))
    });
    alternatives::choose(input, &mut found);
    for d in &mut found {
        rules::attach_evidence(d, input);
    }
    next_step::add(input, &mut found);
    // Unique ids: `kind`, `kind-2`, `kind-3`…
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for d in &mut found {
        let n = seen.entry(d.kind.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            d.id = format!("{}-{}", d.kind, n);
        }
    }
    found
}

/// Are the diagnosis from the log `log` and the one from the metadata `meta` the same
/// cause? The `breaks` that `metadata::check` calls `incompatible_mods`, Fabric rejects
/// with "is incompatible with… yet a conflicting version is present".
fn same_cause(log: &str, meta: &str) -> bool {
    log == meta
        || (meta == "incompatible_mods"
            && [
                "dependency_version_mismatch",
                "forge_dependency_version_mismatch",
                "incompatible_mod_set_fabric",
            ]
            .contains(&log))
}

/// `Description:` line from the crash report or first `Caused by:`; if there is no
/// crash report, the same in the log or the problematic frame from `hs_err`.
pub fn crash_excerpt(input: &DoctorInput) -> Option<String> {
    if !signatures::is_crash(input) {
        return None;
    }
    fn line_with<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
        text.lines().map(str::trim).find(|l| l.starts_with(prefix))
    }
    // The game's server says it like this, and the error is on the next line.
    let server_error = |text: &str| {
        text.lines()
            .skip_while(|l| !l.contains(signatures::SERVER_EXCEPTION))
            .nth(1)
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
    };
    let from_text = |text: &str| {
        line_with(text, "Description:")
            .or_else(|| line_with(text, "Caused by:"))
            .map(str::to_owned)
    };
    input
        .crash_text
        .as_deref()
        .and_then(from_text)
        .or_else(|| {
            let hs = input.hs_err_text.as_deref()?;
            let idx = hs.find("Problematic frame:")?;
            let frame: Vec<_> = hs[idx..]
                .lines()
                .take(2)
                .map(|l| l.trim_start_matches('#').trim())
                .collect();
            Some(frame.join(" "))
        })
        .or_else(|| {
            let log = input.log_tail.as_deref()?;
            server_error(log).or_else(|| from_text(log))
        })
}

/// Forge 1.7.10 to 1.12.2 writes the computer's details in the log of every game with the
/// layout of a crash report. Only its first lines go, from the header to the one that says that it
/// is not an error: what comes after can be a real crash.
fn without_specs(log: String) -> String {
    const HEADER: &str = "---- Minecraft Crash Report ----";
    const NO_ERROR: &str = "This is just a prompt for computer specs to be printed.";
    let mut out = String::with_capacity(log.len());
    let mut rest = log.as_str();
    while let Some(end) = rest.find(NO_ERROR) {
        let (before, after) = rest.split_at(end);
        let start = before.rfind(HEADER).unwrap_or(end);
        out.push_str(&before[..start]);
        rest = &after[NO_ERROR.len()..];
    }
    out.push_str(rest);
    out
}

/// The file with the most recent modification date that satisfies `accept`.
pub(crate) async fn newest_file(
    dir: &Path,
    since: Option<SystemTime>,
    accept: impl Fn(&str) -> bool,
) -> Result<Option<PathBuf>> {
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(dir, e)),
    };
    let mut best: Option<(SystemTime, PathBuf)> = None;
    while let Some(entry) = entries.next_entry().await.map_err(|e| Error::io(dir, e))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !accept(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if since.is_some_and(|s| mtime < s) {
            continue;
        }
        if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
            best = Some((mtime, entry.path()));
        }
    }
    Ok(best.map(|(_, p)| p))
}

/// Reads at most `max` bytes from the start of the file.
async fn read_head(path: &Path, max: u64) -> Result<String> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| Error::io(path, e))?;
    let mut buf = Vec::new();
    file.take(max)
        .read_to_end(&mut buf)
        .await
        .map_err(|e| Error::io(path, e))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Reads the last `max` bytes of the file, without the first line if it was cut off.
pub(crate) async fn read_tail(path: &Path, max: u64) -> Result<String> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| Error::io(path, e))?;
    let len = file.metadata().await.map_err(|e| Error::io(path, e))?.len();
    let start = len.saturating_sub(max);
    file.seek(std::io::SeekFrom::Start(start))
        .await
        .map_err(|e| Error::io(path, e))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)
        .await
        .map_err(|e| Error::io(path, e))?;
    let text = String::from_utf8_lossy(&buf);
    if start > 0
        && let Some(nl) = text.find('\n')
    {
        return Ok(text[nl + 1..].to_owned());
    }
    Ok(text.into_owned())
}

pub(crate) async fn list_mods(dir: &Path) -> Result<Vec<ModFile>> {
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    let mut mods = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(|e| Error::io(dir, e))? {
        // It follows symbolic links, like the content scan: the game loads a linked jar too.
        let archivo = match entry.file_type().await {
            Ok(t) if t.is_symlink() => tokio::fs::metadata(entry.path())
                .await
                .is_ok_and(|m| m.is_file()),
            Ok(t) => t.is_file(),
            Err(_) => false,
        };
        if !archivo {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let lower = file_name.to_lowercase();
        if lower.ends_with(".jar") {
            mods.push(ModFile {
                file_name,
                enabled: true,
            });
        } else if lower.ends_with(".jar.disabled") {
            mods.push(ModFile {
                file_name,
                enabled: false,
            });
        }
    }
    mods.sort_by_key(|m| m.file_name.to_lowercase());
    Ok(mods)
}

/// Was `path` modified after `other`? For a folder: something put in, taken out or renamed.
async fn is_newer(path: &Path, other: &Path) -> bool {
    let modified = async |p: &Path| tokio::fs::metadata(p).await.and_then(|m| m.modified()).ok();
    matches!((modified(path).await, modified(other).await), (Some(a), Some(b)) if a > b)
}

/// Names of what is in a folder (empty if it does not exist).
async fn list_names(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(e)) = entries.next_entry().await {
            out.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    out.sort();
    out
}

/// The settings where Iris, Oculus (Iris for Forge) and OptiFine keep the chosen shader
/// (`shaderPack=`).
pub(crate) const SHADER_SETTINGS: [&str; 3] = [
    "config/iris.properties",
    "config/oculus.properties",
    "optionsshaders.txt",
];

/// The shader of a `shaderPack=` line, without the Java escapes.
pub(crate) fn shader_of_line(line: &str) -> Option<String> {
    let value = line.trim().strip_prefix("shaderPack=")?;
    let mut out = String::new();
    let mut chars = value.trim().chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// The `shaderPack=` line that chooses `name`.
pub(crate) fn shader_line(name: &str) -> String {
    let escaped = name
        .replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('=', "\\=");
    format!("shaderPack={escaped}")
}

/// The shader chosen in Iris, Oculus or OptiFine.
pub(crate) async fn selected_shader(game_dir: &Path) -> Option<String> {
    for file in SHADER_SETTINGS {
        let Ok(text) = tokio::fs::read_to_string(game_dir.join(file)).await else {
            continue;
        };
        if let Some(shader) = text.lines().find_map(shader_of_line) {
            return Some(shader);
        }
    }
    None
}

fn total_memory_mb() -> Option<u64> {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    let mb = sys.total_memory() / (1024 * 1024);
    (mb > 0).then_some(mb)
}

impl Core {
    /// Gathers the instance's crash reports, logs, mods and settings and analyzes them.
    pub async fn diagnose(&self, instance_id: &str) -> Result<DoctorReport> {
        let instance = self.get_instance(instance_id).await?;
        // An interrupted bisection leaves mods disabled: it is undone first.
        match self.restore_pending_bisect(instance_id).await {
            Ok(r) => bisect::warn_restored(instance_id, r),
            Err(e) => tracing::warn!(error = %e, "could not restore the pending bisection"),
        }
        let instance_dir = self.instance_dir(instance_id)?;
        let game_dir = self.instance_game_dir(instance_id)?;
        let settings = self.settings().await;

        // Only what is from the last game session counts, if it is known. The margin is for file
        // systems that round the time (FAT, 2 s): with more, the report of the game before counts
        // for one played right after a fix.
        // A start time past what `SystemTime` holds (Windows) counts as unknown.
        let last = self.last_launch(instance_id).await.ok().flatten();
        let since = last.as_ref().and_then(|r| {
            SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(
                r.started_at.saturating_sub(2).max(0) as u64,
            ))
        });
        let crash_report_path = newest_file(&game_dir.join("crash-reports"), since, |n| {
            n.to_lowercase().ends_with(".txt")
        })
        .await?;
        let crash_text = match &crash_report_path {
            Some(p) => Some(read_head(p, REPORT_MAX_BYTES).await?),
            None => None,
        };
        let hs_err_text = match newest_file(&game_dir, since, |n| {
            n.starts_with("hs_err_pid") && n.ends_with(".log")
        })
        .await?
        {
            Some(p) => Some(read_head(&p, REPORT_MAX_BYTES).await?),
            None => None,
        };
        let mut log_tail = None;
        let mut mods_changed = false;
        let mut joined = false;
        let (ending, stop_requested) =
            (last.as_ref()).map_or((None, false), |r| (r.ending, r.stop_requested));
        if let Some(log) = latest_log(&instance_dir, &game_dir).await {
            log_tail = Some(without_specs(read_tail(&log, LOG_TAIL_BYTES).await?));
            mods_changed = is_newer(&game_dir.join("mods"), &log).await;
            joined = played::closed_well(ending, stop_requested) && played::joined_in(&log).await;
        }

        let mods = list_mods(&game_dir.join("mods")).await?;
        let jars = resolve::read_jars_for(&instance, &game_dir.join("mods"), mods.clone()).await?;
        // No network: only what is already in the identification cache.
        let identified = match self.content().identify_files(instance_id, false).await {
            Ok(ident) => ident
                .files
                .into_iter()
                .filter(|f| {
                    f.origin
                        .as_ref()
                        .is_some_and(|o| o.source == crate::content::Source::Modrinth)
                })
                .map(|f| f.file)
                .collect(),
            Err(e) => {
                tracing::debug!(error = %e, "no identification for the doctor");
                Vec::new()
            }
        };
        let (shader_packs, resource_packs) = (
            list_names(&game_dir.join("shaderpacks")).await,
            list_names(&game_dir.join("resourcepacks")).await,
        );
        let settled::Fixes { applied, tried } = match &last {
            Some(r) => self.doctor_fixes(instance_id, r.started_at).await,
            None => settled::Fixes::default(),
        };
        let same_setup = match &last {
            Some(r) => played::same_setup(r, since, &instance.game, &game_dir.join("mods")).await,
            None => false,
        };
        let input = DoctorInput {
            applied,
            tried,
            mods_changed,
            damaged_configs: damaged::configs(&game_dir).await,
            damaged_worlds: damaged::worlds(&game_dir).await,
            last_added: next_step::last_added_in(&game_dir.join("mods"), &mods).await,
            shader_pack: selected_shader(&game_dir).await,
            shader_packs,
            resource_packs,
            jars: Some(jars),
            mc: Some(instance.game.mc.clone()),
            loader_version: instance.game.loader_version.clone(),
            identified,
            crash_text,
            hs_err_text,
            log_tail,
            ending,
            stop_requested,
            joined,
            same_setup,
            mods,
            loader: instance.game.loader,
            memory_mb: instance.memory_mb(settings.default_memory_mb),
            total_memory_mb: total_memory_mb(),
            jvm_args: instance
                .java
                .jvm_args
                .clone()
                .unwrap_or(settings.default_jvm_args),
            // No network: that of the already installed Minecraft JSON, if it exists.
            required_java: self
                .installed_version_json(&instance.game.mc)
                .await
                .ok()
                .flatten()
                .map(|v| v.java_major()),
        };
        let diagnoses = analyze(&input);
        Ok(DoctorReport {
            healthy: diagnoses.iter().all(|d| d.severity == Severity::Info),
            crash_excerpt: crash_excerpt(&input),
            crash_report_path,
            diagnoses,
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod props;
