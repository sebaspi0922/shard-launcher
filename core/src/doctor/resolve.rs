//! Turns `InstallDependency` and `UpdateMod` into concrete changes: which Modrinth
//! version to install or which one to swap a mod for. Each candidate is downloaded to a
//! cache and its metadata is read (the Modrinth API does not expose `breaks`): it is
//! only valid if it adds no new problems with the rest of the mods. If a candidate
//! clashes with mods that pin its version (`=x.y`), those mods are swapped as a block.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::metadata::{
    JarMeta, ModMeta, Target, check, forge_ignores_toml, is_present, override_dependencies,
    read_jar, read_jar_for_old_forge,
};
use super::{FixAction, ModFile, Severity, list_mods};
use crate::backup::BackupEntry;
use crate::content::{
    Content, ContentKind, ContentVersion, DependencyKind, ReleaseType, Source, UpdateAvailable,
    types::loader_names,
};
use crate::download::{DownloadTask, download_one};
use crate::fsutil::blocking;
use crate::instance::{Instance, LoaderKind};
use crate::{Error, Result};

/// Candidates that are tried per mod.
const MAX_CANDIDATES: usize = 12;
/// Downloaded candidates are deleted after this time.
const CANDIDATE_TTL: Duration = Duration::from_secs(24 * 3600);

/// A change to apply.
#[derive(Debug, Clone, Serialize)]
pub struct PlannedChange {
    /// File in `mods/` that is replaced; `None` if it is a new installation.
    pub replaces: Option<String>,
    pub project_id: String,
    pub version_id: String,
    pub version_number: String,
    pub file: String,
}

impl PlannedChange {
    fn new(replaces: Option<String>, v: &ContentVersion) -> Self {
        Self {
            replaces,
            project_id: v.project_id.clone(),
            version_id: v.id.clone(),
            version_number: v.version_number.clone(),
            file: v
                .primary_file()
                .map(|f| f.filename.clone())
                .unwrap_or_default(),
        }
    }

    pub fn describe(&self) -> String {
        match &self.replaces {
            Some(old) => format!("{old} → {} ({})", self.file, self.version_number),
            None => format!("install {} ({})", self.file, self.version_number),
        }
    }
}

/// Mod ids that do not match the Modrinth slug.
fn slugs_for(mod_id: &str) -> Vec<String> {
    let id = mod_id.to_ascii_lowercase();
    let alias = match id.as_str() {
        "fabric" => Some("fabric-api"),
        "quilted_fabric_api" | "qsl" => Some("qsl"),
        "cloth_config" | "cloth-config2" => Some("cloth-config"),
        "architectury" => Some("architectury-api"),
        "owo" => Some("owo-lib"),
        "yet_another_config_lib_v3" | "yet-another-config-lib" => Some("yacl"),
        "kotlinforforge" => Some("kotlin-for-forge"),
        "yungsapi" => Some("yungs-api"),
        "puzzleslib" => Some("puzzles-lib"),
        "forgeconfigapiport" => Some("forge-config-api-port"),
        "resourcefullib" => Some("resourceful-lib"),
        "geckolib3" => Some("geckolib"),
        _ if id.starts_with("fabric-")
            && (id == "fabric-api-base"
                || id.ends_with("-v0")
                || id.ends_with("-v1")
                || id.ends_with("-v2")
                || id.ends_with("-v3")) =>
        {
            Some("fabric-api")
        }
        _ if id.starts_with("cardinal-components") => Some("cardinal-components-api"),
        _ => None,
    };
    let mut v: Vec<String> = alias.map(str::to_owned).into_iter().collect();
    for s in [id.clone(), id.replace('_', "-")] {
        if !v.contains(&s) {
            v.push(s);
        }
    }
    v
}

/// Releases first (from newest to oldest) and then the rest.
fn ordered(mut versions: Vec<ContentVersion>) -> Vec<ContentVersion> {
    versions.sort_by(|a, b| {
        (a.release != ReleaseType::Release)
            .cmp(&(b.release != ReleaseType::Release))
            .then_with(|| b.date_published.cmp(&a.date_published))
    });
    versions
}

/// The serious problems, as comparable keys: type, affected mod and the other party
/// (dependency or mod it clashes with).
fn critical_keys(jars: &[JarMeta], t: &Target) -> BTreeSet<String> {
    check(jars, t, &[])
        .into_iter()
        .filter(|d| d.severity == Severity::Critical)
        .map(|d| {
            format!(
                "{}|{}|{}",
                d.kind,
                d.params
                    .get("required_by")
                    .or(d.params.get("mod_id"))
                    .or(d.culprit.as_ref())
                    .map_or("", String::as_str),
                d.params
                    .get("dependency")
                    .or(d.params.get("other"))
                    .map_or("", String::as_str)
            )
        })
        .collect()
}

fn jar_mods(j: &JarMeta) -> &[ModMeta] {
    match j {
        JarMeta::Mods { mods, .. } => mods,
        JarMeta::Corrupt { .. } => &[],
    }
}

fn jar_file(j: &JarMeta) -> &str {
    match j {
        JarMeta::Mods { mods, .. } => mods.first().map_or("", |m| m.file.as_str()),
        JarMeta::Corrupt { file, .. } => file,
    }
}

/// Threads at most when reading jars: each can end up with up to `MAX_NESTED_BYTES` of
/// nested jars decompressed, so the memory peak grows with this limit.
const MAX_READ_THREADS: usize = 4;

/// Reads the metadata of all the jars in `mods/`.
pub(crate) async fn read_mods_dir(dir: &Path) -> Result<Vec<JarMeta>> {
    let mods = list_mods(dir).await?;
    read_jars(dir, mods).await
}

/// Reads the metadata of `mods` (already listed) in `dir`, in the same order.
pub(crate) async fn read_jars(dir: &Path, mods: Vec<ModFile>) -> Result<Vec<JarMeta>> {
    let dir = dir.to_path_buf();
    blocking(move || Ok(read_jars_sync(&dir, &mods, read_jar))).await
}

/// Like [`read_jars`], but as the loader of `inst` sees them (see [`reader_for`]).
pub(crate) async fn read_jars_for(
    inst: &Instance,
    dir: &Path,
    mods: Vec<ModFile>,
) -> Result<Vec<JarMeta>> {
    let read = reader_for(inst);
    let fabric = inst.game.loader == LoaderKind::Fabric;
    let dir = dir.to_path_buf();
    blocking(move || {
        let mut jars = read_jars_sync(&dir, &mods, read);
        if fabric && let Some(game_dir) = dir.parent() {
            override_dependencies(&mut jars, game_dir);
        }
        Ok(jars)
    })
    .await
}

type ReadJar = fn(&Path, &str, bool) -> JarMeta;

/// How to read a jar to judge it in the instance `inst`.
fn reader_for(inst: &Instance) -> ReadJar {
    if forge_ignores_toml(&target(inst)) {
        read_jar_for_old_forge
    } else {
        read_jar
    }
}

/// Spreads the jars among a few threads (each thread takes the next one that is
/// missing, because some jars weigh much more than others) and returns the result in
/// the order of `mods`.
fn read_jars_sync(dir: &Path, mods: &[ModFile], read_jar: ReadJar) -> Vec<JarMeta> {
    let read = |m: &ModFile| read_jar(&dir.join(&m.file_name), &m.file_name, m.enabled);
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(MAX_READ_THREADS)
        .min(mods.len());
    if threads <= 1 {
        return mods.iter().map(read).collect();
    }
    let next = AtomicUsize::new(0);
    let parts: Vec<Vec<(usize, JarMeta)>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(m) = mods.get(i) else { break };
                        done.push((i, read(m)));
                    }
                    done
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    let mut all: Vec<(usize, JarMeta)> = parts.into_iter().flatten().collect();
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, j)| j).collect()
}

struct Ctx<'a> {
    inst: &'a Instance,
    loaders: Vec<String>,
}

impl Content {
    fn candidates_dir(&self) -> PathBuf {
        self.core
            .paths()
            .root()
            .join("cache")
            .join("doctor-candidates")
    }

    /// Deletes the candidates downloaded more than [`CANDIDATE_TTL`] ago.
    async fn prune_candidates(&self) {
        let Ok(mut dir) = tokio::fs::read_dir(self.candidates_dir()).await else {
            return;
        };
        while let Ok(Some(e)) = dir.next_entry().await {
            let old = e
                .metadata()
                .await
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .is_some_and(|age| age > CANDIDATE_TTL);
            if old && let Err(err) = tokio::fs::remove_file(e.path()).await {
                tracing::debug!(error = %err, path = %e.path().display(), "could not delete the candidate");
            }
        }
    }

    /// Downloads (or takes from the cache) the file of a version and reads its metadata.
    async fn candidate_meta(&self, ctx: &Ctx<'_>, v: &ContentVersion) -> Result<Option<JarMeta>> {
        let Some(f) = v.primary_file() else {
            return Ok(None);
        };
        let Some(sha1) = f.sha1.clone() else {
            return Ok(None);
        };
        if let Err(motivo) = self.check_origin(v.source, &f.url) {
            tracing::warn!(version = %v.id, "candidate skipped: {motivo}");
            return Ok(None);
        }
        let dest = self.candidates_dir().join(format!("{sha1}.jar"));
        if !tokio::fs::try_exists(&dest).await.unwrap_or(false) {
            download_one(
                self.core.http(),
                &DownloadTask {
                    url: f.url.clone(),
                    dest: dest.clone(),
                    sha1: Some(sha1),
                    size: (f.size > 0).then_some(f.size),
                },
            )
            .await?;
        }
        let name = f.filename.clone();
        let read = reader_for(ctx.inst);
        let fabric = ctx.inst.game.loader == LoaderKind::Fabric;
        let game_dir = self.core.instance_game_dir(&ctx.inst.id)?;
        let meta = blocking(move || {
            let mut meta = read(&dest, &name, true);
            if fabric {
                override_dependencies(std::slice::from_mut(&mut meta), &game_dir);
            }
            Ok(meta)
        })
        .await?;
        Ok(Some(meta))
    }

    async fn versions_of(&self, ctx: &Ctx<'_>, project: &str) -> Result<Vec<ContentVersion>> {
        let v = self
            .modrinth
            .project_versions(project, Some(&ctx.inst.game.mc), &ctx.loaders)
            .await?;
        Ok(ordered(v))
    }

    /// Which changes are needed to apply `fix` (without touching anything).
    pub async fn resolve_content_fix(
        &self,
        instance: &str,
        fix: &FixAction,
    ) -> Result<Vec<PlannedChange>> {
        let inst = self.core.find_instance(instance).await?;
        self.prune_candidates().await;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let mods_dir = game_dir.join("mods");
        let jars = read_jars_for(&inst, &mods_dir, list_mods(&mods_dir).await?).await?;
        let ctx = Ctx {
            inst: &inst,
            loaders: loader_names(inst.game.loader, &inst.game.mc)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };
        match fix {
            FixAction::InstallDependency { mod_id } => {
                self.resolve_install(&ctx, &jars, mod_id).await
            }
            FixAction::UpdateMod { mod_id, file_name } => {
                self.resolve_update(&ctx, &jars, mod_id, file_name.as_deref())
                    .await
            }
            _ => Ok(Vec::new()),
        }
    }

    /// The projects that the mods that need `mod_id` declare as required on Modrinth and that are
    /// not installed.
    async fn declared_dependencies(
        &self,
        ctx: &Ctx<'_>,
        jars: &[JarMeta],
        mod_id: &str,
    ) -> Result<Vec<String>> {
        let ident = self.identify_files(&ctx.inst.id, true).await?;
        let mut out: Vec<String> = Vec::new();
        for jar in jars {
            let needs = |m: &ModMeta| m.enabled && m.depends.iter().any(|d| d.id == mod_id);
            if !jar_mods(jar).iter().any(needs) {
                continue;
            }
            let Some(origin) = ident
                .by_file(jar_file(jar))
                .and_then(|f| f.origin.as_ref())
                .filter(|o| o.source == Source::Modrinth)
            else {
                continue;
            };
            let versions = self.versions_of(ctx, &origin.project_id).await?;
            let Some(v) = versions.iter().find(|v| v.id == origin.version_id) else {
                continue;
            };
            for project in v
                .dependencies
                .iter()
                .filter(|d| d.kind == DependencyKind::Required)
                .filter_map(|d| d.project_id.clone())
            {
                let installed = ident.files.iter().any(|f| {
                    f.enabled && f.origin.as_ref().is_some_and(|o| o.project_id == project)
                });
                if !installed && !out.contains(&project) {
                    out.push(project);
                }
            }
        }
        Ok(out)
    }

    async fn resolve_install(
        &self,
        ctx: &Ctx<'_>,
        jars: &[JarMeta],
        mod_id: &str,
    ) -> Result<Vec<PlannedChange>> {
        let t = target(ctx.inst);
        // What the installed mods of that id require.
        let rules: Vec<_> = jars
            .iter()
            .flat_map(jar_mods)
            .filter(|m| m.enabled)
            .flat_map(|m| m.depends.iter())
            .filter(|r| r.id == mod_id)
            .cloned()
            .collect();
        let mut projects: VecDeque<String> = slugs_for(mod_id).into();
        let mut asked = false;
        loop {
            // No project is called like the mod: the ones that ask for it declare theirs.
            if projects.is_empty() && !asked {
                asked = true;
                projects = self.declared_dependencies(ctx, jars, mod_id).await?.into();
            }
            let Some(slug) = projects.pop_front() else {
                break;
            };
            let versions = match self.versions_of(ctx, &slug).await {
                Ok(v) => v,
                Err(Error::HttpStatus { status: 404, .. }) => continue,
                Err(e) => return Err(e),
            };
            let baseline = critical_keys(jars, &t);
            for v in versions.iter().take(MAX_CANDIDATES) {
                let Some(meta) = self.candidate_meta(ctx, v).await? else {
                    continue;
                };
                let provided: Vec<(String, String)> = jar_mods(&meta)
                    .iter()
                    .flat_map(|m| {
                        std::iter::once((m.id.clone(), m.version.clone()))
                            .chain(m.provides.iter().cloned())
                    })
                    .collect();
                // Without readable metadata it cannot be checked: the first one is accepted.
                if !provided.is_empty() {
                    let Some((_, ver)) = provided.iter().find(|(id, _)| id == mod_id) else {
                        // Este proyecto no es ese mod.
                        break;
                    };
                    if rules.iter().any(|r| r.matches(ver) == Some(false)) {
                        continue;
                    }
                    let mut all = jars.to_vec();
                    all.push(meta);
                    if !critical_keys(&all, &t).is_subset(&baseline) {
                        continue;
                    }
                }
                let damaged = self.damaged_copy(ctx, jars, v).await?;
                return Ok(vec![PlannedChange::new(damaged, v)]);
            }
        }
        Err(Error::InvalidInput(format!(
            "no version of '{mod_id}' for Minecraft {} with {} found on Modrinth",
            ctx.inst.game.mc,
            ctx.inst.game.loader.as_str()
        )))
    }

    /// The file of that project that cannot be opened, if there is one: a good copy replaces it.
    async fn damaged_copy(
        &self,
        ctx: &Ctx<'_>,
        jars: &[JarMeta],
        version: &ContentVersion,
    ) -> Result<Option<String>> {
        let installed = self.list(&ctx.inst.id).await?;
        // One put in by hand is only known by its name.
        let same = |file: &str| {
            let file = file.strip_suffix(".disabled").unwrap_or(file);
            version.primary_file().is_some_and(|f| f.filename == file)
                || installed.iter().any(|c| {
                    c.kind == ContentKind::Mod
                        && c.file == file
                        && c.project_id.as_deref() == Some(version.project_id.as_str())
                })
        };
        let damaged = |active: bool| {
            jars.iter().find_map(|j| match j {
                JarMeta::Corrupt { file, enabled, .. } if *enabled == active && same(file) => {
                    Some(file.clone())
                }
                _ => None,
            })
        };
        Ok(damaged(true).or_else(|| damaged(false)))
    }

    async fn resolve_update(
        &self,
        ctx: &Ctx<'_>,
        jars: &[JarMeta],
        mod_id: &str,
        file_name: Option<&str>,
    ) -> Result<Vec<PlannedChange>> {
        let file = match file_name {
            Some(f) => f.to_owned(),
            None => jars
                .iter()
                .find(|j| {
                    jar_mods(j).iter().any(|m| {
                        m.enabled && (m.id == mod_id || m.provides.iter().any(|(p, _)| p == mod_id))
                    })
                })
                .map(|j| jar_file(j).to_owned())
                .ok_or_else(|| {
                    Error::InvalidInput(format!("there is no mod '{mod_id}' in the instance"))
                })?,
        };
        let others: Vec<JarMeta> = jars
            .iter()
            .filter(|j| jar_file(j) != file)
            .cloned()
            .collect();
        match self.find_replacement(ctx, &others, &file, 1).await? {
            Some(changes) => Ok(changes),
            None => Err(Error::InvalidInput(format!(
                "no version of {file} on Modrinth for Minecraft {} fits the rest of the mods",
                ctx.inst.game.mc
            ))),
        }
    }

    /// Looks for a version for `file` that adds no problems to `others`. If it only clashes
    /// with mods that depend on it, it tries to swap them too (`depth` levels).
    async fn find_replacement(
        &self,
        ctx: &Ctx<'_>,
        others: &[JarMeta],
        file: &str,
        depth: u32,
    ) -> Result<Option<Vec<PlannedChange>>> {
        let ident = self.identify_files(&ctx.inst.id, true).await?;
        let current = ident
            .by_file(file)
            .ok_or_else(|| Error::InvalidInput(format!("{file} is not in the mods folder")))?;
        let origin = match &current.origin {
            Some(o) if o.source == Source::Modrinth => o.clone(),
            _ => {
                return Err(Error::InvalidInput(format!(
                    "{file} was not found on Modrinth: cannot look for another version"
                )));
            }
        };
        let t = target(ctx.inst);
        let baseline = critical_keys(others, &t);
        let versions = self.versions_of(ctx, &origin.project_id).await?;
        let current_sha = current.sha1.clone();
        for v in versions
            .iter()
            .filter(|v| {
                !v.files
                    .iter()
                    .any(|f| f.sha1.as_deref() == Some(current_sha.as_str()))
            })
            .take(MAX_CANDIDATES)
        {
            let Some(meta) = self.candidate_meta(ctx, v).await? else {
                continue;
            };
            let mut all = others.to_vec();
            all.push(meta.clone());
            let now = critical_keys(&all, &t);
            let new: Vec<&String> = now.difference(&baseline).collect();
            let change = PlannedChange::new(Some(file.to_owned()), v);
            if new.is_empty() {
                return Ok(Some(vec![change]));
            }
            if depth == 0 {
                continue;
            }
            // Do only mods that ask for another version of this one fail? They are swapped as a
            // block.
            let ids: Vec<String> = jar_mods(&meta).iter().map(|m| m.id.clone()).collect();
            let dependents: Vec<String> = check(&all, &t, &[])
                .into_iter()
                .filter(|d| d.severity == Severity::Critical)
                .filter(|d| {
                    d.kind == "dependency_version_mismatch"
                        && d.params
                            .get("dependency")
                            .is_some_and(|dep| ids.contains(dep))
                })
                .filter_map(|d| d.params.get("required_by").cloned())
                .collect();
            if dependents.is_empty() || dependents.len() != new.len() {
                continue;
            }
            let mut extra = Vec::new();
            let mut ok = true;
            for dep_id in dependents {
                let Some(dep_file) = all
                    .iter()
                    .find(|j| jar_mods(j).iter().any(|m| m.id == dep_id))
                    .map(|j| jar_file(j).to_owned())
                else {
                    ok = false;
                    break;
                };
                let rest: Vec<JarMeta> = all
                    .iter()
                    .filter(|j| jar_file(j) != dep_file)
                    .cloned()
                    .collect();
                match Box::pin(self.find_replacement(ctx, &rest, &dep_file, depth - 1)).await {
                    Ok(Some(c)) => extra.extend(c),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                let mut changes = vec![change];
                changes.extend(extra);
                return Ok(Some(changes));
            }
        }
        Ok(None)
    }

    /// Resolves and applies `InstallDependency` or `UpdateMod`, with a backup
    /// ("antes del doctor") between resolving and applying: if there is no version to
    /// install or there is no network, it fails without leaving a zip of the instance. If
    /// `backup` already carries one, that one is used; otherwise, the new one stays in
    /// `backup` even if applying fails afterwards, so that the caller can say how to go
    /// back.
    pub async fn apply_content_fix_with_backup(
        &self,
        instance: &str,
        fix: &FixAction,
        backup: &mut Option<BackupEntry>,
    ) -> Result<String> {
        let inst = self.core.find_instance(instance).await?;
        let changes = self.resolve_content_fix(&inst.id, fix).await?;
        if backup.is_none() && !changes.is_empty() {
            *backup = Some(self.backup_before(&inst.id, "antes del doctor").await?);
        }
        self.apply_changes(&inst.id, fix, &changes).await
    }

    async fn apply_changes(
        &self,
        instance: &str,
        fix: &FixAction,
        changes: &[PlannedChange],
    ) -> Result<String> {
        let inst = self.core.find_instance(instance).await?;
        let mod_id = match fix {
            FixAction::InstallDependency { mod_id } | FixAction::UpdateMod { mod_id, .. } => mod_id,
            _ => "",
        };
        let mut done = Vec::new();
        for c in changes {
            let version = self.modrinth.version(&c.version_id).await?;
            match &c.replaces {
                Some(old) => {
                    let (file, enabled) = match old.strip_suffix(".disabled") {
                        Some(f) => (f.to_owned(), false),
                        None => (old.clone(), true),
                    };
                    self.apply_update(
                        &inst.id,
                        &UpdateAvailable {
                            kind: ContentKind::Mod,
                            file,
                            enabled,
                            project_id: c.project_id.clone(),
                            project_name: None,
                            current_version: None,
                            latest: version,
                        },
                    )
                    .await?;
                    if let FixAction::InstallDependency { mod_id } = fix {
                        self.activate_installed(&inst.id, mod_id, c, false).await?;
                    }
                }
                None => {
                    let outcome = self
                        .install(
                            &inst.id,
                            Source::Modrinth,
                            &c.project_id,
                            Some(&c.version_id),
                            None,
                        )
                        .await?;
                    let omitido = outcome.skipped.iter().any(|s| s.project_id == c.project_id);
                    self.activate_installed(&inst.id, mod_id, c, omitido)
                        .await?;
                }
            }
            done.push(c.describe());
        }
        Ok(format!("Done: {}.", done.join("; ")))
    }
}

impl Content {
    /// `install` considers a project installed when it has its `.disabled` file (it skips
    /// it, or registers the identical one that was already disabled), but the diagnosis
    /// only counts active mods: if the project has no active copy, the disabled one of the
    /// requested version is enabled. A disabled one of another version is not touched:
    /// nobody has checked that it fixes anything. It is a rename with no backup of its own:
    /// the fix's already covers it. If the dependency (`mod_id`) is not among the active
    /// mods (it was skipped or installed, it makes no difference), the fix has resolved
    /// nothing and cannot say "Hecho" (Done).
    async fn activate_installed(
        &self,
        instance: &str,
        mod_id: &str,
        change: &PlannedChange,
        omitido: bool,
    ) -> Result<()> {
        let copies: Vec<_> = self
            .list(instance)
            .await?
            .into_iter()
            .filter(|f| {
                f.kind == ContentKind::Mod
                    && f.source == Source::Modrinth.as_str()
                    && f.project_id.as_deref() == Some(change.project_id.as_str())
            })
            .collect();
        if copies.iter().any(|f| f.enabled) {
            // Two dependencies of the same project (e.g. two Fabric API modules): the first
            // installs and the second is skipped, but it is already covered. It is always checked,
            // also after installing a new file: another active copy (e.g. loose and for another
            // Minecraft version) can take its place.
            // An old Forge has the ids in the classes, which are not read: there it is enough that
            // the version that was chosen is the one enabled.
            let inst = self.core.find_instance(instance).await?;
            let chosen = Some(change.version_id.as_str());
            if forge_ignores_toml(&target(&inst))
                && copies
                    .iter()
                    .any(|f| f.enabled && f.version_id.as_deref() == chosen)
                || self.dependency_is_active(instance, mod_id).await?
            {
                return Ok(());
            }
            return Err(Error::InvalidInput(if omitido {
                format!(
                    "'{}' is enabled but does not provide '{mod_id}' (is it for another Minecraft version?): update it or disable it",
                    change.file
                )
            } else {
                format!(
                    "'{}' was installed, but '{mod_id}' still does not load: another enabled copy is for another Minecraft version and takes priority, or this version does not provide it; disable or update that copy",
                    change.file
                )
            }));
        }
        let Some(off) = copies
            .iter()
            .find(|f| f.version_id.as_deref() == Some(change.version_id.as_str()))
        else {
            return match (omitido, copies.is_empty()) {
                (false, _) => Ok(()),
                (true, true) => Err(Error::InvalidInput(format!(
                    "'{}' was skipped on install and there is no copy to enable",
                    change.file
                ))),
                (true, false) => Err(Error::InvalidInput(format!(
                    "another version of '{}' is disabled: enable or update it",
                    change.file
                ))),
            };
        };
        self.set_enabled(instance, &format!("mod/{}", off.file), true)
            .await?;
        Ok(())
    }

    /// Is any active mod `mod_id` or does it provide it, counting the mods as the diagnosis
    /// does (`metadata::is_present`)?
    async fn dependency_is_active(&self, instance: &str, mod_id: &str) -> Result<bool> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(instance)?;
        let mods_dir = game_dir.join("mods");
        let jars = read_jars_for(&inst, &mods_dir, list_mods(&mods_dir).await?).await?;
        Ok(is_present(&jars, &target(&inst), mod_id))
    }
}

fn target(inst: &Instance) -> Target<'_> {
    Target {
        mc: &inst.game.mc,
        loader: inst.game.loader,
        loader_version: inst.game.loader_version.as_deref(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::json;

    use super::*;
    use crate::doctor::metadata::{read_archive, tests::fabric_jar};
    use crate::instance::LoaderKind;

    fn for_mc(file: &str, id: &str, mc: &str) -> JarMeta {
        let meta = json!({"id": id, "version": "1.0", "depends": {"minecraft": mc}});
        read_archive(Cursor::new(fabric_jar(meta)), file, true)
    }

    /// B is already broken for this Minecraft version: a candidate of A that is equally
    /// broken does add a new problem.
    #[test]
    fn el_mismo_problema_en_otro_mod_cuenta_como_nuevo() {
        let t = Target {
            mc: "26.3",
            loader: LoaderKind::Fabric,
            loader_version: Some("0.20.1"),
        };
        let b = for_mc("b.jar", "b", "26.1");
        let baseline = critical_keys(std::slice::from_ref(&b), &t);
        let with_a = critical_keys(&[b, for_mc("a.jar", "a", "26.1")], &t);
        assert!(!with_a.is_subset(&baseline));
    }

    /// With many jars (and one broken, one disabled) the result is that of reading them one
    /// by one: same order, same metadata.
    #[tokio::test]
    async fn leer_muchos_jars_da_lo_mismo_que_leerlos_uno_a_uno() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..37 {
            let meta = json!({"id": format!("mod{i:02}"), "version": "1.0"});
            std::fs::write(dir.path().join(format!("mod{i:02}.jar")), fabric_jar(meta)).unwrap();
        }
        std::fs::write(dir.path().join("roto.jar"), b"no es un zip").unwrap();
        let meta = json!({"id": "apagado", "version": "2.0"});
        std::fs::write(dir.path().join("apagado.jar.disabled"), fabric_jar(meta)).unwrap();

        let esperado: Vec<JarMeta> = list_mods(dir.path())
            .await
            .unwrap()
            .iter()
            .map(|m| read_jar(&dir.path().join(&m.file_name), &m.file_name, m.enabled))
            .collect();
        let leido = read_mods_dir(dir.path()).await.unwrap();
        assert_eq!(leido.len(), 39);
        assert_eq!(leido, esperado);
        let archivos: Vec<&str> = leido.iter().map(jar_file).collect();
        assert_eq!(archivos[0], "apagado.jar.disabled");
        assert_eq!(archivos[38], "roto.jar");
        assert!(matches!(leido[38], JarMeta::Corrupt { .. }));
    }

    #[tokio::test]
    async fn leer_una_carpeta_sin_jars_o_inexistente_da_lista_vacia() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_mods_dir(dir.path()).await.unwrap().is_empty());
        assert!(
            read_mods_dir(&dir.path().join("no-existe"))
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod props;
