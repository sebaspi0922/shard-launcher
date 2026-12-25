//! Importer for Roxy Launcher 0.6.0 (docs/migracion.md).
//!
//! Principles: read-only on `.roxy`, no secrets and simulate first. Instances are located by
//! listing directories (`game/accounts/*/instances/*`); only `instance.json`,
//! `.modrinth_sources.json`, `backups/.backups.json` and the icon are opened inside each
//! instance, plus the shared content (`libraries`, `assets`, `versions`, `java`).
//! `session.json`, `launcher_account.json` and `latest_launch.log` are never opened.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::common::{Progress, alloc_id, copy_aside, copy_file_new, guard_overlap, split_jvm_args};

// Format of `backups/<id>/backups.json`: it now lives in the backups module.
pub use crate::backup::{BackupEntry, BackupIndex};
// It is re-exported so as not to break `lcore::import::{ContentFile, ContentIndex}`.
pub use crate::content::{ContentFile, ContentIndex};
use crate::fsutil::{blocking, mtime_secs, now_secs, write_json};
use crate::instance::{
    BackupSettings, GameVersion, INSTANCE_SCHEMA, ImportedFrom, Instance, JavaSettings, LoaderKind,
    Staging, WindowSettings, slugify,
};
use crate::launcher::Core;
use crate::notice::{self, Notice, Warnings};
use crate::paths::{Paths, safe_join, single_segment};
use crate::{Error, Result};

/// Value of `imported_from.kind` for instances that come from Roxy.
pub const IMPORT_KIND: &str = "roxy";
/// Log of the last launch: it may carry the token in the command line, so it is never
/// opened or copied.
const LAUNCH_LOG: &str = "latest_launch.log";
/// Maximum size of an accepted icon.
const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;
/// How many shared files that cannot be read are left out one by one. With more, it is Roxy's disk
/// that fails or is gone.
const MAX_UNREADABLE: usize = 10;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct RoxyImportOptions {
    /// Roxy data root (by default `~/.local/share/.roxy`).
    pub source_root: PathBuf,
    /// Only computes the plan; writes nothing.
    pub dry_run: bool,
    /// Includes the instances in Roxy's trash (`deletedAt`).
    pub include_trash: bool,
    /// Does not import the backups.
    pub skip_backups: bool,
    /// No copia `logs/` ni `crash-reports/`.
    pub skip_logs: bool,
    /// Reimports even if the instance had already been imported (with a new id).
    pub force: bool,
    /// Links (or copies, if it cannot link) libraries, assets, version jars and Java. With
    /// `false` none of that is imported and it will be downloaded again.
    pub link_shared: bool,
}

impl Default for RoxyImportOptions {
    fn default() -> Self {
        Self {
            source_root: default_source_root(),
            dry_run: false,
            include_trash: false,
            skip_backups: false,
            skip_logs: false,
            force: false,
            link_shared: true,
        }
    }
}

/// `~/.local/share/.roxy` (or the OS equivalent).
pub fn default_source_root() -> PathBuf {
    crate::paths::host_data_dir()
        .map(|d| d.join(".roxy"))
        .unwrap_or_else(|| PathBuf::from(".roxy"))
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportPlan {
    pub instances: Vec<PlannedInstance>,
    pub shared: SharedPlan,
    #[serde(flatten)]
    pub warnings: Warnings,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlannedInstance {
    pub source_dir: PathBuf,
    pub original_id: String,
    pub name: String,
    /// Id it will have (or already has, if it is skipped because it is imported). Empty if it
    /// is skipped for another reason.
    pub new_id: String,
    pub mc: String,
    pub loader: String,
    /// Files that are copied to `game/` (without the exclusions).
    pub files: u64,
    pub bytes: u64,
    pub backups: usize,
    /// `Some` = it is not imported, with the reason.
    pub skipped_reason: Option<String>,
    /// The same reason with its stable type (so the UI can translate it).
    pub skipped_notice: Option<Notice>,
}

impl PlannedInstance {
    /// It is not imported, because of `why`.
    fn skip(&mut self, why: Notice) {
        self.skipped_reason = Some(why.message.clone());
        self.skipped_notice = Some(why);
    }
}

/// Shared content that is missing at the destination (what is already there, with the same
/// size, is not counted).
#[derive(Debug, Clone, Default, Serialize)]
pub struct SharedPlan {
    pub libraries_files: u64,
    pub libraries_bytes: u64,
    pub assets_files: u64,
    pub assets_bytes: u64,
    pub version_jars: u64,
    /// Java versions that will be copied (those that do not exist at the destination).
    pub java_majors: Vec<u32>,
}

#[derive(Debug, Serialize)]
pub struct ImportReport {
    pub plan: ImportPlan,
    /// New ids of the imported instances.
    pub imported: Vec<String>,
    pub linked_files: u64,
    pub copied_files: u64,
    /// The first error, if something did not come in; the rest did. Each instance that did not says
    /// why in the plan.
    #[serde(skip)]
    pub failed: Option<Error>,
}

impl Core {
    /// Computes what would be imported, writing nothing.
    pub async fn plan_roxy_import(&self, opts: &RoxyImportOptions) -> Result<ImportPlan> {
        Ok(self.scan_roxy(opts).await?.0)
    }

    /// Imports from Roxy. With `dry_run` it only returns the plan. What cannot be read or copied
    /// does not leave out the rest: see `ImportReport::failed`.
    pub async fn import_roxy(&self, opts: &RoxyImportOptions) -> Result<ImportReport> {
        let _lock = (!opts.dry_run).then(|| self.lock_import()).transpose()?;
        let (mut plan, work) = self.scan_roxy(opts).await?;
        let mut report = ImportReport {
            plan: ImportPlan::default(),
            imported: Vec::new(),
            linked_files: 0,
            copied_files: 0,
            failed: None,
        };
        if opts.dry_run {
            report.plan = plan;
            report.failed = work.failed;
            return Ok(report);
        }

        let events = self.inner.events.clone();
        let progress = Arc::new(Progress::new(events.clone(), work.total_units));
        let result = self
            .run_roxy_import(opts, work, &mut plan, &mut report, &progress)
            .await;
        progress.finish(&result);
        report.plan = plan;
        report.failed = result.err();
        Ok(report)
    }

    async fn scan_roxy(&self, opts: &RoxyImportOptions) -> Result<(ImportPlan, Work)> {
        let existing: Vec<Imported> = self
            .list_instances()
            .await?
            .into_iter()
            .filter_map(|i| {
                let from = i.imported_from.filter(|f| f.kind == IMPORT_KIND)?;
                Some(Imported { from, id: i.id })
            })
            .collect();
        let opts = opts.clone();
        let paths = self.paths().clone();
        blocking(move || scan(&opts, &paths, &existing)).await
    }

    async fn run_roxy_import(
        &self,
        opts: &RoxyImportOptions,
        work: Work,
        plan: &mut ImportPlan,
        report: &mut ImportReport,
        progress: &Arc<Progress>,
    ) -> Result<()> {
        let mut failed = work.failed;
        // Without room the next ones would only be copied to be thrown away.
        let mut no_room = None;
        for iw in &work.instances {
            let result = match &no_room {
                Some(why) => Err(Notice::clone(why)),
                None => self.import_one(iw, opts, progress).await.map_err(|e| {
                    let why = notice::import_failed(&e);
                    if matches!(e.cause(), Some("disk_full" | "quota")) {
                        no_room = Some(why.clone());
                        failed = Some(e);
                    } else {
                        failed.get_or_insert(e);
                    }
                    why
                }),
            };
            let planned = plan
                .instances
                .iter_mut()
                .find(|p| p.source_dir == iw.src_dir);
            match result {
                Ok((id, done)) => {
                    // The id may differ from the planned one if another took it in the meantime.
                    if let Some(p) = planned {
                        p.new_id.clone_from(&id);
                    }
                    report.imported.push(id);
                    report.copied_files += done.copied;
                    report.linked_files += done.linked;
                    plan.warnings.extend(done.warnings);
                }
                Err(why) => {
                    if let Some(p) = planned {
                        p.skip(why);
                    }
                }
            }
        }
        if opts.link_shared && no_room.is_none() {
            let paths = self.paths().clone();
            let shared = work.shared;
            let progress = progress.clone();
            let (done, result) = blocking(move || {
                let mut done = Done::default();
                let result = run_shared(&shared, &paths, &progress, &mut done);
                Ok((done, result))
            })
            .await?;
            report.copied_files += done.copied;
            report.linked_files += done.linked;
            plan.warnings.extend(done.warnings);
            if let Err(e) = result {
                plan.warnings.push(notice::import_failed(&e));
                failed.get_or_insert(e);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// Imports an instance and returns its id. It copies it (with its backups) to a hidden
    /// folder and places it with the planned id (if another took it, with the next free one).
    /// If it is cut or fails halfway, no folder that takes up the id remains. On failure it
    /// deletes the hidden one, which is only its own.
    async fn import_one(
        &self,
        iw: &Arc<InstWork>,
        opts: &RoxyImportOptions,
        progress: &Arc<Progress>,
    ) -> Result<(String, Done)> {
        let staged = self.import_staging_dir().await?;
        let result = self.import_one_inner(iw, opts, progress, &staged).await;
        if result.is_err() {
            staged.discard().await;
        }
        result
    }

    async fn import_one_inner(
        &self,
        iw: &Arc<InstWork>,
        opts: &RoxyImportOptions,
        progress: &Arc<Progress>,
        staged: &Staging,
    ) -> Result<(String, Done)> {
        // `place_imported` moves them to `backups/<id>`.
        let backups_dst = staged.backups.clone();
        // The warnings carry the planned id: the final one is known when it is placed.
        let id = iw.new_id.as_str();
        let job = iw.clone();
        let (idir, bdst, prog, id_owned) = (
            staged.to_path_buf(),
            backups_dst.clone(),
            progress.clone(),
            id.to_owned(),
        );
        let mut done =
            blocking(move || copy_instance(&job, &id_owned, &idir, &bdst, &prog)).await?;

        // Procedencia: `.modrinth_sources.json` -> `content.json`.
        let sources = iw.src_dir.join(".modrinth_sources.json");
        match tokio::fs::read(&sources).await {
            Ok(bytes) => match convert_sources(&bytes) {
                Ok(index) => write_json(&staged.join("content.json"), &index).await?,
                Err(e) => done.warnings.push(notice::modrinth_sources_invalid(id, e)),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&sources, e)),
        }

        // With Roxy's disk gone, all that was not found would pass for what was never there.
        let json = iw.src_dir.join("instance.json");
        tokio::fs::metadata(&json)
            .await
            .map_err(|e| Error::io(&json, e))?;

        // Backups: lista convertida.
        if !opts.skip_backups && !iw.backups.is_empty() {
            let index = BackupIndex {
                schema: crate::backup::BACKUP_SCHEMA,
                entries: iw.backups.iter().map(|b| b.entry.clone()).collect(),
            };
            write_json(&backups_dst.join("backups.json"), &index).await?;
        }

        let mut instance = map_instance(&iw.raw, &iw.original_id, id, &iw.src_dir);
        if let Some(from) = &mut instance.imported_from {
            from.folder = Some(iw.folder.clone());
        }
        let instance = self
            .place_imported(staged, &iw.new_id, &iw.base, instance)
            .await?;
        Ok((instance.id, done))
    }
}

// ---------------------------------------------------------------------------
// Formato de origen
// ---------------------------------------------------------------------------

/// `instance.json` de Roxy (claves en camelCase).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RoxyInstance {
    id: String,
    name: String,
    mc_version: String,
    loader_type: String,
    loader_version: Option<String>,
    created_at: i64,
    last_played: Option<i64>,
    playtime_seconds: u64,
    icon_path: Option<String>,
    memory_mb: Option<u32>,
    jvm_args: Option<String>,
    resolution_width: Option<u32>,
    resolution_height: Option<u32>,
    dev_mode: bool,
    backup_auto_enabled: bool,
    backup_interval_hours: Option<u32>,
    backup_max_count: Option<u32>,
    deleted_at: Option<i64>,
}

/// Entrada de `backups/.backups.json` de Roxy.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RoxyBackup {
    id: String,
    created_at: i64,
    size_bytes: u64,
    pinned: bool,
    label: Option<String>,
    automatic: bool,
}

/// Valor de `.modrinth_sources.json` (claves en snake_case).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawSource {
    download_url: Option<String>,
    sha1: Option<String>,
    project_id: Option<String>,
    project_name: Option<String>,
    version_id: Option<String>,
    version_number: Option<String>,
    mod_category: Option<String>,
}

/// `{"<tipo>/<archivo>": {...}}` -> `content.json`.
fn convert_sources(json: &[u8]) -> std::result::Result<ContentIndex, serde_json::Error> {
    let raw: BTreeMap<String, RawSource> = serde_json::from_slice(json)?;
    let files = raw
        .into_iter()
        .map(|(key, src)| {
            let (prefix, name) = key.split_once('/').unwrap_or(("", key.as_str()));
            let (file, enabled) = match name.strip_suffix(".disabled") {
                Some(base) => (base, false),
                None => (name, true),
            };
            let from_modrinth = src.project_id.is_some()
                || src
                    .download_url
                    .as_deref()
                    .is_some_and(|u| u.to_ascii_lowercase().contains("modrinth"));
            ContentFile {
                kind: content_type(prefix).to_owned(),
                file: file.to_owned(),
                enabled,
                source: if from_modrinth { "modrinth" } else { "unknown" }.to_owned(),
                project_id: src.project_id,
                project_name: src.project_name,
                version_id: src.version_id,
                version_number: src.version_number,
                sha1: src.sha1,
                url: src.download_url,
                category: src.mod_category,
            }
        })
        .collect();
    Ok(ContentIndex { schema: 1, files })
}

/// Carpeta de Roxy -> tipo de contenido.
fn content_type(prefix: &str) -> &str {
    match prefix {
        "mods" | "mod" => "mod",
        "resourcepacks" | "resourcepack" => "resourcepack",
        "shaderpacks" | "shaderpack" | "shaders" | "shader" => "shader",
        "datapacks" | "datapack" => "datapack",
        "" => "other",
        other => other,
    }
}

/// Removes the trailing `-<epoch>` from the Roxy id.
fn strip_epoch(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((head, tail))
            if !head.is_empty() && tail.len() >= 9 && tail.bytes().all(|b| b.is_ascii_digit()) =>
        {
            head
        }
        _ => id,
    }
}

fn epoch_suffix(id: &str) -> Option<i64> {
    let (_, tail) = id.rsplit_once('-')?;
    (tail.len() >= 9 && tail.bytes().all(|b| b.is_ascii_digit()))
        .then(|| tail.parse().ok())
        .flatten()
}

fn map_instance(raw: &RoxyInstance, original_id: &str, new_id: &str, src_dir: &Path) -> Instance {
    let created_at = if raw.created_at > 0 {
        raw.created_at
    } else {
        epoch_suffix(original_id)
            .or_else(|| epoch_suffix(&src_dir.file_name().unwrap_or_default().to_string_lossy()))
            .unwrap_or_else(now_secs)
    };
    let loader = LoaderKind::parse(&raw.loader_type).unwrap_or(LoaderKind::Vanilla);
    let mut game = GameVersion {
        mc: raw.mc_version.clone(),
        loader,
        // Vanilla has no loader version even if the file brings one.
        loader_version: raw
            .loader_version
            .clone()
            .filter(|v| !v.is_empty() && loader != LoaderKind::Vanilla),
        extra: Default::default(),
    };
    // A loader of another Minecraft (NeoForge 21.1.77 with 1.21.4) is discarded, as in Prism:
    // the instance is left with the most recent version of the loader.
    if crate::loader::check_game(&game).is_err() {
        game.loader_version = None;
    }
    Instance {
        schema: INSTANCE_SCHEMA,
        id: new_id.to_owned(),
        name: display_name(raw, original_id),
        game,
        created_at,
        last_played: raw.last_played.filter(|t| *t > 0),
        playtime_seconds: raw.playtime_seconds,
        java: JavaSettings {
            path: None,
            major: None,
            memory_mb: raw.memory_mb,
            jvm_args: raw.jvm_args.as_deref().and_then(split_jvm_args),
            extra: Default::default(),
        },
        window: WindowSettings {
            width: raw.resolution_width,
            height: raw.resolution_height,
            fullscreen: false,
            extra: Default::default(),
        },
        backups: BackupSettings {
            auto: raw.backup_auto_enabled,
            interval_hours: raw.backup_interval_hours,
            max_count: raw.backup_max_count,
            extra: Default::default(),
        },
        dev_console: raw.dev_mode,
        imported_from: Some(ImportedFrom {
            kind: IMPORT_KIND.to_owned(),
            original_id: original_id.to_owned(),
            folder: None,
            extra: Default::default(),
        }),
        extra: Default::default(),
    }
}

fn display_name(raw: &RoxyInstance, original_id: &str) -> String {
    let name = raw.name.trim();
    if name.is_empty() {
        strip_epoch(original_id).to_owned()
    } else {
        name.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Disk traversal
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Kind {
    Dir,
    File,
    Symlink {
        /// Target with which it is recreated in the copy: the original text if it is relative,
        /// only goes up at the start, does not go past the root and none of its components is a
        /// link; otherwise, a recomputed relative one. A link that goes above the root and comes
        /// back in (`../<raíz>/x`), that goes up after passing through another link (`r/../x`) or
        /// that passes through one that is not recreated (`arriba/x`, with `arriba -> ..`), would
        /// not resolve the same in the copy. There are only links to what is also copied: one to
        /// something the filter discards (`logs/`, `backups/`) would be broken and is skipped.
        target: PathBuf,
    },
}

#[derive(Debug, Clone)]
struct Entry {
    rel: PathBuf,
    kind: Kind,
    size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Links {
    /// Ignores symbolic links.
    Skip,
    /// Keeps them if their target stays inside the root and is also copied; otherwise, skips
    /// them with a warning.
    KeepInside,
}

/// Walks `root` (without following links) in preorder. `include(rel, es_dir)` decides what
/// is discarded.
fn walk_tree(
    root: &Path,
    include: &dyn Fn(&Path, bool) -> bool,
    links: Links,
    warnings: &mut Warnings,
) -> Result<Vec<Entry>> {
    let canon_root = fs::canonicalize(root).map_err(|e| Error::io(root, e))?;
    let mut out = Vec::new();
    walk_dir(
        root,
        Path::new(""),
        &canon_root,
        include,
        links,
        warnings,
        &mut out,
    )?;
    Ok(out)
}

fn walk_dir(
    root: &Path,
    rel_dir: &Path,
    canon_root: &Path,
    include: &dyn Fn(&Path, bool) -> bool,
    links: Links,
    warnings: &mut Warnings,
    out: &mut Vec<Entry>,
) -> Result<()> {
    let dir = root.join(rel_dir);
    let mut names: Vec<_> = fs::read_dir(&dir)
        .and_then(|rd| rd.map(|e| e.map(|e| e.file_name())).collect())
        .map_err(|e| Error::io(&dir, e))?;
    names.sort();
    for name in names {
        let Some(name_str) = name.to_str().filter(|n| single_segment(n).is_ok()) else {
            warnings.push(notice::invalid_name_skipped(dir.join(&name).display()));
            continue;
        };
        let rel = rel_dir.join(name_str);
        let path = root.join(&rel);
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(Error::io(&path, e)),
        };
        let ft = meta.file_type();
        if !include(&rel, ft.is_dir()) {
            continue;
        }
        if ft.is_symlink() {
            if links == Links::KeepInside {
                symlink_entry(&path, &rel, canon_root, include, warnings, out)
                    .map_err(|e| Error::io(&path, e))?;
            }
        } else if ft.is_dir() {
            out.push(Entry {
                rel: rel.clone(),
                kind: Kind::Dir,
                size: 0,
            });
            walk_dir(root, &rel, canon_root, include, links, warnings, out)?;
        } else if ft.is_file() {
            out.push(Entry {
                rel,
                kind: Kind::File,
                size: meta.len(),
            });
        }
    }
    Ok(())
}

fn symlink_entry(
    path: &Path,
    rel: &Path,
    canon_root: &Path,
    include: &dyn Fn(&Path, bool) -> bool,
    warnings: &mut Warnings,
    out: &mut Vec<Entry>,
) -> io::Result<()> {
    let target = fs::read_link(path)?;
    let abs = if target.is_absolute() {
        target.clone()
    } else {
        path.parent().unwrap_or(Path::new("")).join(&target)
    };
    match fs::canonicalize(&abs) {
        Ok(canon) => match canon.strip_prefix(canon_root) {
            Ok(inside) if !se_copia(&canon, inside, include) => warnings.push(
                notice::broken_symlink_skipped(rel.display(), target.display()),
            ),
            Ok(inside) => {
                let kept = !target.is_absolute()
                    && stays_in_root(rel, &target)
                    && sin_enlaces(rel, &target, inside);
                out.push(Entry {
                    rel: rel.to_path_buf(),
                    kind: Kind::Symlink {
                        target: if kept {
                            target
                        } else {
                            relative_link(rel, inside)
                        },
                    },
                    size: 0,
                });
            }
            Err(_) => warnings.push(notice::symlink_outside_skipped(
                rel.display(),
                target.display(),
            )),
        },
        Err(_) => warnings.push(notice::broken_symlink_skipped(
            rel.display(),
            target.display(),
        )),
    }
    Ok(())
}

/// Whether the traversal copies `inside` (relative to the root; `canon`, its absolute
/// path): each folder it passes through and it itself have a valid name and pass the
/// filter, and it is a file or a folder.
fn se_copia(canon: &Path, inside: &Path, include: &dyn Fn(&Path, bool) -> bool) -> bool {
    let Ok(meta) = fs::metadata(canon) else {
        return false;
    };
    if !meta.is_dir() && !meta.is_file() {
        return false;
    }
    let total = inside.components().count();
    let mut rel = PathBuf::new();
    for (i, part) in inside.iter().enumerate() {
        if part.to_str().is_none_or(|n| single_segment(n).is_err()) {
            return false;
        }
        rel.push(part);
        if !include(&rel, i + 1 < total || meta.is_dir()) {
            return false;
        }
    }
    true
}

/// Archivos (enlaces incluidos) y bytes.
fn stats(entries: &[Entry]) -> (u64, u64) {
    entries.iter().fold((0, 0), |(f, b), e| match e.kind {
        Kind::Dir => (f, b),
        Kind::File => (f + 1, b + e.size),
        Kind::Symlink { .. } => (f + 1, b),
    })
}

/// What is discarded when copying a Roxy instance.
fn instance_filter(skip_logs: bool) -> impl Fn(&Path, bool) -> bool {
    move |rel, _is_dir| {
        let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with(LAUNCH_LOG) {
            return false;
        }
        if rel.components().count() == 1 {
            match name {
                "instance.json" | ".modrinth_sources.json" | "backups" => return false,
                "logs" | "crash-reports" if skip_logs => return false,
                _ => {}
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Plan
// ---------------------------------------------------------------------------

/// An instance of the library that came from Roxy.
struct Imported {
    from: ImportedFrom,
    id: String,
}

/// The instance `folder` (relative to `accounts`) already came in as, if it did. Two folders can
/// have the same id, when one is a copy made by hand: each one matches what came from it. What
/// says no folder (from an older Shard), or one that is gone (moved or renamed), matches by its id
/// alone.
fn already_in<'a>(
    existing: &'a [Imported],
    original_id: &str,
    folder: &str,
    accounts: &Path,
) -> Option<&'a str> {
    let same = || {
        existing
            .iter()
            .filter(|i| i.from.original_id == original_id)
    };
    let real = |folder: &str| fs::canonicalize(accounts.join(folder)).ok();
    let gone = |i: &&Imported| {
        i.from.folder.as_deref().is_none_or(|old| {
            let json = accounts.join(old).join("instance.json");
            // Without its `instance.json`, only a leftover is there. Renamed only in case, a disk
            // that ignores it still finds it by the old name.
            !json.try_exists().unwrap_or(true) || real(old) == real(folder)
        })
    };
    same()
        .find(|i| i.from.folder.as_deref() == Some(folder))
        .or_else(|| same().find(gone))
        .map(|i| i.id.as_str())
}

/// Why what gave `e` while it was read is not imported.
fn not_read(e: &Error) -> Notice {
    match e {
        Error::Io { path, .. } => notice::unreadable_skipped(path.display()),
        _ => notice::import_failed(e),
    }
}

struct InstWork {
    src_dir: PathBuf,
    raw: RoxyInstance,
    original_id: String,
    /// `src_dir` relative to `accounts/`, with `/`.
    folder: String,
    new_id: String,
    /// Slug from which `new_id` came (`base` or `base-N`).
    base: String,
    entries: Vec<Entry>,
    backups: Vec<BackupFile>,
    icon_src: Option<PathBuf>,
}

struct BackupFile {
    path: PathBuf,
    name: String,
    /// Real size of the zip.
    size: u64,
    entry: BackupEntry,
}

struct LinkJob {
    src: PathBuf,
    dst: PathBuf,
    size: u64,
}

struct JavaJob {
    major: u32,
    src: PathBuf,
    entries: Vec<Entry>,
}

#[derive(Default)]
struct SharedWork {
    links: Vec<LinkJob>,
    java: Vec<JavaJob>,
}

#[derive(Default)]
struct Work {
    instances: Vec<Arc<InstWork>>,
    shared: SharedWork,
    /// Files that are going to be created (for the progress).
    total_units: u64,
    /// The first error of what could not be read.
    failed: Option<Error>,
}

fn scan(
    opts: &RoxyImportOptions,
    paths: &Paths,
    existing: &[Imported],
) -> Result<(ImportPlan, Work)> {
    let root = &opts.source_root;
    let game = root.join("game");
    if !game.is_dir() {
        return Err(Error::InvalidInput(format!(
            "no Roxy installation in {}",
            root.display()
        )));
    }
    guard_overlap(root, paths.root())?;

    let mut plan = ImportPlan::default();
    let mut work = Work::default();
    let mut reserved = HashSet::new();

    let accounts = game.join("accounts");
    for (account, account_dir) in list_dirs(&accounts, &mut plan.warnings)? {
        let dirs = list_dirs(&account_dir.join("instances"), &mut plan.warnings);
        let dirs = dirs.unwrap_or_else(|e| {
            plan.warnings.push(not_read(&e));
            work.failed.get_or_insert(e);
            Vec::new()
        });
        for (dir_name, dir) in dirs {
            scan_instance(
                &dir_name,
                &dir,
                format!("{account}/instances/{dir_name}"),
                &accounts,
                opts,
                paths,
                existing,
                &mut reserved,
                &mut plan,
                &mut work,
            );
        }
    }
    if opts.link_shared {
        scan_shared(&game, paths, &mut plan, &mut work);
    }

    work.total_units += work
        .instances
        .iter()
        .map(|i| stats(&i.entries).0 + i.backups.len() as u64)
        .sum::<u64>();
    Ok((plan, work))
}

/// Real subdirectories with a valid name, sorted; one that is a link is skipped with a warning. If
/// `dir` does not exist, empty list.
fn list_dirs(dir: &Path, warnings: &mut Warnings) -> Result<Vec<(String, PathBuf)>> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    let mut out = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|n| single_segment(n).is_ok()) else {
            warnings.push(notice::invalid_name_skipped(entry.path().display()));
            continue;
        };
        let ft = entry.file_type().map_err(|e| Error::io(entry.path(), e))?;
        if ft.is_dir() {
            out.push((name.to_owned(), entry.path()));
        } else if ft.is_symlink() && entry.path().is_dir() {
            warnings.push(notice::symlink_skipped(entry.path().display()));
        }
    }
    out.sort();
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn scan_instance(
    dir_name: &str,
    dir: &Path,
    folder: String,
    accounts: &Path,
    opts: &RoxyImportOptions,
    paths: &Paths,
    existing: &[Imported],
    reserved: &mut HashSet<String>,
    plan: &mut ImportPlan,
    work: &mut Work,
) {
    let json_path = dir.join("instance.json");
    let skipped = |name: &str, reason: Notice| PlannedInstance {
        source_dir: dir.to_path_buf(),
        original_id: dir_name.to_owned(),
        name: name.to_owned(),
        new_id: String::new(),
        mc: String::new(),
        loader: String::new(),
        files: 0,
        bytes: 0,
        backups: 0,
        skipped_reason: Some(reason.message.clone()),
        skipped_notice: Some(reason),
    };
    let bytes = match fs::read(&json_path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            plan.warnings.push(notice::roxy_no_instance_json(dir_name));
            return;
        }
        Err(e) => {
            plan.instances
                .push(skipped(dir_name, notice::instance_json_unreadable(&e)));
            work.failed.get_or_insert(Error::io(json_path, e));
            return;
        }
    };
    let raw: RoxyInstance = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(e) => {
            plan.instances
                .push(skipped(dir_name, notice::instance_json_invalid(e)));
            return;
        }
    };
    let original_id = if raw.id.trim().is_empty() {
        dir_name.to_owned()
    } else {
        raw.id.clone()
    };
    let name = display_name(&raw, &original_id);
    let loader = LoaderKind::parse(&raw.loader_type);

    let mut planned = PlannedInstance {
        source_dir: dir.to_path_buf(),
        original_id: original_id.clone(),
        name,
        new_id: String::new(),
        mc: raw.mc_version.clone(),
        loader: loader.map_or_else(|| raw.loader_type.clone(), |l| l.as_str().to_owned()),
        files: 0,
        bytes: 0,
        backups: 0,
        skipped_reason: None,
        skipped_notice: None,
    };

    let skip = if raw.deleted_at.is_some() && !opts.include_trash {
        Some(notice::in_roxy_trash())
    } else if loader.is_none() {
        Some(notice::unknown_loader(format!("{:?}", raw.loader_type)))
    } else if let Some(id) =
        already_in(existing, &original_id, &folder, accounts).filter(|_| !opts.force)
    {
        planned.new_id = id.to_owned();
        Some(notice::already_imported(id))
    } else {
        None
    };
    if let Some(why) = skip {
        planned.skip(why);
        plan.instances.push(planned);
        return;
    }

    let base = slugify(strip_epoch(&original_id));
    let filter = instance_filter(opts.skip_logs);
    let mut read = || {
        let entries = walk_tree(dir, &filter, Links::KeepInside, &mut plan.warnings)?;
        let backups = if opts.skip_backups {
            Vec::new()
        } else {
            scan_backups(dir, &mut plan.warnings)?
        };
        Ok((entries, backups, alloc_id(paths, &base, reserved)?))
    };
    let (entries, backups, new_id) = match read() {
        Ok(read) => read,
        Err(e) => {
            planned.skip(not_read(&e));
            plan.instances.push(planned);
            work.failed.get_or_insert(e);
            return;
        }
    };
    let (files, bytes) = stats(&entries);
    let icon_src = resolve_icon(dir, raw.icon_path.as_deref());

    planned.new_id = new_id.clone();
    planned.files = files;
    planned.bytes = bytes;
    planned.backups = backups.len();
    plan.instances.push(planned);
    work.instances.push(Arc::new(InstWork {
        src_dir: dir.to_path_buf(),
        raw,
        original_id,
        folder,
        new_id,
        base,
        entries,
        backups,
        icon_src,
    }));
}

/// `backups/backup-*.zip` + `.backups.json`. Zips without an entry are described from the
/// file; entries without a zip are discarded. If one cannot be looked at it fails: the instance
/// would come in without it, and later tries skip it.
fn scan_backups(dir: &Path, warnings: &mut Warnings) -> Result<Vec<BackupFile>> {
    let bdir = dir.join("backups");
    let entries = match fs::read_dir(&bdir).and_then(|rd| rd.collect::<io::Result<Vec<_>>>()) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(bdir, e)),
    };
    let mut index: HashMap<String, RoxyBackup> = HashMap::new();
    match fs::read(bdir.join(".backups.json")) {
        Ok(bytes) => match serde_json::from_slice::<Vec<RoxyBackup>>(&bytes) {
            Ok(list) => index.extend(list.into_iter().map(|b| (b.id.clone(), b))),
            Err(e) => warnings.push(notice::backups_index_invalid(dir.display(), e)),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => warnings.push(notice::backups_index_unreadable(dir.display(), e)),
    }

    let mut out = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|n| single_segment(n).is_ok()) else {
            continue;
        };
        let Some(stem) = name
            .strip_prefix("backup-")
            .and_then(|n| n.strip_suffix(".zip"))
            .map(|s| format!("backup-{s}"))
        else {
            continue;
        };
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| Error::io(&path, e))?;
        if !meta.is_file() {
            continue;
        }
        let known = index.remove(&stem);
        let entry = match known {
            Some(b) => BackupEntry {
                size_bytes: if b.size_bytes > 0 {
                    b.size_bytes
                } else {
                    meta.len()
                },
                id: stem,
                created_at: b.created_at,
                pinned: b.pinned,
                label: b.label,
                automatic: b.automatic,
            },
            None => BackupEntry {
                created_at: stem
                    .strip_prefix("backup-")
                    .and_then(|e| e.parse().ok())
                    .unwrap_or_else(|| mtime_secs(&meta).unwrap_or(0)),
                size_bytes: meta.len(),
                id: stem,
                pinned: false,
                label: None,
                automatic: false,
            },
        };
        out.push(BackupFile {
            path,
            name: name.to_owned(),
            size: meta.len(),
            entry,
        });
    }
    out.sort_by(|a, b| (a.entry.created_at, &a.name).cmp(&(b.entry.created_at, &b.name)));
    Ok(out)
}

/// Instance icon, only if it is a regular file inside it.
fn resolve_icon(dir: &Path, icon: Option<&str>) -> Option<PathBuf> {
    let icon = icon?.trim();
    if icon.is_empty() {
        return None;
    }
    let candidate = if Path::new(icon).is_absolute() {
        PathBuf::from(icon)
    } else {
        safe_join(dir, icon).ok()?
    };
    let canon = fs::canonicalize(&candidate).ok()?;
    let root = fs::canonicalize(dir).ok()?;
    let meta = fs::metadata(&canon).ok()?;
    let name = canon.file_name()?.to_str()?;
    (canon.starts_with(&root)
        && meta.is_file()
        && meta.len() <= MAX_ICON_BYTES
        && !name.starts_with(LAUNCH_LOG))
    .then_some(canon)
}

/// The shared files that are missing. A folder that cannot be read is left out with a warning: what
/// it holds can be downloaded.
fn scan_shared(game: &Path, paths: &Paths, plan: &mut ImportPlan, work: &mut Work) {
    let all = |_: &Path, _: bool| true;
    let mut add_tree = |src: PathBuf, dst: PathBuf, warnings: &mut Warnings| -> (u64, u64) {
        let mut files = 0;
        let mut bytes = 0;
        if !src.is_dir() {
            return (0, 0);
        }
        let entries = walk_tree(&src, &all, Links::Skip, warnings).unwrap_or_else(|e| {
            warnings.push(not_read(&e));
            Vec::new()
        });
        for e in entries {
            if !matches!(e.kind, Kind::File) {
                continue;
            }
            let target = dst.join(&e.rel);
            if fs::metadata(&target).is_ok_and(|m| m.is_file() && m.len() == e.size) {
                continue;
            }
            files += 1;
            bytes += e.size;
            work.shared.links.push(LinkJob {
                src: src.join(&e.rel),
                dst: target,
                size: e.size,
            });
        }
        (files, bytes)
    };

    let (f, b) = add_tree(
        game.join("libraries"),
        paths.libraries_dir(),
        &mut plan.warnings,
    );
    plan.shared.libraries_files = f;
    plan.shared.libraries_bytes = b;

    for sub in ["indexes", "objects"] {
        let (f, b) = add_tree(
            game.join("assets").join(sub),
            paths.assets_dir().join(sub),
            &mut plan.warnings,
        );
        plan.shared.assets_files += f;
        plan.shared.assets_bytes += b;
    }

    let dirs = |name: &str, warnings: &mut Warnings| {
        list_dirs(&game.join(name), warnings).unwrap_or_else(|e| {
            warnings.push(not_read(&e));
            Vec::new()
        })
    };

    // Version jars: `versions/<id>/<id>.jar` (Roxy does not keep the JSON).
    for (id, dir) in dirs("versions", &mut plan.warnings) {
        let jar = dir.join(format!("{id}.jar"));
        let Ok(meta) = fs::symlink_metadata(&jar) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let dst = paths.versions_dir().join(&id).join(format!("{id}.jar"));
        if fs::metadata(&dst).is_ok_and(|m| m.is_file() && m.len() == meta.len()) {
            continue;
        }
        plan.shared.version_jars += 1;
        work.shared.links.push(LinkJob {
            src: jar,
            dst,
            size: meta.len(),
        });
    }

    // Java: only the versions that do not exist at the destination.
    for (name, dir) in dirs("java", &mut plan.warnings) {
        let Ok(major) = name.parse::<u32>() else {
            continue;
        };
        if paths.java_dir().join(&name).exists() {
            continue;
        }
        let entries = match walk_tree(&dir, &all, Links::KeepInside, &mut plan.warnings) {
            Ok(entries) => entries,
            Err(e) => {
                plan.warnings.push(not_read(&e));
                continue;
            }
        };
        plan.shared.java_majors.push(major);
        work.shared.java.push(JavaJob {
            major,
            src: dir,
            entries,
        });
    }
    plan.shared.java_majors.sort_unstable();

    work.total_units += work.shared.links.len() as u64
        + work
            .shared
            .java
            .iter()
            .map(|j| stats(&j.entries).0)
            .sum::<u64>();
}

// ---------------------------------------------------------------------------
// Copia
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Done {
    copied: u64,
    linked: u64,
    warnings: Warnings,
}

enum LinkOutcome {
    Linked,
    Copied,
    Skipped,
}

/// Hard link; if it fails (another disk, permissions), copy. It does not touch a
/// destination that already exists with the same size.
fn link_or_copy(src: &Path, dst: &Path, size: u64) -> io::Result<LinkOutcome> {
    if let Ok(meta) = fs::metadata(dst) {
        if meta.is_file() && meta.len() == size {
            return Ok(LinkOutcome::Skipped);
        }
        fs::remove_file(dst)?;
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::hard_link(src, dst) {
        Ok(()) => Ok(LinkOutcome::Linked),
        // Another one just brought it.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(LinkOutcome::Skipped),
        Err(_) => {
            copy_aside(src, dst)?;
            Ok(LinkOutcome::Copied)
        }
    }
}

#[cfg(unix)]
fn make_symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn make_symlink(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symbolic links not supported",
    ))
}

/// Whether the text of `target` (relative, from the folder of `rel`) resolves the same in
/// any copy: only `..` at the start and without going above the root. The ancestors of
/// `rel` are real folders, so those `..` go up through them; a `..` after a name goes up
/// from wherever that name is, and if it is a link, from its target (`r -> .` or
/// `a/b/q -> ../../c`), which may end up higher than the link itself and leave the root.
fn stays_in_root(rel: &Path, target: &Path) -> bool {
    let mut depth = rel.parent().map_or(0, |p| p.components().count());
    let mut con_nombre = false;
    for part in target.components() {
        match part {
            Component::Normal(_) => con_nombre = true,
            Component::ParentDir if con_nombre => return false,
            Component::ParentDir => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// Whether the text of `target`, which already meets `stays_in_root`, does not pass through
/// any link: with the `..` only at the start, it goes up through real folders and then down
/// through names, so if its lexical normalization from the folder of `rel` (removing `.`
/// and applying `..`) is exactly `inside`, the canonical path it resolves to, those names
/// are not links. That condition alone is not enough: `x/r/../z`, with `x/r -> ../x/sub`,
/// passes through `r` and its lexical form is also `x/z`. If it passed through a link (which
/// the traversal may skip because it points outside the root), it would not exist in the
/// copy and the link would be broken.
fn sin_enlaces(rel: &Path, target: &Path, inside: &Path) -> bool {
    let mut partes: Vec<&std::ffi::OsStr> = rel
        .parent()
        .into_iter()
        .flat_map(|p| p.components())
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n),
            _ => None,
        })
        .collect();
    for part in target.components() {
        match part {
            Component::Normal(n) => partes.push(n),
            Component::ParentDir => {
                if partes.pop().is_none() {
                    return false;
                }
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    partes.iter().copied().eq(inside.iter())
}

/// Relative target so that the link `rel` resolves to `inside` (both relative to the
/// root): goes up to the root and down. Relative and not absolute, so that it survives
/// moving or renaming the copied folder.
fn relative_link(rel: &Path, inside: &Path) -> PathBuf {
    let ups = rel.parent().map_or(0, |p| p.components().count());
    let mut target: PathBuf = std::iter::repeat_n("..", ups).collect();
    target.push(inside);
    if target.as_os_str().is_empty() {
        target.push(".");
    }
    target
}

/// An entry that already exists at the destination (empty at the start): another one from
/// the origin fell on the same name, on a disk that does not distinguish case or accents.
fn choque(src: &Path, path: &Path, e: io::Error) -> Error {
    if e.kind() == io::ErrorKind::AlreadyExists {
        let msg = "two source entries clash at the destination (does the disk ignore letter case?)";
        Error::io(src, io::Error::new(io::ErrorKind::AlreadyExists, msg))
    } else {
        Error::io(path, e)
    }
}

/// Copies the entries from `src_root` to `dst_root`. Returns the files created. Each entry
/// is created new (`create_dir`, `create_new`): if its name already exists, it fails
/// instead of following it, so it never writes through a link.
fn copy_entries(
    src_root: &Path,
    dst_root: &Path,
    entries: &[Entry],
    progress: &Progress,
) -> Result<u64> {
    fs::create_dir_all(dst_root).map_err(|e| Error::io(dst_root, e))?;
    let mut copied = 0;
    for entry in entries {
        let src = src_root.join(&entry.rel);
        let dst = dst_root.join(&entry.rel);
        match &entry.kind {
            Kind::Dir => fs::create_dir(&dst).map_err(|e| choque(&src, &dst, e))?,
            Kind::File => {
                copy_file_new(&src, &dst).map_err(|e| choque(&src, &src, e))?;
                copied += 1;
                progress.tick(1);
            }
            Kind::Symlink { target } => {
                make_symlink(target, &dst).map_err(|e| choque(&src, &dst, e))?;
                copied += 1;
                progress.tick(1);
            }
        }
    }
    Ok(copied)
}

/// Copies `game/`, the icon and the backups of an instance (everything except the JSONs,
/// which the caller writes).
fn copy_instance(
    iw: &InstWork,
    id: &str,
    inst_dir: &Path,
    backups_dst: &Path,
    progress: &Progress,
) -> Result<Done> {
    let mut done = Done::default();
    let game_dir = inst_dir.join("game");
    done.copied += copy_entries(&iw.src_dir, &game_dir, &iw.entries, progress)?;

    // Verification: what was copied must match what was planned. Differences are warned
    // about (Roxy may be writing), they do not abort.
    let mut ignored = Warnings::default();
    let copied = walk_tree(&game_dir, &|_, _| true, Links::KeepInside, &mut ignored)?;
    if stats(&copied) != stats(&iw.entries) {
        let (pf, pb) = stats(&iw.entries);
        let (cf, cb) = stats(&copied);
        done.warnings
            .push(notice::copy_mismatch(id, cf, cb, pf, pb));
    }

    if let Some(icon) = &iw.icon_src {
        let dst = inst_dir.join("icon.png");
        if let Err(e) = fs::copy(icon, &dst) {
            done.warnings.push(notice::icon_copy_failed(id, e));
        }
    }

    if !iw.backups.is_empty() {
        fs::create_dir_all(backups_dst).map_err(|e| Error::io(backups_dst, e))?;
        for backup in &iw.backups {
            let dst = backups_dst.join(&backup.name);
            bring(&backup.path, &dst, backup.size, &mut done)?;
            progress.tick(1);
        }
    }
    Ok(done)
}

/// `link_or_copy` of a file of Roxy, counted in `done`.
fn bring(src: &Path, dst: &Path, size: u64, done: &mut Done) -> Result<()> {
    match link_or_copy(src, dst, size).map_err(|e| Error::io(src, e))? {
        LinkOutcome::Linked => done.linked += 1,
        LinkOutcome::Copied => done.copied += 1,
        LinkOutcome::Skipped => {}
    }
    Ok(())
}

/// Whether what failed with `e` is reading a file of `src`, and not writing its copy: it is read
/// again, to nowhere.
fn unreadable(e: &Error, src: &Path) -> bool {
    let read = |path| fs::File::open(path).and_then(|mut f| io::copy(&mut f, &mut io::sink()));
    matches!(e, Error::Io { path, .. } if path.starts_with(src) && read(path).is_err())
}

/// Links the shared content and copies the Java versions that are missing. What cannot be read is
/// left out with a warning, because it can be downloaded; if it is too much (`MAX_UNREADABLE`) or
/// it cannot be written, it stops.
fn run_shared(
    shared: &SharedWork,
    paths: &Paths,
    progress: &Progress,
    done: &mut Done,
) -> Result<()> {
    let mut left_out = 0;
    for job in &shared.links {
        match bring(&job.src, &job.dst, job.size, done) {
            Err(e) if left_out < MAX_UNREADABLE && unreadable(&e, &job.src) => {
                left_out += 1;
                done.warnings.push(not_read(&e));
            }
            result => result?,
        }
        progress.tick(1);
    }

    for job in &shared.java {
        let java_dir = paths.java_dir();
        let dst = java_dir.join(job.major.to_string());
        if dst.exists() {
            continue;
        }
        // It is copied to a temporary location and renamed: a half-copied Java never remains.
        let tmp = java_dir.join(format!(".{}.importando", job.major));
        if tmp.exists() {
            fs::remove_dir_all(&tmp).map_err(|e| Error::io(&tmp, e))?;
        }
        let copied = copy_entries(&job.src, &tmp, &job.entries, progress).and_then(|copied| {
            fs::rename(&tmp, &dst).map_err(|e| Error::io(&dst, e))?;
            Ok(copied)
        });
        match copied {
            Ok(copied) => done.copied += copied,
            Err(e) => {
                let _ = fs::remove_dir_all(&tmp);
                if !unreadable(&e, &job.src) {
                    return Err(e);
                }
                done.warnings.push(not_read(&e));
            }
        }
    }
    Ok(())
}

/// `fuzz_json_red`: what Roxy leaves on disk as JSON: `instance.json`, `.backups.json` and
/// `.modrinth_sources.json`. The instance that comes out of an `instance.json` is written
/// and read back the same, with an id usable as a folder; the `content.json` comes out with
/// one entry per key and without breaking the `.disabled` ones.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    use crate::json_red::{acotado, ida_y_vuelta, leer};

    if let Some(raw) = leer::<RoxyInstance>(bytes, "instance.json") {
        let original = if raw.id.trim().is_empty() {
            "carpeta-1700000000".to_owned()
        } else {
            raw.id.clone()
        };
        let nombre = display_name(&raw, &original);
        let id = slugify(&nombre);
        assert!(
            single_segment(&id).is_ok(),
            "id que no es una carpeta: {id:?}"
        );
        let instancia = map_instance(&raw, &original, &id, Path::new("dir-1700000000"));
        ida_y_vuelta(&instancia);
        assert_eq!(instancia.id, id);
        assert!(instancia.last_played.is_none_or(|t| t > 0));
    }
    let _ = leer::<Vec<RoxyBackup>>(bytes, ".backups.json");
    match convert_sources(bytes) {
        Ok(indice) => {
            ida_y_vuelta(&indice);
            for f in &indice.files {
                acotado(&f.file, bytes, "file of .modrinth_sources.json");
                assert!(!f.file.ends_with(".disabled") || f.enabled, "{:?}", f.file);
            }
        }
        Err(e) => acotado(
            &crate::Error::json("fuentes", e).to_string(),
            bytes,
            "error",
        ),
    }
    let texto = String::from_utf8_lossy(bytes);
    let sin = strip_epoch(&texto);
    assert!(texto.starts_with(sin), "strip_epoch inventó texto");
    let _ = epoch_suffix(&texto);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Roxy's disk goes away once it was looked at. What an instance has besides its files is not
    /// taken for what it never had, and the shared files stop instead of failing one by one.
    #[tokio::test]
    async fn con_el_disco_de_roxy_ido_no_entra_nada_ni_se_dice_de_cada_archivo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".roxy");
        let instance = root.join("game/accounts/a/instances/demo-1700000000");
        let libraries = root.join("game/libraries");
        fs::create_dir_all(&instance).unwrap();
        fs::create_dir_all(&libraries).unwrap();
        let json = r#"{"id":"demo-1700000000","mcVersion":"1.20.1","loaderType":"vanilla"}"#;
        fs::write(instance.join("instance.json"), json).unwrap();
        fs::write(instance.join(".modrinth_sources.json"), "{}").unwrap();
        for i in 0..200 {
            fs::write(libraries.join(format!("{i}.jar")), "jar").unwrap();
        }
        let core = Core::open(crate::Options {
            data_dir: Some(tmp.path().join("data")),
            offline: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let opts = RoxyImportOptions {
            source_root: root.clone(),
            ..Default::default()
        };
        let (mut plan, work) = core.scan_roxy(&opts).await.unwrap();
        assert_eq!((work.instances.len(), work.shared.links.len()), (1, 200));
        fs::rename(&root, tmp.path().join("gone")).unwrap();

        let mut report = ImportReport {
            plan: ImportPlan::default(),
            imported: Vec::new(),
            linked_files: 0,
            copied_files: 0,
            failed: None,
        };
        let progress = Arc::new(Progress::new(core.inner.events.clone(), work.total_units));
        let result = core
            .run_roxy_import(&opts, work, &mut plan, &mut report, &progress)
            .await;
        assert!(result.is_err());
        assert!(report.imported.is_empty(), "{:?}", report.imported);
        assert!(core.list_instances().await.unwrap().is_empty());
        assert!(plan.instances[0].skipped_notice.is_some());
        let kinds: Vec<_> = plan.warnings.iter().map(|w| w.kind).collect();
        assert_eq!(kinds.len(), MAX_UNREADABLE + 1);
        assert_eq!(kinds.last(), Some(&"import_failed"));
    }

    #[test]
    fn lo_importado_pasa_check_game() {
        let juego = |loader: &str, version: Option<&str>, mc: &str| {
            let raw = RoxyInstance {
                mc_version: mc.into(),
                loader_type: loader.into(),
                loader_version: version.map(str::to_owned),
                ..RoxyInstance::default()
            };
            map_instance(&raw, "x", "x", Path::new("x")).game
        };
        // Vanilla with a leftover loader version (or an empty one): it is imported without it.
        for v in [Some("0.16.1"), Some(""), None] {
            let g = juego("vanilla", v, "1.21.1");
            assert_eq!(g.loader_version, None, "{v:?}");
            assert!(crate::loader::check_game(&g).is_ok());
        }
        // A real loader keeps its version.
        let g = juego("neoforge", Some("21.1.77"), "1.21.1");
        assert_eq!(g.loader_version.as_deref(), Some("21.1.77"));
        assert!(crate::loader::check_game(&g).is_ok());
    }

    #[test]
    fn loader_de_otra_minecraft_se_descarta() {
        let juego = |loader: &str, version: &str, mc: &str| {
            let raw = RoxyInstance {
                mc_version: mc.into(),
                loader_type: loader.into(),
                loader_version: Some(version.into()),
                ..RoxyInstance::default()
            };
            map_instance(&raw, "x", "x", Path::new("x")).game
        };
        let g = juego("neoforge", "21.1.77", "1.21.4");
        assert_eq!(g.loader_version, None);
        assert!(crate::loader::check_game(&g).is_ok());
        // 1.20.1 uses the 47.x builds.
        assert_eq!(juego("neoforge", "21.1.77", "1.20.1").loader_version, None);
        assert_eq!(
            juego("neoforge", "47.1.106", "1.20.1")
                .loader_version
                .as_deref(),
            Some("47.1.106")
        );
    }

    mod propiedades {
        use super::*;
        use crate::proptest_util::config;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(config(64))]

            /// With any mix of loader, loader version and Minecraft, what is imported passes
            /// `check_game`; if it was already consistent, the version is kept.
            #[test]
            fn lo_importado_siempre_pasa_check_game(
                loader in prop::sample::select(vec!["neoforge", "forge", "fabric", "quilt", "vanilla"]),
                version in prop::sample::select(vec![
                    "21.1.77", "21.4.10", "20.4.237", "47.1.106", "0.16.1", "47.3.0", "",
                ]),
                mc in prop::sample::select(vec![
                    "1.21.1", "1.21.4", "1.20.4", "1.20.1", "1.20.2", "1.21", "26.1", "24w14a",
                ]),
            ) {
                let raw = RoxyInstance {
                    mc_version: mc.into(),
                    loader_type: loader.into(),
                    loader_version: Some(version.into()),
                    ..RoxyInstance::default()
                };
                let g = map_instance(&raw, "x", "x", Path::new("x")).game;
                prop_assert!(crate::loader::check_game(&g).is_ok(), "{g:?}");
                if let Some(v) = &g.loader_version {
                    prop_assert_eq!(v.as_str(), version);
                }
                // If the original was already consistent, the version is not lost.
                let original = GameVersion {
                    mc: mc.into(),
                    loader: LoaderKind::parse(loader).unwrap_or(LoaderKind::Vanilla),
                    loader_version: Some(version.into()),
                    extra: Default::default(),
                };
                if !version.is_empty()
                    && original.loader != LoaderKind::Vanilla
                    && crate::loader::check_game(&original).is_ok()
                {
                    prop_assert_eq!(g.loader_version.as_deref(), Some(version));
                }
            }
        }
    }

    #[test]
    fn id_sin_epoch() {
        assert_eq!(
            strip_epoch("fabulously-optimized-1785816370"),
            "fabulously-optimized"
        );
        assert_eq!(strip_epoch("mundo-1-20"), "mundo-1-20");
        assert_eq!(strip_epoch("1785816370"), "1785816370");
        assert_eq!(strip_epoch("a-12345678"), "a-12345678");
        assert_eq!(epoch_suffix("x-1785816370"), Some(1_785_816_370));
        assert_eq!(epoch_suffix("x"), None);
    }

    #[test]
    fn procedencia_a_content_json() {
        let json = br#"{
            "mods/sodium.jar": {"download_url": "https://cdn.modrinth.com/data/x/sodium.jar", "sha1": "aa", "project_id": "AANobbMI", "project_name": "Sodium", "version_number": "1.0", "mod_category": "optimization"},
            "mods/lithium.jar.disabled": {"download_url": "https://cdn.modrinth.com/l.jar", "sha1": "bb", "project_id": null, "project_name": null, "version_number": null, "mod_category": null},
            "resourcepacks/pack.zip": {"download_url": null, "sha1": "cc", "project_id": null},
            "shaderpacks/s.zip": {"download_url": "https://example.com/s.zip", "project_id": "P"}
        }"#;
        let index = convert_sources(json).unwrap();
        assert_eq!(index.schema, 1);
        let by_file: HashMap<_, _> = index.files.iter().map(|f| (f.file.as_str(), f)).collect();
        let sodium = by_file["sodium.jar"];
        assert_eq!(
            (sodium.kind.as_str(), sodium.enabled, sodium.source.as_str()),
            ("mod", true, "modrinth")
        );
        assert_eq!(sodium.category.as_deref(), Some("optimization"));
        let lithium = by_file["lithium.jar"];
        assert!(!lithium.enabled);
        assert_eq!(lithium.source, "modrinth"); // por la URL
        assert_eq!(lithium.project_id, None);
        let pack = by_file["pack.zip"];
        assert_eq!(
            (pack.kind.as_str(), pack.source.as_str()),
            ("resourcepack", "unknown")
        );
        assert_eq!(by_file["s.zip"].kind, "shader");
        assert_eq!(by_file["s.zip"].source, "modrinth");
    }
}

#[cfg(test)]
mod no_pisa {
    //! The import only writes (and only deletes) in what it reserved itself: if between the
    //! plan and the copy the user creates an instance with the planned id (or its backups
    //! appear), none of that is touched, neither on success nor on failure.

    use super::*;
    use crate::Options;
    use crate::instance::NewInstance;
    use crate::secrets::MemoryStore;

    fn escribir(path: &Path, contenido: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contenido).unwrap();
    }

    /// What appears at the destination after the plan.
    #[derive(Clone, Copy)]
    enum Ajeno {
        /// An instance with the planned id.
        Instancia,
        /// Only `backups/<id>` (leftovers of a deleted instance).
        SoloBackups,
    }

    async fn caso(ajeno: Ajeno, rompe: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let (roxy, data) = (tmp.path().join(".roxy"), tmp.path().join("data"));
        let dir = roxy.join("game/accounts/acc/instances/mundo-1700000000");
        escribir(
            &dir.join("instance.json"),
            r#"{"id":"mundo-1700000000","name":"Mundo","mcVersion":"1.20.1","loaderType":"fabric","loaderVersion":"0.15.0"}"#,
        );
        escribir(&dir.join("mods/a.jar"), "a");
        escribir(&dir.join("options.txt"), "fov:70");
        escribir(&dir.join("backups/backup-1.zip"), "zip");
        let core = Core::open(Options {
            data_dir: Some(data),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();

        let opts = RoxyImportOptions {
            source_root: roxy,
            link_shared: false,
            ..RoxyImportOptions::default()
        };
        let (job, paths) = (opts.clone(), core.paths().clone());
        let (mut plan, work) = blocking(move || scan(&job, &paths, &[])).await.unwrap();
        assert_eq!(work.instances[0].new_id, "mundo");
        if rompe {
            fs::remove_file(dir.join("mods/a.jar")).unwrap();
        }

        let backups = core.paths().backups_dir().join("mundo");
        let (inst, json) = match ajeno {
            Ajeno::Instancia => {
                let i = core
                    .create_instance(NewInstance {
                        name: "Mundo".into(),
                        game: GameVersion {
                            mc: "1.21".into(),
                            loader: LoaderKind::Vanilla,
                            loader_version: None,
                            extra: Default::default(),
                        },
                    })
                    .await
                    .unwrap();
                assert_eq!(i.id, "mundo");
                let d = core.instance_dir("mundo").unwrap();
                escribir(&d.join("game/marca.txt"), "mía");
                let json = fs::read(d.join("instance.json")).unwrap();
                (Some(d), json)
            }
            Ajeno::SoloBackups => (None, Vec::new()),
        };
        escribir(&backups.join("backups.json"), "mío");

        let progress = Arc::new(Progress::new(core.inner.events.clone(), work.total_units));
        let mut report = ImportReport {
            plan: ImportPlan::default(),
            imported: Vec::new(),
            linked_files: 0,
            copied_files: 0,
            failed: None,
        };
        let r = core
            .run_roxy_import(&opts, work, &mut plan, &mut report, &progress)
            .await;

        assert_eq!(r.is_err(), rompe);
        assert_eq!(
            fs::read_to_string(backups.join("backups.json")).unwrap(),
            "mío"
        );
        assert!(!backups.join("backup-1.zip").exists());
        if let Some(d) = &inst {
            assert_eq!(fs::read(d.join("instance.json")).unwrap(), json);
            assert_eq!(fs::read_to_string(d.join("game/marca.txt")).unwrap(), "mía");
            assert!(!d.join("game/options.txt").exists());
        }
        let ids: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        if r.is_ok() {
            let nueva = report.imported[0].clone();
            assert_ne!(nueva, "mundo");
            assert!(ids.contains(&nueva));
            let d = core.instance_dir(&nueva).unwrap();
            assert_eq!(
                fs::read_to_string(d.join("game/options.txt")).unwrap(),
                "fov:70"
            );
            assert!(
                core.paths()
                    .backups_dir()
                    .join(&nueva)
                    .join("backup-1.zip")
                    .exists()
            );
        }
        assert_eq!(ids.len(), usize::from(inst.is_some()) + usize::from(!rompe));
    }

    /// One instance that cannot be read does not leave out the next ones, and trying again brings
    /// it, also when it shares its id with one that did come in (a copy made by hand).
    #[tokio::test]
    async fn una_que_falla_no_deja_fuera_a_las_demas() {
        let tmp = tempfile::tempdir().unwrap();
        let (roxy, data) = (tmp.path().join(".roxy"), tmp.path().join("data"));
        let instances = roxy.join("game/accounts/acc/instances");
        // `demo-1700000000 copia` is the copy: same `instance.json`.
        for (dir, id) in [
            ("demo-1700000000", "demo-1700000000"),
            ("demo-1700000000 copia", "demo-1700000000"),
            ("otra-1700000001", "otra-1700000001"),
        ] {
            escribir(
                &instances.join(dir).join("instance.json"),
                &format!(
                    r#"{{"id":"{id}","name":"{id}","mcVersion":"1.20.1","loaderType":"vanilla"}}"#
                ),
            );
            escribir(&instances.join(dir).join("options.txt"), dir);
        }
        let core = Core::open(Options {
            data_dir: Some(data),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let opts = RoxyImportOptions {
            source_root: roxy,
            ..RoxyImportOptions::default()
        };
        let contents = async || {
            let mut all = Vec::new();
            for i in core.list_instances().await.unwrap() {
                let game = core.instance_game_dir(&i.id).unwrap();
                all.push(fs::read_to_string(game.join("options.txt")).unwrap());
            }
            all.sort();
            all
        };

        let (mut plan, work) = core.scan_roxy(&opts).await.unwrap();
        assert_eq!(work.instances.len(), 3);
        let broken = instances.join("demo-1700000000 copia/options.txt");
        fs::remove_file(&broken).unwrap();
        let progress = Arc::new(Progress::new(core.inner.events.clone(), work.total_units));
        let mut report = ImportReport {
            plan: ImportPlan::default(),
            imported: Vec::new(),
            linked_files: 0,
            copied_files: 0,
            failed: None,
        };
        let r = core
            .run_roxy_import(&opts, work, &mut plan, &mut report, &progress)
            .await;
        assert_eq!(r.unwrap_err().cause(), Some("not_found"));
        assert_eq!(contents().await, ["demo-1700000000", "otra-1700000001"]);

        escribir(&broken, "demo-1700000000 copia");
        let r = core.import_roxy(&opts).await.unwrap();
        assert_eq!(r.imported.len(), 1, "only the one that was missing");
        let all = [
            "demo-1700000000",
            "demo-1700000000 copia",
            "otra-1700000001",
        ];
        assert_eq!(contents().await, all);
        assert!(core.import_roxy(&opts).await.unwrap().imported.is_empty());

        // Renamed in Roxy: it is still the one that came in.
        fs::rename(
            instances.join("otra-1700000001"),
            instances.join("otra vez"),
        )
        .unwrap();
        assert!(core.import_roxy(&opts).await.unwrap().imported.is_empty());
    }

    /// What an older Shard imported does not say its folder: its id is enough, as it was then.
    #[test]
    fn lo_importado_sin_carpeta_vale_por_su_id() {
        let tmp = tempfile::tempdir().unwrap();
        let accounts = tmp.path();
        escribir(&accounts.join("a/instances/x/instance.json"), "{}");
        fs::create_dir_all(accounts.join("a/instances/empty")).unwrap();
        let one = |folder: Option<&str>| {
            [Imported {
                from: ImportedFrom {
                    kind: IMPORT_KIND.into(),
                    original_id: "x-1".into(),
                    folder: folder.map(str::to_owned),
                    extra: Default::default(),
                },
                id: "x".into(),
            }]
        };
        let find = |list: &[Imported], id: &str| {
            already_in(list, id, "b/instances/x", accounts).map(str::to_owned)
        };
        assert_eq!(find(&one(None), "x-1").as_deref(), Some("x"));
        assert_eq!(find(&one(None), "x-2"), None);
        assert_eq!(
            find(&one(Some("b/instances/x")), "x-1").as_deref(),
            Some("x")
        );
        // Its folder is still there: this one is a copy.
        assert_eq!(find(&one(Some("a/instances/x")), "x-1"), None);
        assert_eq!(
            find(&one(Some("a/instances/gone")), "x-1").as_deref(),
            Some("x")
        );
        // Moved, and the old folder stayed behind empty.
        assert_eq!(
            find(&one(Some("a/instances/empty")), "x-1").as_deref(),
            Some("x")
        );
        // Renamed only in case: on Windows and macOS the old name still opens it.
        escribir(&accounts.join("b/instances/x/instance.json"), "{}");
        if accounts.join("B/instances/X").exists() {
            assert_eq!(
                find(&one(Some("b/instances/X")), "x-1").as_deref(),
                Some("x")
            );
        }
    }

    #[tokio::test]
    async fn el_id_del_plan_ya_lo_tiene_otra_instancia() {
        caso(Ajeno::Instancia, false).await;
    }

    #[tokio::test]
    async fn si_la_copia_falla_no_se_borra_la_instancia_ajena() {
        caso(Ajeno::Instancia, true).await;
    }

    #[tokio::test]
    async fn backups_ajenos_no_se_mezclan() {
        caso(Ajeno::SoloBackups, false).await;
    }

    #[tokio::test]
    async fn si_la_copia_falla_no_se_borran_backups_ajenos() {
        caso(Ajeno::SoloBackups, true).await;
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, tricky_path, weird_string};

    proptest! {
        #![proptest_config(config(256))]

        #[test]
        fn ids_con_epoch(id in "[a-z0-9-]{1,12}", epoch in "[0-9]{9,22}", other in weird_string()) {
            let full = format!("{id}-{epoch}");
            prop_assert_eq!(strip_epoch(&full), id.as_str());
            prop_assert_eq!(epoch_suffix(&full), epoch.parse().ok());
            let _ = (strip_epoch(&other), epoch_suffix(&other), split_jvm_args(&other));
            let _ = convert_sources(other.as_bytes());
        }
    }

    proptest! {
        #![proptest_config(config(64))]

        /// The icon can only be a file from inside the instance.
        #[test]
        fn icono_dentro_de_la_instancia(icon in prop_oneof![
            tricky_path(),
            Just("../fuera.png".to_owned()),
            Just("icon.png".to_owned()),
            Just("enlace.png".to_owned()),
        ], absolute in any::<bool>()) {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("inst");
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("icon.png"), b"png").unwrap();
            fs::write(tmp.path().join("fuera.png"), b"png").unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(tmp.path().join("fuera.png"), dir.join("enlace.png")).unwrap();
            let icon = if absolute { tmp.path().join(&icon).to_string_lossy().into_owned() } else { icon };
            if let Some(p) = resolve_icon(&dir, Some(&icon)) {
                prop_assert!(p.starts_with(fs::canonicalize(&dir).unwrap()));
            }
        }
    }
}

/// The links that are recreated in the copy resolve inside it, at the same relative place
/// as at the origin, also after renaming the copied folder; those that could not, are
/// skipped.
#[cfg(all(test, unix))]
mod enlaces {
    use std::cell::Cell;
    use std::os::unix::fs::symlink;

    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;

    use super::*;
    use crate::events::EventBus;
    use crate::proptest_util::config;

    const RAIZ: &str = "foo";

    /// `<tmp>/instances/foo` with folders, a file, an internal link `s`, what
    /// `instance_filter` discards (`backups/`, `logs/`) and a sibling folder `otro` (outside the
    /// root) with a link `vuelta` that comes back in.
    fn origen(tmp: &Path) -> PathBuf {
        let root = tmp.join("instances").join(RAIZ);
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir_all(root.join("backups/w")).unwrap();
        fs::create_dir_all(root.join("logs")).unwrap();
        fs::write(root.join("logs/latest.log"), b"log").unwrap();
        fs::create_dir_all(root.join("c")).unwrap();
        fs::create_dir_all(root.join("mundos")).unwrap();
        fs::create_dir_all(root.join("links")).unwrap();
        fs::create_dir_all(tmp.join("instances/otro")).unwrap();
        fs::write(root.join("a/b/f.txt"), b"x").unwrap();
        symlink("a/b", root.join("s")).unwrap();
        // An entry of the sibling folder that comes back into the root.
        symlink("../foo/mundos", tmp.join("instances/otro/vuelta")).unwrap();
        root
    }

    /// Walks `src` (with `instance_filter` if `filtra`), copies to a hidden folder, moves it
    /// to `dst` as the import does and checks each recreated link. Returns how many there are.
    fn copia_y_comprueba(
        src: &Path,
        dst: &Path,
        filtra: bool,
    ) -> std::result::Result<usize, String> {
        let mut warnings = Warnings::default();
        let (instancia, todo) = (instance_filter(true), |_: &Path, _: bool| true);
        let filtro: &dyn Fn(&Path, bool) -> bool = if filtra { &instancia } else { &todo };
        let entries = walk_tree(src, filtro, Links::KeepInside, &mut warnings).unwrap();
        let oculta = dst.parent().unwrap().with_file_name(".importando-1-2-3");
        let progress = Progress::new(EventBus::new(), 1);
        copy_entries(src, &oculta.join("game"), &entries, &progress).unwrap();
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        fs::rename(oculta.join("game"), dst).unwrap();
        let canon_src = fs::canonicalize(src).unwrap();
        let canon_dst = fs::canonicalize(dst).unwrap();
        let mut n = 0;
        for e in &entries {
            if !matches!(e.kind, Kind::Symlink { .. }) {
                continue;
            }
            n += 1;
            let en_origen = fs::canonicalize(src.join(&e.rel)).unwrap();
            let esperado = canon_dst.join(en_origen.strip_prefix(&canon_src).unwrap());
            let en_copia = fs::canonicalize(dst.join(&e.rel)).map_err(|err| {
                format!(
                    "{} -> {:?} no se resuelve en la copia: {err}",
                    e.rel.display(),
                    fs::read_link(dst.join(&e.rel)).unwrap()
                )
            })?;
            if en_copia != esperado {
                return Err(format!(
                    "{} resuelve a {} en vez de {}",
                    e.rel.display(),
                    en_copia.display(),
                    esperado.display()
                ));
            }
        }
        // What `copy_instance` verifies: the copy has what was planned.
        let copiado = walk_tree(
            dst,
            &|_, _| true,
            Links::KeepInside,
            &mut Warnings::default(),
        )
        .unwrap();
        if stats(&copiado) != stats(&entries) {
            return Err(format!(
                "la copia tiene {:?} y el plan {:?}",
                stats(&copiado),
                stats(&entries)
            ));
        }
        Ok(n)
    }

    #[test]
    fn enlace_relativo_que_sale_y_vuelve_a_entrar() {
        // The case from the ticket: `saves -> ../foo/mundos` (inside, at the origin).
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("../foo/mundos", src.join("saves")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(2));
    }

    #[test]
    fn sube_tras_un_enlace_interno_a_la_raiz() {
        // `r -> .` makes `r/..` the folder that contains the root: the text seems to stay inside,
        // but it resolves outside it.
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink(".", src.join("r")).unwrap();
        symlink("r/../foo/mundos", src.join("saves")).unwrap();
        // In the copy there is a `foo/mundos` folder, sibling of `game/`.
        let dst = tmp.path().join("shard/instances/foo-2/game");
        fs::create_dir_all(dst.parent().unwrap().join("foo/mundos")).unwrap();
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(3));
    }

    #[test]
    fn sube_tras_un_enlace_interno_a_una_carpeta_mas_alta() {
        // `a/b/q -> ../../c` resolves to `c`, two levels higher than the link; the two `..` that
        // follow `q` go up from `c`, not from `a/b`.
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("../../c", src.join("a/b/q")).unwrap();
        symlink("a/b/q/../../foo/mundos", src.join("saves")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(3));
    }

    #[test]
    fn pasa_por_un_enlace_que_sale_y_vuelve_a_entrar() {
        // `ext` leaves the root and is skipped; `saves` crosses it without any `..` in its text,
        // but the copy has neither `ext` nor `otro`.
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("../otro", src.join("ext")).unwrap();
        symlink("ext/vuelta", src.join("saves")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(2)); // `s` y `saves`
        assert!(fs::symlink_metadata(dst.join("ext")).is_err());
    }

    #[test]
    fn pasa_por_un_enlace_a_la_carpeta_de_la_raiz() {
        // `arriba -> ..` resolves outside the root and is skipped; `saves` passes through it and
        // comes back in.
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("..", src.join("arriba")).unwrap();
        symlink("arriba/foo/mundos", src.join("saves")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(2));
        assert!(fs::symlink_metadata(dst.join("arriba")).is_err());
    }

    #[test]
    fn enlaces_simples_se_conservan() {
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("mundos", src.join("saves")).unwrap();
        symlink("../c", src.join("a/enlace")).unwrap();
        symlink(src.join("c"), src.join("abs")).unwrap();
        symlink(".", src.join("c/raiz")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(5));
        // Relative ones that do not leave the root keep their text.
        assert_eq!(
            fs::read_link(dst.join("saves")).unwrap(),
            Path::new("mundos")
        );
        assert_eq!(
            fs::read_link(dst.join("a/enlace")).unwrap(),
            Path::new("../c")
        );
    }

    #[test]
    fn enlace_fuera_de_la_raiz_se_omite() {
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("../otro", src.join("fuera")).unwrap();
        symlink("../../otro", src.join("a/fuera2")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(1)); // only `s`
        assert!(fs::symlink_metadata(dst.join("fuera")).is_err());
    }

    #[test]
    fn sube_tras_una_carpeta_que_no_se_copia() {
        // `backups/..` is the root at the origin, but `backups/` is not copied.
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("backups/../mundos", src.join("saves")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, true), Ok(2));
        assert_eq!(
            fs::read_link(dst.join("saves")).unwrap(),
            Path::new("mundos")
        );
    }

    #[test]
    fn enlace_a_lo_que_no_se_copia_se_omite() {
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("logs/latest.log", src.join("ultimo")).unwrap();
        symlink("../backups/w", src.join("a/copias")).unwrap();
        let mut warnings = Warnings::default();
        let entries = walk_tree(
            &src,
            &instance_filter(true),
            Links::KeepInside,
            &mut warnings,
        )
        .unwrap();
        assert!(!entries.iter().any(|e| e.rel == Path::new("ultimo")));
        assert!(!entries.iter().any(|e| e.rel == Path::new("a/copias")));
        for enlace in ["ultimo", "a/copias"] {
            assert!(
                warnings
                    .iter()
                    .any(|w| w.kind == "broken_symlink_skipped" && w.message.contains(enlace)),
                "{enlace}: {warnings:?}"
            );
        }
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, true), Ok(1)); // only `s`
        // Without the filter (`logs/` is copied) they are kept.
        let dst = tmp.path().join("shard/instances/foo-3/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(3));
    }

    #[test]
    fn java_con_enlaces_sobrevive_al_renombrado() {
        // The links are written to a temporary location that is then renamed.
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().join("shard"));
        let jdk = tmp.path().join("roxy/java/17");
        fs::create_dir_all(jdk.join("lib")).unwrap();
        fs::create_dir_all(jdk.join("bin")).unwrap();
        fs::write(jdk.join("lib/libjli.so"), b"x").unwrap();
        symlink("../lib/libjli.so", jdk.join("bin/rel")).unwrap();
        symlink(jdk.join("lib/libjli.so"), jdk.join("bin/abs")).unwrap();
        let mut warnings = Warnings::default();
        let entries = walk_tree(&jdk, &|_, _| true, Links::KeepInside, &mut warnings).unwrap();
        let shared = SharedWork {
            links: Vec::new(),
            java: vec![JavaJob {
                major: 17,
                src: jdk,
                entries,
            }],
        };
        let progress = Progress::new(EventBus::new(), 1);
        run_shared(&shared, &paths, &progress, &mut Done::default()).unwrap();
        let destino = paths.java_dir().join("17");
        for enlace in ["bin/rel", "bin/abs"] {
            assert_eq!(
                fs::read(destino.join(enlace)).unwrap(),
                b"x",
                "{enlace} debe resolverse tras el renombrado"
            );
        }
    }

    /// Internal links that may exist at the origin: they point to the root, to folders higher
    /// than themselves or to another link, or leave the root. This is what makes a later `..`
    /// go up from a place different from what the text says, or the text pass through a link
    /// that is not recreated.
    const PREVIOS: [(&str, &str); 8] = [
        ("r", "."),
        ("a/b/q", "../../c"),
        ("a/arriba", ".."),
        ("links/h", "../a"),
        ("c/m", "../mundos"),
        ("a/cadena", "b"),
        // They leave the root: the traversal skips them, but the texts that pass through them
        // (`ext/vuelta`, `arriba/foo/mundos`) still resolve at the origin.
        ("ext", "../otro"),
        ("arriba", ".."),
    ];

    /// Where the link under test is placed.
    const DONDE: [&str; 5] = ["l", "links/l", "a/b/l", "c/l", "a/l"];

    #[derive(Debug, Clone)]
    struct Caso {
        previos: Vec<bool>,
        donde: usize,
        /// An absolute target (from the root) or a relative one (from the link's folder).
        absoluto: bool,
        /// Whether it is traversed with `instance_filter`, which discards `backups/` and `logs/`.
        filtra: bool,
        /// Each number chooses a step of the walk that builds the text.
        pasos: Vec<usize>,
        profundidad_copia: usize,
    }

    fn casos() -> impl Strategy<Value = Caso> {
        (
            prop::collection::vec(any::<bool>(), PREVIOS.len()),
            0..DONDE.len(),
            any::<bool>(),
            any::<bool>(),
            prop::collection::vec(0usize..64, 0..7),
            0usize..3,
        )
            .prop_map(
                |(previos, donde, absoluto, filtra, pasos, profundidad_copia)| Caso {
                    previos,
                    donde,
                    absoluto,
                    filtra,
                    pasos,
                    profundidad_copia,
                },
            )
    }

    /// Text of a target that resolves: walks from `inicio` over the real disk, choosing at each
    /// step `..` or an entry of the folder it is in (following links, like the kernel), without
    /// going past `techo`. This yields `..` after links, climbs above the root and re-entries,
    /// which a random text almost never resolves.
    fn camina(inicio: &Path, techo: &Path, pasos: &[usize]) -> PathBuf {
        let mut texto = PathBuf::new();
        let mut actual = fs::canonicalize(inicio).unwrap();
        for paso in pasos {
            if !actual.is_dir() {
                break;
            }
            // `..` weighs double: it is what most resembles the cases of interest.
            let mut opciones = if actual == techo {
                Vec::new()
            } else {
                vec!["..".to_owned(); 2]
            };
            let mut nombres: Vec<String> = fs::read_dir(&actual)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            nombres.sort();
            for nombre in nombres {
                // Links weigh double: that is where the `..` sneak in.
                let es_enlace = fs::symlink_metadata(actual.join(&nombre))
                    .is_ok_and(|m| m.file_type().is_symlink());
                if es_enlace {
                    opciones.push(nombre.clone());
                }
                opciones.push(nombre);
            }
            if opciones.is_empty() {
                break;
            }
            let elegido = &opciones[paso % opciones.len()];
            texto.push(elegido);
            actual = fs::canonicalize(actual.join(elegido)).unwrap();
        }
        if texto.as_os_str().is_empty() {
            texto.push(".");
        }
        texto
    }

    /// What happened to the link under test.
    #[derive(Debug, PartialEq)]
    enum Destino {
        /// The traversal discarded it (broken, outside the root or to something that is not
        /// copied).
        Omitido,
        /// It was recreated with its original text.
        Conservado,
        /// It was recreated with another text.
        Reescrito,
    }

    /// Builds the case's origin, copies it and checks all its links.
    fn ejecuta(caso: &Caso) -> std::result::Result<Destino, String> {
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        for (previo, (rel, destino)) in caso.previos.iter().zip(PREVIOS) {
            if *previo {
                symlink(destino, src.join(rel)).unwrap();
            }
        }
        let donde = DONDE[caso.donde];
        let techo = fs::canonicalize(tmp.path()).unwrap();
        let inicio = if caso.absoluto {
            src.clone()
        } else {
            src.join(donde).parent().unwrap().to_path_buf()
        };
        let mut texto = camina(&inicio, &techo, &caso.pasos);
        if caso.absoluto {
            texto = src.join(texto);
        }
        symlink(&texto, src.join(donde)).unwrap();
        // The copy hangs from a path with another depth and other names; `foo` exists next to it
        // so that a link that escapes finds something.
        let mut dst = tmp.path().join("shard/instances/foo-2");
        for i in 0..caso.profundidad_copia {
            dst = dst.join(format!("n{i}"));
        }
        fs::create_dir_all(dst.join("foo/mundos")).unwrap();
        let dst = dst.join("game");
        copia_y_comprueba(&src, &dst, caso.filtra)?;
        Ok(match fs::read_link(dst.join(donde)) {
            Ok(t) if t == texto => Destino::Conservado,
            Ok(_) => Destino::Reescrito,
            Err(_) => Destino::Omitido,
        })
    }

    proptest! {
        #![proptest_config(config(1000))]

        /// Any link (relative or absolute, with `..` after other links or after what the filter
        /// discards) that the traversal accepts ends up, in the already renamed copy, in the same
        /// relative place as at the origin, and the copy has what was planned.
        #[test]
        fn enlaces_recreados_quedan_dentro(caso in casos()) {
            let res = ejecuta(&caso);
            prop_assert!(res.is_ok(), "{:?}: {:?}", caso, res);
        }
    }

    /// The previous property does not pass vacuously: with its seed, many cases recreate the
    /// link, and of those several keep the text and several rewrite it, also with the
    /// instance's filter.
    #[test]
    fn la_propiedad_ejercita_enlaces_conservados_y_reescritos() {
        let (conservados, reescritos) = (Cell::new(0), Cell::new(0));
        let filtrados = Cell::new(0);
        TestRunner::new(config(1000))
            .run(&casos(), |caso| {
                match ejecuta(&caso) {
                    Ok(Destino::Conservado) => conservados.set(conservados.get() + 1),
                    Ok(Destino::Reescrito) => {
                        reescritos.set(reescritos.get() + 1);
                        if caso.filtra {
                            filtrados.set(filtrados.get() + 1);
                        }
                    }
                    _ => {}
                }
                Ok(())
            })
            .unwrap();
        let (conservados, reescritos) = (conservados.get(), reescritos.get());
        assert!(conservados >= 100, "conservados: {conservados}");
        assert!(reescritos >= 300, "reescritos: {reescritos}");
        assert!(filtrados.get() >= 100, "con filtro: {}", filtrados.get());
    }
}

/// The copy never writes through a link at the destination. On a disk that does not
/// distinguish case (or accents), two entries of the origin can fall on the same name: if
/// the first is a link, the second must not follow it.
#[cfg(test)]
mod choques {
    use super::*;
    use crate::events::EventBus;

    /// Creates the link `link -> target`; `Err` if the system does not allow it (Windows
    /// without link permission).
    fn enlaza(target: &Path, link: &Path, es_dir: bool) -> io::Result<()> {
        #[cfg(unix)]
        {
            let _ = es_dir;
            std::os::unix::fs::symlink(target, link)
        }
        #[cfg(windows)]
        {
            if es_dir {
                std::os::windows::fs::symlink_dir(target, link)
            } else {
                std::os::windows::fs::symlink_file(target, link)
            }
        }
    }

    fn nombres(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// Another process links the same file in the meantime: the copy must not go through that
    /// link, which is the original.
    #[test]
    fn dos_a_la_vez_no_vacian_el_original() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("original");
        fs::write(&src, b"original").unwrap();
        for i in 0..2000 {
            let dst = tmp.path().join(format!("{i}"));
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                for _ in 0..2 {
                    s.spawn(|| {
                        start.wait();
                        link_or_copy(&src, &dst, 8).unwrap();
                    });
                }
            });
            assert_eq!(fs::read(&src).unwrap(), b"original", "round {i}");
            assert_eq!(fs::read(&dst).unwrap(), b"original", "round {i}");
        }
    }

    #[test]
    fn no_escribe_a_traves_de_un_enlace_que_ya_esta_en_el_destino() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("origen");
        fs::create_dir_all(src.join("x")).unwrap();
        fs::write(src.join("x/f.txt"), b"x").unwrap();
        fs::write(src.join("g.txt"), b"g").unwrap();
        let entries = walk_tree(
            &src,
            &|_, _| true,
            Links::KeepInside,
            &mut Warnings::default(),
        )
        .unwrap();
        let fuera = tmp.path().join("fuera");
        fs::create_dir(&fuera).unwrap();
        let progress = Progress::new(EventBus::new(), 1);
        // As if another entry of the origin had already left a link with the same name at the
        // destination (a folder and a file).
        for (nombre, es_dir) in [("x", true), ("g.txt", false)] {
            let game = tmp
                .path()
                .join(format!(".importando-{nombre}"))
                .join("game");
            fs::create_dir_all(&game).unwrap();
            let objetivo = if es_dir {
                fuera.clone()
            } else {
                fuera.join("g.txt")
            };
            if let Err(e) = enlaza(&objetivo, &game.join(nombre), es_dir) {
                eprintln!("no se pueden crear enlaces aquí ({e}); se omite");
                return;
            }
            let r = copy_entries(&src, &game, &entries, &progress);
            assert!(
                nombres(&fuera).is_empty(),
                "escribió fuera a través de {nombre}"
            );
            let err = r.expect_err("la copia debe fallar al chocar").to_string();
            assert!(err.contains("clash"), "{err}");
        }
    }

    /// The real collision: a Linux origin with `X -> .` and a folder `x/` copied to APFS. Here
    /// the origin cannot have both names, so `X` is added to the plan as the scan would leave
    /// it on Linux.
    #[cfg(target_os = "macos")]
    #[test]
    fn choque_por_mayusculas_no_sale_de_game() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("sonda")).unwrap();
        if !tmp.path().join("SONDA").exists() {
            eprintln!("este disco distingue mayúsculas; se omite");
            return;
        }
        let src = tmp.path().join("origen");
        fs::create_dir_all(src.join("m")).unwrap();
        fs::create_dir_all(src.join("x")).unwrap();
        fs::write(src.join("x/f.txt"), b"x").unwrap();
        std::os::unix::fs::symlink("../m", src.join("x/l")).unwrap();
        let mut entries = walk_tree(
            &src,
            &|_, _| true,
            Links::KeepInside,
            &mut Warnings::default(),
        )
        .unwrap();
        assert!(entries.iter().any(|e| e.rel == Path::new("x/l")));
        entries.insert(
            0,
            Entry {
                rel: "X".into(),
                kind: Kind::Symlink { target: ".".into() },
                size: 0,
            },
        );
        let oculta = tmp.path().join(".importando-1-2-3");
        let game = oculta.join("game");
        let progress = Progress::new(EventBus::new(), 1);
        let r = copy_entries(&src, &game, &entries, &progress);
        // Nothing lands in `game/` through `X`, and no `l -> ../m` remains that would resolve
        // outside `game/`.
        assert_eq!(nombres(&oculta), ["game"]);
        assert!(fs::symlink_metadata(game.join("f.txt")).is_err());
        assert!(fs::symlink_metadata(game.join("l")).is_err());
        let err = r.expect_err("la copia debe fallar al chocar").to_string();
        assert!(err.contains("clash"), "{err}");
    }
}
