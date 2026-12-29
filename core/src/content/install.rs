//! Install, update and identify content with dependencies.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use serde::Serialize;

use super::dependencia_puesta::{copia_puesta, replaced_by};
use super::manage::{
    InstalledContent, content_path, disabled_paths, disk_path, existing_off, follow_pack_choice,
    follow_shader_options, resolve_one,
};
use super::types::{
    ContentKind, ContentVersion, NON_MOD_LOADERS, ProjectHit, ReleaseType, Source, VersionFile,
    is_for_neoforge, loader_names,
};
use super::{
    Content, ContentFile, SOURCE_UNKNOWN, elegir_actualizacion, is_compatible, load_index,
    modrinth, pick_best, update_index,
};
use crate::backup::{BackupEntry, BackupRequest};
use crate::doctor::metadata::{
    JarMeta, ModMeta, Target, check, described_mods, does_not_serve, forge_ignores_toml,
    is_present, only_loaded, own_provides,
};
use crate::doctor::{Diagnosis, ModFile, Severity, list_mods, read_jars, read_jars_for};
use crate::download::{DownloadTask, Verify, download_all, download_one, part_path, sha1_file};
use crate::events::{Event, ProgressUnit, TaskGuard};
use crate::install::next_task_id;
use crate::instance::{Instance, LoaderKind};
use crate::launcher::RestoreCount;
use crate::paths::single_segment;
use crate::{Error, Result};

/// Levels of dependencies that are followed (the root is level 0).
const MAX_DEPTH: u32 = 3;

/// Fabric API in Modrinth.
const FABRIC_API: &str = "P7dR8mSH";

#[derive(Debug, Clone, Serialize)]
pub struct InstalledItem {
    pub kind: ContentKind,
    pub project_id: String,
    pub project_name: String,
    pub version_id: String,
    pub version_number: String,
    /// Name in `content.json` (for datapacks, `<mundo>/<archivo>`).
    pub file: String,
    /// It was installed because it is a dependency of another.
    pub dependency: bool,
    /// It was already on disk, identical: it was only recorded.
    pub already_present: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkippedItem {
    pub project_id: String,
    pub project_name: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct InstallOutcome {
    pub instance_id: String,
    /// It was only planned: nothing was downloaded or recorded.
    pub dry_run: bool,
    pub installed: Vec<InstalledItem>,
    pub skipped: Vec<SkippedItem>,
    pub warnings: Vec<String>,
    /// Required dependencies that could not be installed, are disabled or do not fit, and mods that
    /// do not go with another one; `warnings` says why.
    #[serde(skip)]
    pub missing_dependencies: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateAvailable {
    pub kind: ContentKind,
    pub file: String,
    pub enabled: bool,
    pub project_id: String,
    pub project_name: Option<String>,
    pub current_version: Option<String>,
    pub latest: ContentVersion,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdatedContent {
    pub kind: ContentKind,
    /// Nombre nuevo en `content.json`.
    pub file: String,
    pub from_version: Option<String>,
    pub to_version: String,
    /// Required dependencies of the new version that could not be installed, are disabled or do not
    /// fit. The first one of a run also counts the mods that others no longer accept.
    #[serde(skip)]
    pub missing_dependencies: usize,
}

/// Resultado de `Content::apply_updates`.
#[derive(Debug, Clone, Serialize)]
pub struct UpdatesReport {
    pub instance_id: String,
    pub dry_run: bool,
    /// Backup made before changing anything (there is none if there was nothing to do or if it
    /// was a `dry_run`).
    pub backup: Option<BackupEntry>,
    pub updates: Vec<UpdateAvailable>,
    pub applied: Vec<UpdatedContent>,
    /// The required dependencies of the new versions that were missing.
    pub dependencies: Vec<InstalledItem>,
    /// Of installing them: which could not be, are disabled or do not fit, and why. Also which mods
    /// no longer accept what was updated, and the options of a shader that could not follow it.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IdentifiedContent {
    pub kind: ContentKind,
    pub file: String,
    pub project_id: String,
    pub project_name: String,
    pub version_number: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct IdentifyReport {
    pub identified: Vec<IdentifiedContent>,
    /// Files that Modrinth does not know.
    pub unmatched: Vec<String>,
}

struct Work {
    project: Option<String>,
    version: Option<String>,
    /// Of a project that is both a mod and a datapack, the datapack: it is for a world.
    datapack: bool,
    depth: u32,
}

enum DestState {
    Free,
    /// Already exists, identical (`true` if it is as `.disabled`).
    Identical {
        disabled: bool,
    },
}

struct Planned {
    kind: ContentKind,
    project: ProjectHit,
    version: ContentVersion,
    file: VersionFile,
    entry_file: String,
    dest: PathBuf,
    state: DestState,
    dependency: bool,
}

#[derive(Default)]
struct Plan {
    planned: Vec<Planned>,
    seen: HashSet<String>,
    skipped: Vec<SkippedItem>,
    warnings: Vec<String>,
    missing_dependencies: usize,
    /// A dependency could not be installed or is disabled.
    lacks: bool,
    /// The same of Fabric API, on Forge or NeoForge: see `warn_fabric_api`.
    lacks_fabric_api: Option<String>,
    /// Said by other updates of the run: `missing` does not repeat it.
    said: HashSet<String>,
    /// Dependencies that were already there, active: (name, file in `mods/`).
    kept: Vec<(String, String)>,
    /// The file that the update takes away.
    replacing: String,
}

/// The updates that are made in a row.
#[derive(Default)]
struct Run<'a> {
    /// Their files (`mod/a.jar`): an old library may be among them.
    files: &'a [String],
    /// It is a single loader: the first one that asks for a newer build says it for all.
    old_loader_said: AtomicBool,
    /// Warnings of the updates already done: the next ones may need the same dependency.
    said: Mutex<HashSet<String>>,
    /// Dependencies said not to fit: (mod that asks for it, its file).
    unfit_said: Mutex<Vec<(ModMeta, String)>>,
    /// Mods whose update said that a dependency could not be installed or is disabled.
    lack_said: Mutex<Vec<ModMeta>>,
    /// Some mod was installed.
    installed: AtomicBool,
}

/// The update that `install_queue` brings dependencies for.
struct Updating<'a> {
    /// Mods of the new version, which is not in `mods/` yet.
    mods: Vec<ModMeta>,
    /// The file that it replaces.
    file: &'a str,
    run: &'a Run<'a>,
}

impl Plan {
    /// A problem that can be continued past if it is not the requested project.
    fn soft(&mut self, root: bool, msg: String) -> Result<()> {
        if root {
            Err(Error::InvalidInput(msg))
        } else {
            self.lacks = true;
            self.missing(msg);
            Ok(())
        }
    }

    fn missing(&mut self, msg: String) {
        if !self.said.contains(&msg) {
            self.warnings.push(msg);
            self.missing_dependencies += 1;
        }
    }

    /// The game does not load a disabled dependency. It stays off, as the person left it, but
    /// they are told.
    fn disabled_dependency(&mut self, title: &str) -> Result<()> {
        self.soft(
            false,
            format!("'{title}' is required and is disabled: enable it (`shard content enable`)"),
        )
    }
}

/// `planned` in groups to download one after the other: what others need goes before them. If Shard
/// is closed halfway, no mod is left in `mods/` without its dependencies: the game would not open.
fn download_order(planned: &[Planned]) -> Vec<Vec<&Planned>> {
    let needs = |a: &Planned, b: &Planned| {
        a.version.required_dependencies().any(|d| {
            d.project_id.as_ref() == Some(&b.project.id)
                || d.version_id.as_ref() == Some(&b.version.id)
        })
    };
    // What each one needs, also through others.
    let all_needs = |p| {
        let (mut all, mut next) = (vec![p], 0);
        while let Some(&a) = all.get(next) {
            let more = |b: &usize| !all.contains(b) && needs(&planned[a], &planned[*b]);
            let more: Vec<usize> = (0..planned.len()).filter(more).collect();
            all.extend(more);
            next += 1;
        }
        all
    };
    let all_needs: Vec<Vec<usize>> = (0..planned.len()).map(all_needs).collect();
    let mut left: Vec<usize> = (0..planned.len()).collect();
    let mut groups = Vec::new();
    // From the last group to the first: each time, what nothing of the rest needs, except those
    // that it needs back: mods that need each other go together.
    while !left.is_empty() {
        let is_last = |p: &usize| {
            let mut left = left.iter();
            left.all(|o| !all_needs[*o].contains(p) || all_needs[*p].contains(o))
        };
        let (group, rest): (Vec<_>, Vec<_>) = left.iter().copied().partition(is_last);
        groups.push(group.into_iter().map(|p| &planned[p]).collect());
        left = rest;
    }
    groups.reverse();
    groups
}

/// The mods of each jar read (a broken jar gives none).
fn mods_de(jars: Vec<JarMeta>) -> Vec<Vec<ModMeta>> {
    jars.into_iter()
        .map(|j| match j {
            JarMeta::Mods { mods, .. } => mods,
            JarMeta::Corrupt { .. } => Vec::new(),
        })
        .collect()
}

fn target(inst: &Instance) -> Target<'_> {
    Target {
        mc: &inst.game.mc,
        loader: inst.game.loader,
        loader_version: inst.game.loader_version.as_deref(),
    }
}

/// The active jars of `mods/`, or `None` if the folder cannot be read.
async fn active_jars(inst: &Instance, game_dir: &Path) -> Option<Vec<JarMeta>> {
    let dir = game_dir.join("mods");
    let mut listed = list_mods(&dir).await.ok()?;
    listed.retain(|m| m.enabled);
    read_jars_for(inst, &dir, listed).await.ok()
}

/// Does the game have the mod of one of the disabled `files` of `mods/` anyway, from another jar (a
/// copy put by hand)? The one that the update `replacing` takes away does not count.
async fn given_by_another(
    inst: &Instance,
    game_dir: &Path,
    replacing: &str,
    files: Vec<String>,
) -> bool {
    let dir = game_dir.join("mods");
    let off = files
        .into_iter()
        .map(|f| ModFile {
            file_name: format!("{f}.disabled"),
            enabled: false,
        })
        .collect();
    let (Ok(off), Ok(mut on)) = (read_jars(&dir, off).await, list_mods(&dir).await) else {
        return false;
    };
    let ids = mods_de(off).concat();
    if ids.is_empty() {
        return false;
    }
    on.retain(|m| m.enabled && m.file_name != replacing);
    let jars = read_jars_for(inst, &dir, on).await.unwrap_or_default();
    ids.iter().any(|m| is_present(&jars, &target(inst), &m.id))
}

/// With the dependencies already downloaded: removes (from the plan and from disk) those
/// that the user had put by hand in `mods/` with another file name. The mod is recognized by
/// the id its jar declares, and a jar for another loader or Minecraft does not count. If `mods/`
/// cannot be read or the file cannot be deleted, the dependency stays as it was. A copy has to be
/// good for the mods of `updating` too, and not be in the file that it replaces.
async fn quitar_puestas_a_mano(
    inst: &Instance,
    game_dir: &Path,
    updating: &Updating<'_>,
    plan: &mut Plan,
) {
    let nuevas: Vec<(usize, String)> = plan
        .planned
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == ContentKind::Mod && matches!(p.state, DestState::Free))
        .filter_map(|(i, p)| Some((i, p.dest.file_name()?.to_string_lossy().into_owned())))
        .collect();
    if !nuevas.iter().any(|(i, _)| plan.planned[*i].dependency) {
        return;
    }
    let dir = game_dir.join("mods");
    let Ok(listado) = list_mods(&dir).await else {
        return;
    };
    let presentes: Vec<ModFile> = listado
        .into_iter()
        .filter(|m| m.enabled && m.file_name != updating.file)
        .filter(|m| !nuevas.iter().any(|(_, n)| *n == m.file_name))
        .collect();
    let bajadas: Vec<ModFile> = nuevas
        .iter()
        .map(|(_, n)| ModFile {
            file_name: n.clone(),
            enabled: true,
        })
        .collect();
    let (Ok(present_jars), Ok(new_jars)) = (
        read_jars_for(inst, &dir, presentes.clone()).await,
        read_jars(&dir, bajadas.clone()).await,
    ) else {
        return;
    };
    let ids_of = |files: &[ModFile], jars| {
        let mut mods = mods_de(jars);
        if forge_ignores_toml(&target(inst)) {
            for (file, mods) in files.iter().zip(&mut mods).filter(|(_, m)| m.is_empty()) {
                *mods = described_mods(&dir.join(&file.file_name), &file.file_name);
            }
        }
        mods
    };
    let mut presentes = only_loaded(ids_of(&presentes, present_jars).concat(), &target(inst));
    let bajadas = ids_of(&bajadas, new_jars);
    // A jar that stands for the dependency (Quilted Fabric API gives `fabric-api`) is a copy of it.
    let wanted = |id: &String| bajadas.iter().flatten().any(|m| m.id == *id);
    let mut stand_ins = Vec::new();
    for m in presentes
        .iter()
        .filter(|m| m.provides.iter().any(|(id, _)| wanted(id)))
    {
        for (id, version) in own_provides(&dir.join(&m.file), m.format) {
            stand_ins.push(ModMeta {
                id,
                version,
                ..m.clone()
            });
        }
    }
    presentes.extend(stand_ins);
    let todos: Vec<ModMeta> = bajadas
        .iter()
        .flatten()
        .chain(&updating.mods)
        .cloned()
        .collect();

    let mut quitar = Vec::new();
    for ((i, _), mods) in nuevas.iter().zip(&bajadas) {
        if !plan.planned[*i].dependency {
            continue;
        }
        let replaced = || {
            let loaded = only_loaded(mods.clone(), &target(inst));
            let own: Vec<_> = (loaded.iter())
                .flat_map(|m| own_provides(&dir.join(&m.file), m.format))
                .collect();
            let of_another = |m: &&ModMeta| mods.iter().all(|own| own.file != m.file);
            let asking: Vec<_> = todos.iter().filter(of_another).collect();
            replaced_by(mods, &own, &presentes, &asking)
        };
        let Some(copia) = copia_puesta(mods, &presentes, &todos).or_else(replaced) else {
            continue;
        };
        if tokio::fs::remove_file(&plan.planned[*i].dest).await.is_ok() {
            quitar.push((*i, copia.file.clone()));
        }
    }
    // Back to front so that the indices remain valid.
    for (i, copia) in quitar.into_iter().rev() {
        let p = plan.planned.remove(i);
        plan.skipped.push(SkippedItem {
            project_id: p.project.id,
            project_name: Some(p.project.title),
            reason: format!("already in mods/ as {copia}"),
        });
    }
}

/// Says which of the dependencies that were already there are no good: for another loader or another
/// Minecraft, or not the version that a mod of the plan or of `updating` asks for. They stay as
/// they are, and so does the loader, if one of those mods asks for a newer build of it.
async fn warn_unfit(
    inst: &Instance,
    index: &super::ContentIndex,
    game_dir: &Path,
    updating: &Updating<'_>,
    plan: &mut Plan,
) {
    let mut kept = std::mem::take(&mut plan.kept);
    kept.retain(|(_, file)| {
        file != updating.file && !updating.run.files.contains(&format!("mod/{file}"))
    });
    let dir = game_dir.join("mods");
    let target = target(inst);
    let new = (plan.planned.iter())
        .filter(|p| p.kind == ContentKind::Mod)
        .filter(|p| !matches!(p.state, DestState::Identical { disabled: true }))
        .map(|p| ModFile {
            file_name: p.entry_file.clone(),
            enabled: true,
        })
        .collect();
    let Ok(mut asking) = read_jars_for(inst, &dir, new).await else {
        return;
    };
    asking.push(JarMeta::Mods {
        mods: updating.mods.clone(),
        packages: Vec::new(),
    });
    let old_loader = check(&asking, &target, &[])
        .into_iter()
        .find(|d| d.kind == "loader_too_old");
    if let Some(d) = old_loader
        && !updating.run.old_loader_said.swap(true, Relaxed)
    {
        plan.missing(d.explanation);
    }
    if kept.is_empty() {
        return;
    }
    let Some(jars) = active_jars(inst, game_dir).await else {
        return;
    };
    let asking = only_loaded(mods_de(asking).concat(), &target);
    for (title, file) in kept {
        if does_not_serve(&jars, &target, &file, &asking) {
            // Only the files of Modrinth are checked for updates.
            let entry = index.find(ContentKind::Mod.as_str(), &file);
            let how = if entry.is_some_and(|e| e.source == Source::Modrinth.as_str()) {
                "change its version (`shard content updates`)"
            } else {
                "remove it (`shard content remove`) and install the project again"
            };
            plan.missing(format!(
                "'{title}' is required and the installed {file} does not fit: {how}"
            ));
            let mut said = updating.run.unfit_said.lock().unwrap();
            said.extend(asking.iter().map(|m| (m.clone(), file.clone())));
        }
    }
}

/// Fabric API has no version for Forge or NeoForge, and some projects list it as required for all
/// their loaders. With the jars already downloaded: it is missing if one of the plan or of
/// `updating` asks for it, or does not say what it asks for.
async fn warn_fabric_api(
    inst: &Instance,
    game_dir: &Path,
    updating: &Updating<'_>,
    plan: &mut Plan,
) {
    let Some(msg) = plan.lacks_fabric_api.take() else {
        return;
    };
    let files = (plan.planned.iter())
        .map(|p| ModFile {
            file_name: p.entry_file.clone(),
            enabled: true,
        })
        .collect();
    let mut jars = match read_jars_for(inst, &game_dir.join("mods"), files).await {
        Ok(jars) => mods_de(jars),
        Err(_) => vec![Vec::new()],
    };
    if !updating.file.is_empty() {
        jars.push(updating.mods.clone());
    }
    let asks = |mods: Vec<ModMeta>| {
        let mods = only_loaded(mods, &target(inst));
        // `fabric_api`, or one of its modules.
        let named = |m: &ModMeta| m.depends.iter().any(|d| d.id.starts_with("fabric"));
        mods.is_empty() || mods.iter().any(named)
    };
    if jars.into_iter().any(asks) {
        plan.lacks = true;
        plan.missing(msg);
    }
}

/// `refused` once the updates of `run` are `done`. It is counted in the first one: only the sum is
/// shown.
async fn warn_refused<'a>(
    inst: &Instance,
    game_dir: &Path,
    before: Option<Vec<JarMeta>>,
    run: &Run<'_>,
    mut done: impl Iterator<Item = &'a mut UpdatedContent>,
) -> Vec<String> {
    let Some(first) = done.find(|u| u.kind == ContentKind::Mod) else {
        return Vec::new();
    };
    let (warnings, missing) = refused(inst, game_dir, before, run).await;
    first.missing_dependencies += missing;
    warnings
}

/// After what `run` updated or installed: says which mods do not accept another one, by the rules of
/// the Doctor, and how many are not accepted. What was already wrong with the jars `before` is not
/// said.
async fn refused(
    inst: &Instance,
    game_dir: &Path,
    before: Option<Vec<JarMeta>>,
    run: &Run<'_>,
) -> (Vec<String>, usize) {
    let (mut warnings, mut missing) = (Vec::new(), 0);
    let (Some(before), Some(after)) = (before, active_jars(inst, game_dir).await) else {
        return (warnings, missing);
    };
    let target = target(inst);
    // The mod that complains and the one that it complains about.
    let pair = |d: &Diagnosis| {
        let param = |k: &str| d.params.get(k).cloned();
        match d.kind.as_str() {
            "missing_dependency" | "dependency_version_mismatch" => {
                Some((param("required_by")?, param("dependency")?))
            }
            "incompatible_mods" if d.severity == Severity::Critical => {
                Some((d.culprit.clone()?, param("other")?))
            }
            _ => None,
        }
    };
    let old: Vec<_> = (check(&before, &target, &[]).iter())
        .filter_map(pair)
        .collect();
    let found = check(&after, &target, &[]);
    let mods = mods_de(after).concat();
    let gives = |file: &str, id: &str| {
        let mut own = mods.iter().filter(|m| m.file == file);
        own.any(|m| m.id == id || m.provides.iter().any(|(p, _)| p == id))
    };
    // What an update said and then failed does not count: its old mod is still there.
    let is_there =
        |by: &ModMeta| (mods.iter()).any(|m| (&m.id, &m.version) == (&by.id, &by.version));
    let unfit = run.unfit_said.lock().unwrap();
    let unfit: Vec<_> = (unfit.iter()).filter(|(by, _)| is_there(by)).collect();
    let lack = run.lack_said.lock().unwrap();
    let lack: Vec<_> = lack.iter().filter(|by| is_there(by)).collect();
    let mut said = HashSet::new();
    // It is one dependency, however many mods refuse it.
    let mut counted: HashSet<&str> = unfit.iter().map(|(_, file)| file.as_str()).collect();
    for d in &found {
        let Some((by, id)) = pair(d) else { continue };
        // Of a dependency that is missing there is no file.
        let file = ["other_file", "mod_file", "dependency"].map(|k| d.params.get(k));
        let Some(file) = file.into_iter().flatten().next() else {
            continue;
        };
        // Of a dependency that was not there, whoever installs those of the new version says it.
        let unknown = d.kind == "missing_dependency" && !is_present(&before, &target, &id);
        let already = (unfit.iter()).any(|(m, file)| m.id == by && gives(file, &id))
            || d.kind == "missing_dependency" && lack.iter().any(|m| m.id == by);
        if unknown || already || old.contains(&(by.clone(), id)) || !said.insert((by, file)) {
            continue;
        }
        warnings.push(d.explanation.clone());
        missing += usize::from(counted.insert(file));
    }
    (warnings, missing)
}

/// Removes (from the plan and from disk) what another install recorded in `index` while this one
/// was downloading, with another file name: two versions of a mod do not start.
fn drop_installed_meanwhile(
    game_dir: &Path,
    index: &super::ContentIndex,
    source: Source,
    world: Option<&str>,
    plan: &mut Plan,
) {
    let (planned, skipped) = (&mut plan.planned, &mut plan.skipped);
    planned.retain(|p| {
        let other = installed_files(index, source.as_str(), &p.project.id, Some(p.kind), world)
            .any(|e| e.file != p.entry_file && entry_on_disk(game_dir, e));
        let dropped =
            other && matches!(p.state, DestState::Free) && std::fs::remove_file(&p.dest).is_ok();
        if dropped {
            skipped.push(SkippedItem {
                project_id: p.project.id.clone(),
                project_name: Some(p.project.title.clone()),
                reason: "already installed".into(),
            });
        }
        !dropped
    });
}

/// File name suitable to write into a content folder.
pub(super) fn validate_filename(name: &str) -> Result<()> {
    single_segment(name)?;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".jar") || lower.ends_with(".zip") || lower.ends_with(".litemod") {
        Ok(())
    } else {
        Err(Error::InvalidPath(format!(
            "unsupported file type: {name:?}"
        )))
    }
}

/// Where an update ends up on disk, already checked.
struct UpdatePlan {
    new_file: VersionFile,
    old_disk: PathBuf,
    /// Nombre de la entrada nueva en `content.json`.
    new_entry_file: String,
    new_active: PathBuf,
    new_disk: PathBuf,
    /// The file changes name (and the old one must be deleted).
    renamed: bool,
}

/// Does updating this file also install what its new version requires? The game does not load a
/// disabled one, and a resource pack or a shader worked without the mods that its page lists.
fn brings_dependencies(update: &UpdateAvailable) -> bool {
    update.enabled && !matches!(update.kind, ContentKind::ResourcePack | ContentKind::Shader)
}

/// Everything that can be checked about an update without touching anything: that the new
/// version has a supported file, that it is downloaded over https from a server of its
/// source and that its destination is not taken.
async fn check_update(
    content: &Content,
    game_dir: &Path,
    update: &UpdateAvailable,
) -> Result<UpdatePlan> {
    let mut new_file = update
        .latest
        .file_for(update.kind)
        .cloned()
        .ok_or_else(|| {
            Error::InvalidInput(match update.kind {
                ContentKind::Datapack => format!(
                    "cannot update {}: the new version has no datapack (.zip)",
                    update.file
                ),
                _ => "the new version has no files".into(),
            })
        })?;
    if update.latest.source == Source::Horizon {
        // The Horizon registry gives SHA-256 (and signature); the on-disk name of a mod is
        // `<id>.hmod`.
        new_file.filename =
            super::horizon::dest_name(update.kind, &update.project_id, &new_file.filename)?;
        content
            .check_horizon_origin(&new_file.filename, &new_file.url)
            .await?;
    } else {
        validate_filename(&new_file.filename)?;
        // Without a hash there is nothing to check what is downloaded against, and the report has
        // nowhere to warn: it is rejected (Modrinth always gives it).
        if new_file.sha1.is_none() {
            return Err(Error::InvalidInput(format!(
                "cannot update {}: the new version has no hash; could not verify",
                update.file
            )));
        }
        content
            .check_origin(update.latest.source, &new_file.url)
            .map_err(|motivo| {
                Error::InvalidInput(format!("cannot update {}: {motivo}", update.file))
            })?;
    }

    let old_disk = disk_path(game_dir, update.kind, &update.file, update.enabled)?;
    let new_entry_file = renamed_entry(update, &new_file.filename);
    let new_active = content_path(game_dir, update.kind, &new_entry_file)?;
    let new_off = disabled_paths(update.kind, &new_active);
    let new_disk = if update.enabled {
        new_active.clone()
    } else {
        // Disabled in the same form as the old one (its folder already exists).
        new_off
            .iter()
            .find(|p| p.parent() == old_disk.parent())
            .unwrap_or(&new_off[0])
            .clone()
    };
    let renamed = new_disk != old_disk && !only_case_differs(&old_disk, &new_disk);
    // The active or disabled copy that really exists clashes (a folder `<n>.disabled/` is
    // another active datapack, not a copy of `<n>`). Not if it is this same version, alone and
    // where it goes: an update that was cut before deleting the old file, to be finished now.
    let active = tokio::fs::try_exists(&new_active).await.unwrap_or(false);
    let off = existing_off(update.kind, &new_active);
    let cut = renamed
        && active != off.is_some()
        && off.as_ref().unwrap_or(&new_active) == &new_disk
        && match &new_file.sha256 {
            // Horizon: the registry gives no SHA-1.
            Some(sha256) => super::horizon::has_sha256(&new_disk, sha256).await,
            None => matches!(
                check_dest(update.kind, &new_active, new_file.sha1.as_deref()).await,
                Ok(DestState::Identical { .. })
            ),
        };
    if renamed && !cut && (active || off.is_some()) {
        return Err(Error::AlreadyExists(format!(
            "cannot update: {} already exists",
            new_active.display()
        )));
    }
    Ok(UpdatePlan {
        new_file,
        old_disk,
        new_entry_file,
        new_active,
        new_disk,
        renamed,
    })
}

/// Name in `content.json` of the update's file `name`: a datapack stays in its world.
fn renamed_entry(update: &UpdateAvailable, name: &str) -> String {
    match update.file.split_once('/') {
        Some((world, _)) if update.kind == ContentKind::Datapack => format!("{world}/{name}"),
        _ => name.to_owned(),
    }
}

/// Is the new version already in the folder, with only one of the two copies turned on? The person
/// keeps the other one to be able to go back. With both in the same state, it is an update that was
/// cut (see `check_update`).
async fn kept_beside(game_dir: &Path, update: &UpdateAvailable) -> bool {
    let Some(file) = update.latest.file_for(update.kind) else {
        return false;
    };
    let entry_file = renamed_entry(update, &file.filename);
    let Ok(dest) = content_path(game_dir, update.kind, &entry_file) else {
        return false;
    };
    matches!(
        check_dest(update.kind, &dest, file.sha1.as_deref()).await,
        Ok(DestState::Identical { disabled }) if disabled == update.enabled
    )
}

/// Is what `new` finds the file `old`? A disk that does not tell capitals apart (macOS, Windows)
/// says that a name exists when no file is written that way.
fn only_case_differs(old: &Path, new: &Path) -> bool {
    let (Some(dir), Some(name)) = (new.parent(), new.file_name()) else {
        return false;
    };
    old.to_string_lossy().to_lowercase() == new.to_string_lossy().to_lowercase()
        && new.exists()
        && std::fs::read_dir(dir).is_ok_and(|d| !d.flatten().any(|e| e.file_name() == name))
}

/// Is the file to update on or off right now? Fails if it is no longer there.
fn enabled_now(game_dir: &Path, update: &UpdateAvailable) -> Result<bool> {
    for enabled in [update.enabled, !update.enabled] {
        if disk_path(game_dir, update.kind, &update.file, enabled)?.exists() {
            return Ok(enabled);
        }
    }
    Err(Error::InvalidInput(format!(
        "cannot update {}: it is no longer in the instance",
        update.file
    )))
}

/// Is the entry's file on disk, active or `.disabled`?
fn entry_on_disk(game_dir: &Path, entry: &ContentFile) -> bool {
    let Some(kind) = ContentKind::parse(&entry.kind) else {
        return false;
    };
    let Ok(path) = content_path(game_dir, kind, &entry.file) else {
        return false;
    };
    // A disabled datapack may be in `.disabled/` or as `<n>.disabled`.
    path.exists() || existing_off(kind, &path).is_some()
}

/// Entries of the project that count for an install in `world`: a datapack is of its world, and
/// having it in another one does not put it there. Without a world, the datapack of a project that is
/// also a mod (`kind`) does not count: what is installed is the mod.
fn installed_files<'a>(
    index: &'a super::ContentIndex,
    source: &'a str,
    project_id: &'a str,
    kind: Option<ContentKind>,
    world: Option<&'a str>,
) -> impl Iterator<Item = &'a ContentFile> {
    index.files_of(source, project_id).filter(move |e| {
        e.kind != ContentKind::Datapack.as_str()
            || match world {
                Some(w) => e.file.split_once('/').is_some_and(|(at, _)| at == w),
                None => kind != Some(ContentKind::Mod),
            }
    })
}

/// Is the project really installed (a datapack, in `world`)? The `content.json` entry is not
/// enough: its file (active or `.disabled`) must be on disk. An orphan entry (file deleted by
/// hand) is ignored and the installation replaces it.
pub(super) async fn installed_on_disk(
    game_dir: &Path,
    index: &super::ContentIndex,
    source: &str,
    project_id: &str,
    kind: Option<ContentKind>,
    world: Option<&str>,
) -> bool {
    for entry in installed_files(index, source, project_id, kind, world) {
        if entry_on_disk(game_dir, entry) {
            return true;
        }
    }
    false
}

fn is_not_found(e: &Error) -> bool {
    matches!(e, Error::HttpStatus { status: 404, .. })
}

/// A file of the project (a datapack, in `world`) that is active on disk.
fn active_on_disk<'a>(
    game_dir: &Path,
    index: &'a super::ContentIndex,
    source: &'a str,
    project_id: &'a str,
    kind: Option<ContentKind>,
    world: Option<&'a str>,
) -> Option<&'a ContentFile> {
    installed_files(index, source, project_id, kind, world).find(|entry| {
        ContentKind::parse(&entry.kind)
            .and_then(|kind| content_path(game_dir, kind, &entry.file).ok())
            .is_some_and(|path| path.exists())
    })
}

/// Entries (type, file) of the project whose file is not on disk: when installing it they
/// are removed so that two entries of the same project do not remain.
pub(super) async fn orphan_entries(
    game_dir: &Path,
    index: &super::ContentIndex,
    source: &str,
    project_id: &str,
) -> Vec<(String, String)> {
    let mut orphans = Vec::new();
    for entry in index.files_of(source, project_id) {
        if !entry_on_disk(game_dir, entry) {
            orphans.push((entry.kind.clone(), entry.file.clone()));
        }
    }
    orphans
}

async fn check_dest(
    kind: ContentKind,
    dest: &Path,
    expected_sha1: Option<&str>,
) -> Result<DestState> {
    let off = existing_off(kind, dest).map(|p| (p, true));
    for (path, disabled) in std::iter::once((dest.to_path_buf(), false)).chain(off) {
        if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
            continue;
        }
        let identical = match expected_sha1 {
            Some(expected) if path.is_file() => sha1_file(&path)
                .await
                .is_ok_and(|h| h.eq_ignore_ascii_case(expected)),
            _ => false,
        };
        if identical {
            return Ok(DestState::Identical { disabled });
        }
        return Err(Error::AlreadyExists(format!(
            "{} already exists and is a different file; remove or move it first (`shard content remove`)",
            path.display()
        )));
    }
    Ok(DestState::Free)
}

fn entry_for(
    kind: ContentKind,
    project: &ProjectHit,
    version: &ContentVersion,
    file: &VersionFile,
    entry_file: &str,
    enabled: bool,
) -> ContentFile {
    ContentFile {
        kind: kind.as_str().into(),
        file: entry_file.into(),
        enabled,
        source: version.source.as_str().into(),
        project_id: Some(project.id.clone()),
        project_name: Some(project.title.clone()),
        version_id: Some(version.id.clone()),
        version_number: Some(version.version_number.clone()),
        sha1: file.sha1.clone(),
        url: Some(file.url.clone()),
        category: None,
    }
}

fn outcome(instance_id: String, dry_run: bool, plan: Plan) -> InstallOutcome {
    let installed = plan
        .planned
        .iter()
        .map(|p| InstalledItem {
            kind: p.kind,
            project_id: p.project.id.clone(),
            project_name: p.project.title.clone(),
            version_id: p.version.id.clone(),
            version_number: p.version.version_number.clone(),
            file: p.entry_file.clone(),
            dependency: p.dependency,
            already_present: matches!(p.state, DestState::Identical { .. }),
        })
        .collect();
    InstallOutcome {
        instance_id,
        dry_run,
        installed,
        skipped: plan.skipped,
        warnings: plan.warnings,
        missing_dependencies: plan.missing_dependencies,
    }
}

impl Content {
    /// Installs a project and its required dependencies (up to 3 levels).
    ///
    /// It chooses the newest version compatible with the instance's Minecraft and loader
    /// (resource packs, shaders and datapacks are not filtered by loader). With `version` that
    /// version is forced. Datapacks need `world`; of a project that is both a mod and a datapack,
    /// `world` installs the datapack.
    pub async fn install(
        &self,
        instance: &str,
        source: Source,
        project: &str,
        version: Option<&str>,
        world: Option<&str>,
    ) -> Result<InstallOutcome> {
        self.install_many(instance, source, &[project], version, world, false)
            .await
    }

    /// Like `install`, with several projects at once (all or nothing) and the option to only
    /// plan (`dry_run`). A requested project that is already installed is skipped instead of
    /// giving an error, so repeating the command changes nothing. `version` only applies with a
    /// single project.
    pub async fn install_many(
        &self,
        instance: &str,
        source: Source,
        projects: &[&str],
        version: Option<&str>,
        world: Option<&str>,
        dry_run: bool,
    ) -> Result<InstallOutcome> {
        if projects.is_empty() {
            return Err(Error::InvalidInput("give at least one project".into()));
        }
        if version.is_some() && projects.len() > 1 {
            return Err(Error::InvalidInput(
                "--version only works with a single project".into(),
            ));
        }
        let inst = self.core.find_instance(instance).await?;
        if source == Source::Horizon {
            return self
                .install_horizon(&inst, projects, version, world, dry_run)
                .await;
        }
        let queue = projects
            .iter()
            .map(|p| Work {
                project: Some((*p).to_owned()),
                version: version.map(str::to_owned),
                datapack: world.is_some(),
                depth: 0,
            })
            .collect();
        let run = Run::default();
        let updating = Updating {
            mods: Vec::new(),
            file: "",
            run: &run,
        };
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let jars = if dry_run {
            None
        } else {
            active_jars(&inst, &game_dir).await
        };
        let mut done = self
            .install_queue(inst.clone(), source, queue, world, &updating, dry_run)
            .await?;
        if run.installed.load(Relaxed) {
            let (warnings, missing) = refused(&inst, &game_dir, jars, &run).await;
            done.warnings.extend(warnings);
            done.missing_dependencies += missing;
        }
        Ok(done)
    }

    /// `install_many` from its queue: depth 0 is what was requested; the rest, dependencies (of
    /// `updating`, if nothing was requested).
    async fn install_queue(
        &self,
        inst: Instance,
        source: Source,
        mut queue: VecDeque<Work>,
        world: Option<&str>,
        updating: &Updating<'_>,
        dry_run: bool,
    ) -> Result<InstallOutcome> {
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let index_path = self.index_path(&inst.id)?;
        let index = load_index(&index_path).await?;

        let mut plan = Plan {
            said: updating.run.said.lock().unwrap().clone(),
            replacing: updating.file.to_owned(),
            ..Plan::default()
        };
        while let Some(work) = queue.pop_front() {
            self.plan_one(
                &inst, &index, &game_dir, source, world, work, &mut queue, &mut plan,
            )
            .await?;
        }

        // Repeated destinations with different content: two projects that bring the same name.
        let mut dests = HashSet::new();
        for p in &plan.planned {
            if !dests.insert(p.dest.clone()) {
                return Err(Error::InvalidInput(format!(
                    "two projects would install the same file: {}",
                    p.entry_file
                )));
            }
        }

        let task_of = |p: &Planned| DownloadTask {
            url: p.file.url.clone(),
            dest: p.dest.clone(),
            sha1: p.file.sha1.clone(),
            size: (p.file.size > 0).then_some(p.file.size),
        };
        let free = |p: &&Planned| matches!(p.state, DestState::Free);
        for p in &plan.planned {
            if p.file.sha1.is_none() {
                plan.warnings.push(format!(
                    "{}: the API gives no hash; could not verify",
                    p.file.filename
                ));
            }
        }
        if dry_run {
            // Without the jars it is not known whether they ask for it.
            if let Some(msg) = plan.lacks_fabric_api.take() {
                plan.missing(msg);
            }
            return Ok(outcome(inst.id, true, plan));
        }
        let fresh: Vec<(PathBuf, ContentKind, String)> = plan
            .planned
            .iter()
            .filter(free)
            .map(|p| (p.dest.clone(), p.kind, p.entry_file.clone()))
            .collect();

        let task_id = next_task_id();
        let task = TaskGuard::new(&self.core.inner.events, task_id);
        let concurrency = self.core.settings().await.max_concurrent_downloads;
        let total = fresh.len() as u64;
        let mut before = 0;
        let mut result = Ok(0);
        for group in download_order(&plan.planned) {
            let tasks: Vec<_> = group.into_iter().filter(free).map(task_of).collect();
            let count = tasks.len() as u64;
            let events = self.core.inner.events.clone();
            result = download_all(
                self.core.http(),
                tasks,
                concurrency,
                Verify::Size,
                move |done, _| {
                    events.emit(Event::Progress {
                        task_id,
                        owner: None,
                        stage: "content".into(),
                        done: before + done,
                        total,
                        unit: ProgressUnit::Files,
                    });
                },
            )
            .await;
            if result.is_err() {
                break;
            }
            before += count;
        }
        if result.is_ok() {
            // A dependency shared with another install that failed in the meantime: it was not
            // recorded yet, so that one deleted it.
            let gone = plan
                .planned
                .iter()
                .filter(|p| !matches!(p.state, DestState::Identical { disabled: true }))
                .filter(|p| !p.dest.exists())
                .map(task_of)
                .collect();
            result =
                download_all(self.core.http(), gone, concurrency, Verify::Size, |_, _| {}).await;
        }
        if result.is_ok() {
            quitar_puestas_a_mano(&inst, &game_dir, updating, &mut plan).await;
            warn_unfit(&inst, &index, &game_dir, updating, &mut plan).await;
            warn_fabric_api(&inst, &game_dir, updating, &mut plan).await;
        }
        if plan.lacks {
            let mut said = updating.run.lack_said.lock().unwrap();
            said.extend(updating.mods.iter().cloned());
        }
        let recorded = match result {
            Ok(_) => {
                // The orphan entries of those projects (another file name than the new version) are
                // removed; `upsert` only replaces by name.
                let mut orphans = Vec::new();
                for p in &plan.planned {
                    orphans.extend(
                        orphan_entries(&game_dir, &index, source.as_str(), &p.project.id).await,
                    );
                }
                update_index(self, &inst.id, |idx| {
                    for (kind, file) in &orphans {
                        idx.remove(kind, file);
                    }
                    drop_installed_meanwhile(&game_dir, idx, source, world, &mut plan);
                    for p in &plan.planned {
                        // A dependency that was already there from Modrinth stays so: only the files
                        // of Modrinth are checked for updates.
                        if p.dependency
                            && source != Source::Modrinth
                            && matches!(p.state, DestState::Identical { .. })
                            && idx
                                .find(p.kind.as_str(), &p.entry_file)
                                .is_some_and(|e| e.source == Source::Modrinth.as_str())
                        {
                            continue;
                        }
                        let enabled = !matches!(p.state, DestState::Identical { disabled: true });
                        idx.upsert(entry_for(
                            p.kind,
                            &p.project,
                            &p.version,
                            &p.file,
                            &p.entry_file,
                            enabled,
                        ));
                    }
                    Ok(())
                })
                .await
            }
            Err(e) => Err(e),
        };
        if recorded.is_err() {
            // What another install recorded in the meantime (a shared dependency) is its file now.
            // An entry from before is not: its file was missing.
            let recorded = load_index(&index_path).await.unwrap_or_default();
            for (path, kind, file) in fresh {
                let entry = recorded.find(kind.as_str(), &file);
                if entry.is_none() || entry == index.find(kind.as_str(), &file) {
                    let _ = tokio::fs::remove_file(&path).await;
                }
            }
            self.core.forget_recreated(&inst.id).await;
        }
        task.finish(&recorded);
        recorded?;

        if (plan.planned.iter().filter(free)).any(|p| p.kind == ContentKind::Mod) {
            updating.run.installed.store(true, Relaxed);
        }
        Ok(outcome(inst.id, false, plan))
    }

    #[allow(clippy::too_many_arguments)]
    async fn plan_one(
        &self,
        inst: &Instance,
        index: &super::ContentIndex,
        game_dir: &Path,
        source: Source,
        world: Option<&str>,
        work: Work,
        queue: &mut VecDeque<Work>,
        plan: &mut Plan,
    ) -> Result<()> {
        let root = work.depth == 0;
        let found = match (&work.project, &work.version) {
            // Its slug may be a mod's too.
            (Some(p), _) if source == Source::CurseForge && work.datapack => {
                let found = self.curseforge.project_info(p, ContentKind::Datapack);
                found.await.map(|p| (p.hit, None))
            }
            (Some(p), _) => self.project(source, p).await.map(|p| (p, None)),
            (None, Some(v)) => match self.version(source, "", v).await {
                Ok(ver) => self
                    .project(source, &ver.project_id)
                    .await
                    .map(|p| (p, Some(ver))),
                Err(e) => Err(e),
            },
            (None, None) => return Ok(()),
        };
        let (project, pre): (ProjectHit, Option<ContentVersion>) = match found {
            // Withdrawn or private, but the version that needs it still lists it. Any other error
            // (no network, the site is down) does stop everything.
            Err(e) if !root && is_not_found(&e) => {
                let id = work.project.or(work.version).unwrap_or_default();
                if active_on_disk(game_dir, index, source.as_str(), &id, None, world).is_some() {
                    return Ok(());
                }
                let site = source.as_str();
                return plan.soft(
                    false,
                    format!("required dependency {id} is no longer on {site} (HTTP 404)"),
                );
            }
            r => r?,
        };

        if !plan.seen.insert(project.id.clone()) {
            plan.skipped.push(SkippedItem {
                project_id: project.id,
                project_name: Some(project.title),
                reason: "already being installed in this operation".into(),
            });
            return Ok(());
        }
        let (site, asked) = (source.as_str(), project.kind);
        if installed_on_disk(game_dir, index, site, &project.id, asked, world).await {
            let reason = if root {
                "already installed; to change version use the updates"
            } else {
                "already installed"
            };
            if !root {
                match active_on_disk(game_dir, index, site, &project.id, asked, world) {
                    Some(e) if e.kind == ContentKind::Mod.as_str() => {
                        plan.kept.push((project.title.clone(), e.file.clone()));
                    }
                    Some(_) => {}
                    None => {
                        let off = installed_files(index, site, &project.id, asked, world);
                        let off = off.map(|e| e.file.clone()).collect();
                        if !given_by_another(inst, game_dir, &plan.replacing, off).await {
                            plan.disabled_dependency(&project.title)?;
                        }
                    }
                }
            }
            plan.skipped.push(SkippedItem {
                project_id: project.id,
                project_name: Some(project.title),
                reason: reason.into(),
            });
            return Ok(());
        }

        let Some(kind) = project.kind else {
            return plan.soft(
                root,
                format!("'{}' is of a type Shard does not manage", project.title),
            );
        };
        if kind == ContentKind::Modpack {
            return plan.soft(
                root,
                format!(
                    "'{}' is a modpack: install it with \
                     `shard modpack install <file or URL>`, with its .mrpack or zip or the \
                     download URL of that file, not its page",
                    project.title
                ),
            );
        }

        // The version asked for, if any.
        let pinned = match (pre, &work.version) {
            (Some(v), _) => Some(v),
            (None, Some(vid)) => match self.version(source, &project.id, vid).await {
                Err(e) if !root && is_not_found(&e) => None,
                r => Some(r?),
            },
            (None, None) => None,
        };
        // A project can have both a mod and a datapack, in separate versions: the version asked for
        // says which one it is and, without one, whether it is for a world.
        let is_datapack = match &pinned {
            Some(v) if root => {
                modrinth::is_datapack(&v.loaders) && (work.datapack || v.loaders.len() == 1)
            }
            _ => work.datapack && project.datapack,
        };
        let kind = if is_datapack {
            ContentKind::Datapack
        } else {
            kind
        };

        // World of the datapacks.
        let target_world = if kind == ContentKind::Datapack {
            match world {
                None => {
                    return plan.soft(
                        root,
                        format!(
                            "'{}' is a datapack: give the world (--world)",
                            project.title
                        ),
                    );
                }
                Some(w) => {
                    single_segment(w)?;
                    if !game_dir.join("saves").join(w).is_dir() {
                        return plan
                            .soft(root, format!("world '{w}' does not exist in the instance"));
                    }
                    Some(w)
                }
            }
        } else {
            None
        };

        // Loader filter: only mods (and modpacks). To Modrinth, a datapack is one more loader.
        let loader = kind.uses_loader().then_some(inst.game.loader);
        if let Some(l) = loader
            && loader_names(l, &inst.game.mc).is_empty()
        {
            return plan.soft(
                root,
                format!(
                    "the instance uses loader '{}', which does not accept {} mods",
                    l.as_str(),
                    source.as_str()
                ),
            );
        }
        let mc = inst.game.mc.as_str();
        let loaders: Vec<String> = match loader {
            Some(l) => loader_names(l, mc).into_iter().map(str::to_owned).collect(),
            None if kind == ContentKind::Datapack && project.datapack => vec!["datapack".into()],
            None => Vec::new(),
        };

        // The one asked for or the best compatible one.
        let version = match pinned {
            Some(v) => {
                if v.project_id != project.id {
                    return Err(Error::InvalidInput(format!(
                        "version {} does not belong to '{}'",
                        v.id, project.title
                    )));
                }
                if is_compatible(&v, Some(mc), &loaders) {
                    Some(v)
                } else if root {
                    plan.warnings.push(format!(
                        "version {} of '{}' does not declare compatibility with Minecraft {mc}",
                        v.version_number, project.title
                    ));
                    Some(v)
                } else {
                    None
                }
            }
            None => None,
        };
        // A version of a datapack may only have the `.jar` of its mod: another one is looked for,
        // unless it is the one asked for.
        let no_zip =
            |v: &ContentVersion| kind == ContentKind::Datapack && v.file_for(kind).is_none();
        let version = version.filter(|v| root || !no_zip(v));
        let version = match version {
            Some(v) => v,
            None => {
                let mut all = self.versions(source, &project.id, Some(mc), loader).await?;
                all.retain(|v| is_compatible(v, None, &loaders));
                let only_jars = !all.is_empty() && all.iter().all(no_zip);
                all.retain(|v| !no_zip(v));
                match pick_best(all) {
                    Some(v) => v,
                    None if only_jars => {
                        return plan.soft(
                            root,
                            format!(
                                "'{}' has no datapack (.zip) for Minecraft {mc}",
                                project.title
                            ),
                        );
                    }
                    None => {
                        let loader_txt = loader
                            .map(|l| format!(" and {}", l.as_str()))
                            .unwrap_or_default();
                        let msg = format!(
                            "'{}' has no version for Minecraft {mc}{loader_txt}",
                            project.title
                        );
                        if !root
                            && project.id == FABRIC_API
                            && matches!(loader, Some(LoaderKind::Forge | LoaderKind::NeoForge))
                        {
                            plan.lacks_fabric_api = Some(msg);
                            return Ok(());
                        }
                        return plan.soft(root, msg);
                    }
                }
            }
        };

        let Some(file) = version.file_for(kind).cloned() else {
            let what = if no_zip(&version) {
                format!("version {} has no datapack (.zip)", version.version_number)
            } else {
                "has no files".into()
            };
            return plan.soft(root, format!("'{}' {what}", project.title));
        };
        if let Err(e) = validate_filename(&file.filename) {
            return plan.soft(root, format!("'{}': {e}", project.title));
        }
        if let Err(motivo) = self.check_origin(source, &file.url) {
            return plan.soft(
                root,
                format!("'{}': not downloaded, {motivo}", project.title),
            );
        }
        let entry_file = match target_world {
            Some(w) => format!("{w}/{}", file.filename),
            None => file.filename.clone(),
        };
        let dest = content_path(game_dir, kind, &entry_file)?;
        let state = match check_dest(kind, &dest, file.sha1.as_deref()).await {
            // Another build of the dependency, put by hand: it is left as it is.
            Err(Error::AlreadyExists(_)) if !root => {
                if !dest.exists() {
                    if given_by_another(inst, game_dir, &plan.replacing, vec![entry_file]).await {
                        return Ok(());
                    }
                    return plan.disabled_dependency(&project.title);
                }
                if kind == ContentKind::Mod {
                    plan.kept.push((project.title.clone(), entry_file.clone()));
                }
                plan.skipped.push(SkippedItem {
                    project_id: project.id,
                    project_name: Some(project.title),
                    reason: format!("another {entry_file} is already there"),
                });
                return Ok(());
            }
            r => r?,
        };
        if !root
            && matches!(state, DestState::Identical { disabled: true })
            && !given_by_another(inst, game_dir, &plan.replacing, vec![entry_file.clone()]).await
        {
            plan.disabled_dependency(&project.title)?;
        }
        if file.fallback_url {
            plan.warnings.push(format!(
                "{}: the author gives no download URL; using the CDN one, which may fail",
                file.filename
            ));
        }

        // Dependencias obligatorias.
        let deps: Vec<(Option<String>, Option<String>)> = version
            .required_dependencies()
            .map(|d| (d.project_id.clone(), d.version_id.clone()))
            .collect();
        for (dep_project, dep_version) in deps {
            if dep_project.is_none() && dep_version.is_none() {
                continue;
            }
            if work.depth >= MAX_DEPTH {
                if let Some(p) = &dep_project
                    && (plan.seen.contains(p)
                        || installed_on_disk(game_dir, index, source.as_str(), p, None, world)
                            .await)
                {
                    continue;
                }
                plan.soft(
                    false,
                    format!(
                        "dependency of '{}' skipped: exceeds {MAX_DEPTH} levels",
                        project.title
                    ),
                )?;
                continue;
            }
            queue.push_back(Work {
                project: dep_project,
                version: dep_version,
                datapack: kind == ContentKind::Datapack,
                depth: work.depth + 1,
            });
        }

        plan.planned.push(Planned {
            kind,
            project,
            version,
            file,
            entry_file,
            dest,
            state,
            dependency: !root,
        });
        Ok(())
    }

    /// Looks for updates of the instance's Modrinth files (`POST /version_files/update` with each
    /// file's SHA-1) and, in a Horizon instance, of those that come from its registry.
    pub async fn check_updates(&self, instance: &str) -> Result<Vec<UpdateAvailable>> {
        let inst = self.core.find_instance(instance).await?;
        let list = self.list_disk(&inst.id).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let mut updates = Vec::new();
        for u in self.updates_for(&inst, list).await? {
            if !kept_beside(&game_dir, &u).await {
                updates.push(u);
            }
        }
        // Of several copies of a project, only one can take the name of the new version: the one
        // turned on. The others are kept to go back.
        let place = |u: &UpdateAvailable| {
            let file = u.latest.file_for(u.kind)?;
            Some((u.kind, renamed_entry(u, &file.filename)))
        };
        let in_use: Vec<_> = updates.iter().filter(|u| u.enabled).map(place).collect();
        updates.retain(|u| u.enabled || !in_use.contains(&place(u)));
        Ok(updates)
    }

    /// The newest version of each file in the group (nothing if there are no files or loaders:
    /// there is no need to ask).
    async fn latest_de_grupo(
        &self,
        group: &[(InstalledContent, String)],
        loaders: &[String],
        mc: &[String],
    ) -> Result<HashMap<String, ContentVersion>> {
        if group.is_empty() || loaders.is_empty() {
            return Ok(HashMap::new());
        }
        let hashes: Vec<String> = group.iter().map(|(_, h)| h.clone()).collect();
        self.modrinth.latest_by_hashes(&hashes, loaders, mc).await
    }

    pub(super) async fn updates_for(
        &self,
        inst: &Instance,
        items: Vec<InstalledContent>,
    ) -> Result<Vec<UpdateAvailable>> {
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let de_horizon = self.horizon_updates(inst, &items).await?;
        // The search is by hash: the project id is not needed (the files of modpacks imported from
        // Roxy do not have it).
        let archivos: Vec<InstalledContent> = items
            .into_iter()
            .filter(|i| i.source == Source::Modrinth.as_str() && !i.is_dir)
            .collect();
        let hashes = self
            .core
            .sha1_de_contenido(&game_dir, &archivos, false)
            .await?;
        let mut mods: Vec<(InstalledContent, String)> = Vec::new();
        let mut others: Vec<(InstalledContent, String)> = Vec::new();
        for (item, hash) in archivos.into_iter().zip(hashes) {
            match item.kind {
                ContentKind::Mod => mods.push((item, hash)),
                ContentKind::Modpack => {}
                _ => others.push((item, hash)),
            }
        }

        let mc = vec![inst.game.mc.clone()];
        let mut found: Vec<(InstalledContent, String, ContentVersion)> = Vec::new();
        let mod_loaders: Vec<String> = loader_names(inst.game.loader, &inst.game.mc)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let other_loaders: Vec<String> = NON_MOD_LOADERS.iter().map(|s| (*s).to_owned()).collect();
        // On NeoForge 1.20.1 a mod made for it is not replaced by a version only for Forge (see
        // `Content::versions`).
        let native_loaders = vec!["neoforge".to_owned()];
        let mut native = Vec::new();
        if mod_loaders.len() > 1 && mod_loaders.contains(&native_loaders[0]) {
            let hashes: Vec<String> = mods.iter().map(|(_, h)| h.clone()).collect();
            let installed = self.modrinth.versions_by_hashes(&hashes).await?;
            (native, mods) = mods
                .into_iter()
                .partition(|(_, h)| installed.get(h).is_some_and(is_for_neoforge));
        }
        // The groups at once (each is a trip to Modrinth). If all fail, the mods' error is
        // returned, as when they went one after the other.
        let (de_native, de_mods, de_otros) = tokio::join!(
            self.latest_de_grupo(&native, &native_loaders, &mc),
            self.latest_de_grupo(&mods, &mod_loaders, &mc),
            self.latest_de_grupo(&others, &other_loaders, &mc),
        );
        for (group, latest, loaders) in [
            (native, de_native?, &native_loaders),
            (mods, de_mods?, &mod_loaders),
            (others, de_otros?, &other_loaders),
        ] {
            // The version of a datapack may only have the `.jar` of its mod.
            let has_file = |item: &InstalledContent, v: &ContentVersion| {
                item.kind != ContentKind::Datapack || v.file_for(item.kind).is_some()
            };
            // Only if the "latest" is beta or alpha, or does not have the file, is the installed
            // version needed.
            let menos_estables: Vec<String> = group
                .iter()
                .filter(|(item, h)| {
                    latest
                        .get(h)
                        .is_some_and(|v| v.release != ReleaseType::Release || !has_file(item, v))
                })
                .map(|(_, h)| h.clone())
                .collect();
            let instaladas = self.modrinth.versions_by_hashes(&menos_estables).await?;
            for (item, hash) in group {
                let Some(ultima) = latest.get(&hash) else {
                    continue;
                };
                let Some(instalada) = instaladas.get(&hash) else {
                    if has_file(&item, ultima) {
                        found.push((item, hash, ultima.clone()));
                    }
                    continue;
                };
                if ultima.release.rank() < instalada.release.rank() || !has_file(&item, ultima) {
                    let mut todas = self
                        .modrinth
                        .project_versions(&ultima.project_id, Some(&inst.game.mc), loaders)
                        .await?;
                    todas.retain(|v| has_file(&item, v));
                    let fits = is_compatible(instalada, Some(&inst.game.mc), loaders);
                    // Without its file, the newest is the next one that has it.
                    let ultima = if has_file(&item, ultima) {
                        Some(ultima)
                    } else {
                        todas.iter().max_by_key(|v| &v.date_published)
                    };
                    let Some(ultima) = ultima.cloned() else {
                        continue;
                    };
                    if let Some(v) = elegir_actualizacion(instalada, fits, ultima, todas) {
                        found.push((item, hash, v));
                    }
                } else {
                    found.push((item, hash, ultima.clone()));
                }
            }
        }

        let mut out = de_horizon;
        for (item, hash, latest) in found {
            if latest.files.iter().any(|f| {
                f.sha1
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&hash))
            }) {
                continue;
            }
            out.push(UpdateAvailable {
                kind: item.kind,
                file: item.file,
                enabled: item.enabled,
                project_id: item.project_id.unwrap_or_default(),
                project_name: item.project_name,
                current_version: item.version_number,
                latest,
            });
        }
        out.sort_by(|a, b| (a.kind.as_str(), &a.file).cmp(&(b.kind.as_str(), &b.file)));
        Ok(out)
    }

    /// Updates a file; `None` if it is already up to date or is neither from Modrinth nor from
    /// the Horizon registry. The required dependencies that the new version is missing are
    /// installed first, unless the file is disabled, a resource pack or a shader.
    /// It first makes a backup (only if there is something to update) and fails without touching
    /// anything if it cannot, e.g. with the game open. If the update fails and changed nothing,
    /// the backup is deleted.
    pub async fn update(&self, instance: &str, file: &str) -> Result<Option<UpdatedContent>> {
        let inst = self.core.find_instance(instance).await?;
        let before = self.list_disk(&inst.id).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let jars = active_jars(&inst, &game_dir).await;
        let mut backup = None;
        let run = Run::default();
        let mut done = self.update_in(&inst.id, file, &run, &mut backup).await;
        if let Ok(Some(u)) = &mut done {
            warn_refused(&inst, &game_dir, jars, &run, [u].into_iter()).await;
        }
        if let (Err(_), Some(made)) = (&done, backup) {
            self.drop_unused_backup(&inst.id, &before, &made).await;
        }
        done
    }

    /// After an update that failed: if the content is still as in `before`, deletes the backup it
    /// `made`. It is a manual one, so nothing prunes those that pressing Update again would leave.
    /// One that the person has pinned or renamed since then is theirs.
    async fn drop_unused_backup(
        &self,
        instance_id: &str,
        before: &[InstalledContent],
        made: &BackupEntry,
    ) {
        let now = self.list_disk(instance_id).await;
        let backups = self.core.list_backups(instance_id).await;
        if now.is_ok_and(|now| now == before)
            && backups.is_ok_and(|b| b.contains(made))
            && let Err(e) = self.core.delete_backup(instance_id, &made.id).await
        {
            tracing::warn!(backup = %made.id, error = %e, "could not delete an unused backup");
        }
    }

    /// Like `update`, for several calls in a row with a single backup: the first one that has
    /// something to update creates it and the others reuse `backup`. `files` are all those of the
    /// run (`mod/a.jar`): a library that is about to be updated is not said to be too old.
    pub async fn update_with_backup(
        &self,
        instance: &str,
        file: &str,
        files: &[String],
        backup: &mut Option<BackupEntry>,
    ) -> Result<Option<UpdatedContent>> {
        let run = Run {
            files,
            ..Run::default()
        };
        self.update_in(instance, file, &run, backup).await
    }

    async fn update_in(
        &self,
        instance: &str,
        file: &str,
        run: &Run<'_>,
        backup: &mut Option<BackupEntry>,
    ) -> Result<Option<UpdatedContent>> {
        let Some((inst, u)) = self.applicable_update(instance, file).await? else {
            return Ok(None);
        };
        self.apply_with_backup(&inst, &u, run, backup)
            .await
            .map(Some)
    }

    /// The update of a file, if there is one. It fails if it cannot be applied: it is looked at
    /// before the backup, not to leave a zip of the whole instance for nothing.
    async fn applicable_update(
        &self,
        instance: &str,
        file: &str,
    ) -> Result<Option<(Instance, UpdateAvailable)>> {
        let inst = self.core.find_instance(instance).await?;
        let list = self.list_disk(&inst.id).await?;
        let item = resolve_one(&list, file)?.clone();
        let Some(u) = self
            .updates_for(&inst, vec![item])
            .await?
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        check_update(self, &self.core.instance_game_dir(&inst.id)?, &u).await?;
        Ok(Some((inst, u)))
    }

    async fn apply_with_backup(
        &self,
        inst: &Instance,
        u: &UpdateAvailable,
        run: &Run<'_>,
        backup: &mut Option<BackupEntry>,
    ) -> Result<UpdatedContent> {
        self.backup_once_for(&inst.id, u.kind, "antes de actualizar contenido", backup)
            .await?;
        let dependencies = brings_dependencies(u).then_some(run);
        let (done, _) = self.replace_file(inst, u, dependencies).await?;
        Ok(done)
    }

    /// Updates several `files` (`mod/a.jar`), one by one, with a single backup: one that fails does
    /// not stop the others. Like `update`, if nothing changed the backup is deleted.
    /// It fails, without anything updated, if the backup cannot be made: it would fail again, after
    /// copying the whole instance, for each of the other files.
    pub async fn update_files(
        &self,
        instance: &str,
        files: &[String],
    ) -> Result<Vec<Result<Option<UpdatedContent>>>> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let jars = active_jars(&inst, &game_dir).await;
        let before = self.list_disk(instance).await;
        let mut backup = None;
        let mut results = Vec::with_capacity(files.len());
        let run = Run {
            files,
            ..Run::default()
        };
        for file in files {
            let done = match self.applicable_update(instance, file).await {
                Ok(Some((inst, u))) => {
                    let said = run.old_loader_said.load(Relaxed);
                    let applied = self.apply_with_backup(&inst, &u, &run, &mut backup).await;
                    if applied.is_err() {
                        // What it said is lost with it.
                        run.old_loader_said.store(said, Relaxed);
                    }
                    match applied {
                        // It was the backup that failed.
                        Err(e) if backup.is_none() => return Err(e),
                        applied => applied.map(Some),
                    }
                }
                none => none.map(|_| None),
            };
            results.push(done);
        }
        let done = results.iter_mut().filter_map(|r| r.as_mut().ok()?.as_mut());
        warn_refused(&inst, &game_dir, jars, &run, done).await;
        if let (Ok(before), Some(made)) = (before, backup) {
            self.drop_unused_backup(instance, &before, &made).await;
        }
        Ok(results)
    }

    /// Changes an installed file to another version of its project, newer or older (`install`
    /// skips a project that is already there), and installs the required dependencies that are
    /// missing, which it returns. Like `update`, it makes a backup first and fails without
    /// touching anything if it cannot, e.g. with the game open.
    pub async fn change_version(
        &self,
        instance: &str,
        file: &str,
        version: &str,
    ) -> Result<(UpdatedContent, Vec<InstalledItem>)> {
        let inst = self.core.find_instance(instance).await?;
        let list = self.list_disk(&inst.id).await?;
        let item = resolve_one(&list, file)?.clone();
        let (Some(source), Some(project_id), false) =
            (Source::parse(&item.source), item.project_id, item.is_dir)
        else {
            return Err(Error::InvalidInput(format!(
                "cannot change the version of {}: its project is not known",
                item.file
            )));
        };
        let latest = self.version(source, &project_id, version).await?;
        if latest.project_id != project_id {
            return Err(Error::InvalidInput(format!(
                "version {version} does not belong to the project of {}",
                item.file
            )));
        }
        let update = UpdateAvailable {
            kind: item.kind,
            file: item.file,
            enabled: item.enabled,
            project_id,
            project_name: item.project_name,
            current_version: item.version_number,
            latest,
        };
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let plan = check_update(self, &game_dir, &update).await?;
        // A project can have both a data pack (.zip) and a mod (.jar): the game only loads jars
        // from `mods/`.
        if update.kind != ContentKind::Mod
            && plan.new_entry_file.to_ascii_lowercase().ends_with(".jar")
        {
            return Err(Error::InvalidInput(format!(
                "cannot change {} to version {version}: it is a mod, not a {}",
                update.file,
                update.kind.as_str()
            )));
        }
        let made = self
            .backup_before(&inst.id, "antes de actualizar contenido")
            .await?;
        let jars = active_jars(&inst, &game_dir).await;
        let run = Run::default();
        let changed = self.replace_file(&inst, &update, Some(&run)).await;
        if changed.is_err() {
            self.drop_unused_backup(&inst.id, &list, &made).await;
        }
        let (mut done, added) = changed?;
        warn_refused(&inst, &game_dir, jars, &run, [&mut done].into_iter()).await;
        Ok((done, added.map_or_else(Vec::new, |a| a.installed)))
    }

    /// Installs the required dependencies of the new version that are missing. `new` is its file,
    /// already downloaded: it says which versions of them it accepts. Those of a Horizon mod are
    /// not installed, only named.
    async fn install_new_dependencies(
        &self,
        inst: &Instance,
        update: &UpdateAvailable,
        new: &Path,
        run: &Run<'_>,
    ) -> Result<Option<InstallOutcome>> {
        if update.latest.source == Source::Horizon {
            let warnings = self.missing_mods_of_update(inst, update).await?;
            return Ok(Some(InstallOutcome {
                instance_id: inst.id.clone(),
                dry_run: false,
                installed: Vec::new(),
                skipped: Vec::new(),
                missing_dependencies: warnings.len(),
                warnings,
            }));
        }
        let deps: VecDeque<Work> = update
            .latest
            .required_dependencies()
            .filter(|d| d.project_id.is_some() || d.version_id.is_some())
            .map(|d| Work {
                project: d.project_id.clone(),
                version: d.version_id.clone(),
                datapack: update.kind == ContentKind::Datapack,
                depth: 1,
            })
            .collect();
        // A mod without them may still ask for a newer loader.
        if deps.is_empty() && update.kind != ContentKind::Mod {
            return Ok(None);
        }
        let world = update.file.split_once('/').map(|(world, _)| world);
        let source = update.latest.source;
        // It is read where it is, for the changes that a pack makes to what its mods ask for.
        let dir = new.parent().unwrap_or(new);
        let file_name = new.file_name().unwrap_or_default().to_string_lossy();
        let new = ModFile {
            file_name: file_name.into_owned(),
            enabled: true,
        };
        let updating = Updating {
            mods: mods_de(read_jars_for(inst, dir, vec![new]).await?).concat(),
            file: &update.file,
            run,
        };
        self.install_queue(inst.clone(), source, deps, world, &updating, false)
            .await
            .map(Some)
    }

    /// Full manual backup before touching the instance's files; fails (without anything
    /// touched) if it cannot, e.g. with the game open.
    pub(crate) async fn backup_before(
        &self,
        instance_id: &str,
        label: &str,
    ) -> Result<BackupEntry> {
        self.core
            .create_backup(
                instance_id,
                BackupRequest {
                    label: Some(label.into()),
                    pinned: false,
                    automatic: false,
                },
            )
            .await
    }

    /// Leaves in `backup` the one from before touching the instance: it makes it if there is
    /// none and, if it is already made (it is reused), it only checks that the game is still
    /// closed, because `create_backup` is what checks that, and that no backup was restored
    /// since. It fails without anything touched.
    async fn backup_once_for(
        &self,
        instance_id: &str,
        kind: ContentKind,
        label: &str,
        backup: &mut Option<BackupEntry>,
    ) -> Result<()> {
        if let Some(made) = backup {
            self.core.ensure_instance_stopped(instance_id).await?;
            let key = (instance_id.to_owned(), made.id.clone());
            let before = {
                let restores = self.core.inner.restores.lock().unwrap();
                restores.at_backup.get(&key).copied()
            };
            return match before {
                Some(before) => self.ensure_not_restored(instance_id, kind, before),
                None => Ok(()),
            };
        }
        let made = self.backup_before(instance_id, label).await?;
        // After it, because it waits for a restore under way: that one comes before the update.
        let before = self.restores(instance_id);
        let key = (instance_id.to_owned(), made.id.clone());
        let mut restores = self.core.inner.restores.lock().unwrap();
        restores.at_backup.insert(key, before);
        *backup = Some(made);
        Ok(())
    }

    /// Like `backup_once_for`, for whoever changes mods.
    pub(crate) async fn backup_once(
        &self,
        instance_id: &str,
        label: &str,
        backup: &mut Option<BackupEntry>,
    ) -> Result<()> {
        self.backup_once_for(instance_id, ContentKind::Mod, label, backup)
            .await
    }

    fn restores(&self, instance_id: &str) -> RestoreCount {
        let restores = self.core.inner.restores.lock().unwrap();
        restores.count.get(instance_id).copied().unwrap_or_default()
    }

    /// Going back to a backup is the last thing the person asked for: what was being updated
    /// does not change it.
    fn ensure_not_restored(
        &self,
        instance_id: &str,
        kind: ContentKind,
        before: RestoreCount,
    ) -> Result<()> {
        let now = self.restores(instance_id);
        let worlds = kind == ContentKind::Datapack && now.worlds != before.worlds;
        if now.files == before.files && !worlds {
            return Ok(());
        }
        Err(Error::InvalidInput(
            "a backup was being restored during the update: the rest was not updated".into(),
        ))
    }

    /// Applies all the instance's updates with a backup first (fails without touching anything
    /// if the backup cannot be made, e.g. with the game open). With `dry_run` it only says what
    /// it would do. Like `update`, it installs the missing dependencies. If an update fails, it stops there: `backup` is left with the previous
    /// backup to go back.
    pub async fn apply_updates(
        &self,
        instance: &str,
        dry_run: bool,
        backup: &mut Option<BackupEntry>,
    ) -> Result<UpdatesReport> {
        let inst = self.core.find_instance(instance).await?;
        let updates = self.check_updates(&inst.id).await?;
        let mut report = UpdatesReport {
            instance_id: inst.id.clone(),
            dry_run,
            backup: None,
            updates,
            applied: Vec::new(),
            dependencies: Vec::new(),
            warnings: Vec::new(),
        };
        if dry_run || report.updates.is_empty() {
            return Ok(report);
        }
        // Before the backup: an update that cannot be applied must not leave a zip of the whole
        // instance or half-done changes.
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        for u in &report.updates {
            check_update(self, &game_dir, u).await?;
        }
        let key = |u: &UpdateAvailable| format!("{}/{}", u.kind.as_str(), u.file);
        let files: Vec<String> = report.updates.iter().map(key).collect();
        *backup = None;
        let run = Run {
            files: &files,
            ..Run::default()
        };
        let jars = active_jars(&inst, &game_dir).await;
        for u in &report.updates {
            // Each time: the one before can take minutes to download, and the game may have opened.
            self.backup_once_for(&inst.id, u.kind, "antes de actualizar contenido", backup)
                .await?;
            let (done, added) = self
                .replace_file(&inst, u, brings_dependencies(u).then_some(&run))
                .await?;
            if let Some(added) = added {
                report.dependencies.extend(added.installed);
                report.warnings.extend(added.warnings);
            }
            report.applied.push(done);
        }
        report.backup = backup.clone();
        let refused = warn_refused(&inst, &game_dir, jars, &run, report.applied.iter_mut()).await;
        report.warnings.extend(refused);
        Ok(report)
    }

    /// Downloads the new version and replaces the file and its entry. It makes no backup:
    /// `pub(crate)` only for whoever already made one (`update_with_backup`, `apply_updates`,
    /// the doctor's fixes).
    pub(crate) async fn apply_update(
        &self,
        instance: &str,
        update: &UpdateAvailable,
    ) -> Result<UpdatedContent> {
        let inst = self.core.find_instance(instance).await?;
        Ok(self.replace_file(&inst, update, None).await?.0)
    }

    /// `apply_update` that can also install, before touching the file, the required dependencies
    /// that the new version is missing: if they cannot be downloaded, the file stays as it was.
    /// `dependencies` is then the run that the update is part of.
    async fn replace_file(
        &self,
        inst: &Instance,
        update: &UpdateAvailable,
        dependencies: Option<&Run<'_>>,
    ) -> Result<(UpdatedContent, Option<InstallOutcome>)> {
        let restores = self.restores(&inst.id);
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let UpdatePlan {
            new_file,
            new_active,
            ..
        } = check_update(self, &game_dir, update).await?;
        // It is downloaded next to the destination and renamed: it is never left half done.
        let tmp = part_path(&new_active);
        let downloaded = if update.latest.source == Source::Horizon {
            // SHA-256, size, signature and manifest from the registry.
            self.horizon_download(&update.project_id, &update.latest.id, &tmp)
                .await
        } else {
            let task = DownloadTask {
                url: new_file.url.clone(),
                dest: tmp.clone(),
                sha1: new_file.sha1.clone(),
                size: (new_file.size > 0).then_some(new_file.size),
            };
            download_one(self.core.http(), &task).await
        };
        // It can take minutes. If a backup was restored meanwhile, that is not undone.
        let downloaded =
            downloaded.and_then(|()| self.ensure_not_restored(&inst.id, update.kind, restores));
        let ready = match (downloaded, dependencies) {
            (Ok(()), Some(run)) => self.install_new_dependencies(inst, update, &tmp, run).await,
            (r, _) => r.map(|()| None),
        };
        let mut added = match ready {
            Ok(added) => added,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                self.core.forget_recreated(&inst.id).await;
                return Err(e);
            }
        };
        let swapped = async {
            // A backup of another update that is being written would miss this file: it lists the
            // old one at the start and copies it later. Not before the download, which would make
            // the backups wait for the network.
            let (_, turn) = self.core.copy_turn(&inst.id).await?;
            self.ensure_not_restored(&inst.id, update.kind, restores)?;
            // The backup and the download take a while: the file may be on or off since then.
            let now = UpdateAvailable {
                enabled: enabled_now(&game_dir, update)?,
                ..update.clone()
            };
            let plan = check_update(self, &game_dir, &now).await?;
            tokio::fs::rename(&tmp, &plan.new_disk)
                .await
                .map_err(|e| Error::io(&plan.new_disk, e))?;
            // With the old file held open by another program (Windows), the game would find both
            // versions and `content.json` would forget one: it is left as it was.
            if plan.renamed
                && let Err(e) = tokio::fs::remove_file(&plan.old_disk).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                let _ = tokio::fs::remove_file(&plan.new_disk).await;
                return Err(Error::io(&plan.old_disk, e));
            }
            // It took the place of the old one, which may have kept its capitals.
            if !plan.renamed && plan.old_disk != plan.new_disk {
                tokio::fs::rename(&plan.old_disk, &plan.new_disk)
                    .await
                    .map_err(|e| Error::io(&plan.new_disk, e))?;
            }
            Ok((turn, plan.new_disk, plan.new_entry_file, now.enabled))
        }
        .await;
        // The turn lasts until `content.json` and the game's settings follow the file.
        let (_turn, new_disk, new_entry_file, enabled) = match swapped {
            Ok(done) => done,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                self.core.forget_recreated(&inst.id).await;
                return Err(e);
            }
        };

        let kind = update.kind.as_str();
        let old_file = update.file.clone();
        let latest = update.latest.clone();
        let entry_file = new_entry_file.clone();
        let recorded = update_index(self, &inst.id, |idx| {
            let previous = idx.remove(kind, &old_file);
            idx.upsert(ContentFile {
                kind: kind.into(),
                file: entry_file,
                enabled,
                source: latest.source.as_str().into(),
                project_id: Some(latest.project_id.clone()),
                project_name: previous.as_ref().and_then(|p| p.project_name.clone()),
                version_id: Some(latest.id.clone()),
                version_number: Some(latest.version_number.clone()),
                sha1: new_file.sha1.clone(),
                url: Some(new_file.url.clone()),
                category: previous.and_then(|p| p.category),
            });
            Ok(())
        })
        .await;
        if let Err(e) = recorded {
            // Deleted during the download: the file is all there is in its folder.
            if matches!(e, Error::InstanceNotFound(_)) {
                let _ = tokio::fs::remove_file(&new_disk).await;
            }
            self.core.forget_recreated(&inst.id).await;
            return Err(e);
        }
        // The game chooses its shader and its resource packs by file name: if one that is
        // chosen changes name, the choice follows it. And the options of a shader, chosen or not.
        if update.file != new_entry_file {
            if update.kind == ContentKind::Shader
                && let Some(w) =
                    follow_shader_options(&game_dir, &update.file, &new_entry_file).await
            {
                added.get_or_insert_default().warnings.push(w);
            }
            // The file is already the new one: it is no failed update.
            if let Err(e) =
                follow_pack_choice(&game_dir, update.kind, &update.file, &new_entry_file).await
            {
                added.get_or_insert_default().warnings.push(format!(
                    "{new_entry_file} was updated, but the settings of the game may still choose \
                     {}: {e}",
                    update.file
                ));
            }
            self.follow_horizon_shader(inst, update.kind, &update.file, Some(&new_entry_file))
                .await?;
        }
        if let (Some(run), Some(added)) = (dependencies, &added) {
            run.said.lock().unwrap().extend(added.warnings.clone());
        }
        let done = UpdatedContent {
            kind: update.kind,
            file: new_entry_file,
            from_version: update.current_version.clone(),
            to_version: update.latest.version_number.clone(),
            missing_dependencies: added.as_ref().map_or(0, |a| a.missing_dependencies),
        };
        Ok((done, added))
    }

    /// Recognizes by SHA-1 (Modrinth) the files of unknown origin and fills in their provenance
    /// in `content.json`.
    pub async fn identify(&self, instance: &str) -> Result<IdentifyReport> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let list = self.list_disk(&inst.id).await?;
        // A file whose path cannot be told from its name does not stop the others.
        let (archivos, lost): (Vec<InstalledContent>, Vec<InstalledContent>) = list
            .into_iter()
            .filter(|i| i.source == SOURCE_UNKNOWN && !i.is_dir)
            .partition(|i| disk_path(&game_dir, i.kind, &i.file, i.enabled).is_ok());
        // This hash is stored in `content.json`: it is always read from disk, so that an error in
        // the hash cache is never persisted.
        let hashes = self
            .core
            .sha1_de_contenido(&game_dir, &archivos, true)
            .await?;
        let targets: Vec<(InstalledContent, String)> = archivos.into_iter().zip(hashes).collect();
        let hashes: Vec<String> = targets.iter().map(|(_, h)| h.clone()).collect();
        let versions = self.modrinth.versions_by_hashes(&hashes).await?;
        let mut project_ids: Vec<String> =
            versions.values().map(|v| v.project_id.clone()).collect();
        project_ids.sort();
        project_ids.dedup();
        let projects: HashMap<String, ProjectHit> = self
            .modrinth
            .projects(&project_ids)
            .await?
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();

        let mut report = IdentifyReport::default();
        report.unmatched.extend(lost.into_iter().map(|i| i.file));
        let mut entries = Vec::new();
        for (item, hash) in targets {
            let Some(version) = versions.get(&hash) else {
                report.unmatched.push(item.file);
                continue;
            };
            let name = projects
                .get(&version.project_id)
                .map(|p| p.title.clone())
                .unwrap_or_else(|| version.project_id.clone());
            let url = version
                .files
                .iter()
                .find(|f| f.sha1.as_deref() == Some(hash.as_str()))
                .map(|f| f.url.clone());
            entries.push(ContentFile {
                kind: item.kind.as_str().into(),
                file: item.file.clone(),
                enabled: item.enabled,
                source: Source::Modrinth.as_str().into(),
                project_id: Some(version.project_id.clone()),
                project_name: Some(name.clone()),
                version_id: Some(version.id.clone()),
                version_number: Some(version.version_number.clone()),
                sha1: Some(hash),
                url,
                category: None,
            });
            report.identified.push(IdentifiedContent {
                kind: item.kind,
                file: item.file,
                project_id: version.project_id.clone(),
                project_name: name,
                version_number: version.version_number.clone(),
            });
        }
        if !entries.is_empty() {
            update_index(self, &inst.id, |idx| {
                for e in entries {
                    idx.upsert(e);
                }
                Ok(())
            })
            .await?;
        }
        Ok(report)
    }
}
