//! Importer for Prism Launcher, PolyMC and MultiMC instances.
//!
//! Read-only on the origin. From each instance only `instance.cfg`, `mmc-pack.json` and the
//! game folder (`.minecraft/` or `minecraft/`) are opened. `accounts.json` (accounts and
//! tokens), which lives in the root, is never opened. Of the launcher's own settings
//! (`prismlauncher.cfg`, `polymc.cfg` or `multimc.cfg`) only the `InstanceDir` line is kept:
//! the folder of the instances, when the user moved it.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::common::{
    MAX_META_BYTES, Progress, Tree, alloc_id, copy_tree, guard_overlap, read_capped, split_jvm_args,
};
use super::roxy::not_read;
use crate::fsutil::{blocking, now_secs};
use crate::instance::{
    BackupSettings, GameVersion, INSTANCE_SCHEMA, ImportedFrom, Instance, JavaSettings, LoaderKind,
    Staging, WindowSettings, slugify,
};
use crate::launcher::Core;
use crate::notice::{self, Notice, Warnings};
use crate::{Error, Result};

/// Value of `imported_from.kind` for instances that come from Prism/MultiMC.
pub const IMPORT_KIND: &str = "prism";

// ---------------------------------------------------------------------------
// Inspection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct PrismInstanceInfo {
    /// Carpeta de la instancia.
    pub dir: PathBuf,
    /// Nombre de la carpeta.
    pub folder: String,
    pub name: String,
    pub icon_key: Option<String>,
    pub game: Option<GameVersion>,
    /// `.minecraft/` o `minecraft/` dentro de la instancia.
    pub game_dir: Option<PathBuf>,
    /// Only if the instance overrides the memory (`OverrideMemory`).
    pub memory_mb: Option<u32>,
    /// Only if it overrides the Java arguments (`OverrideJavaArgs`), without -Xmx/-Xms.
    pub jvm_args: Option<Vec<String>>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fullscreen: bool,
    /// Image of the instance, already checked.
    pub icon: Option<PathBuf>,
    pub last_played: Option<i64>,
    pub playtime_seconds: u64,
    /// `Some` = it cannot be imported, with the reason.
    pub unusable_reason: Option<String>,
    /// The same reason with its stable type (so the UI can translate it).
    pub unusable_notice: Option<Notice>,
    /// It cannot be imported because something of it could not be read: once fixed, it can.
    #[serde(skip)]
    pub unread: Option<io::ErrorKind>,
    /// What of it cannot be brought, said if it is imported.
    #[serde(skip)]
    pub(super) notes: Vec<Notice>,
    /// Folder where the launcher keeps the files its instances share. The links to them in the
    /// game folder are copied as the file.
    #[serde(skip)]
    pub(super) shared_files: Option<PathBuf>,
}

impl PrismInstanceInfo {
    /// The instance in `dir`, of which nothing has been read yet.
    pub(super) fn new(dir: &Path, folder: &str) -> Self {
        Self {
            dir: dir.to_path_buf(),
            folder: folder.to_owned(),
            name: folder.to_owned(),
            icon_key: None,
            game: None,
            game_dir: None,
            memory_mb: None,
            jvm_args: None,
            width: None,
            height: None,
            fullscreen: false,
            icon: None,
            last_played: None,
            playtime_seconds: 0,
            unusable_reason: None,
            unusable_notice: None,
            unread: None,
            notes: Vec::new(),
            shared_files: None,
        }
    }

    /// It cannot be imported because of `why`, unless there was already a reason.
    pub(super) fn unusable(&mut self, why: Notice) {
        if self.unusable_notice.is_none() {
            self.unusable_reason = Some(why.message.clone());
            self.unusable_notice = Some(why);
        }
    }

    /// [`Self::unusable`], because reading it gave `e`.
    pub(super) fn unreadable(&mut self, why: Notice, e: &io::Error) {
        self.unusable(why);
        self.unread.get_or_insert(e.kind());
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PrismInfo {
    pub path: PathBuf,
    /// `true` if `path` is a Prism/MultiMC root (or its `instances` folder); `false` if it is a
    /// single instance.
    pub is_root: bool,
    pub instances: Vec<PrismInstanceInfo>,
    #[serde(flatten)]
    pub warnings: Warnings,
}

/// Examines a single instance (with `instance.cfg` and `mmc-pack.json`) or a Prism/MultiMC
/// root (with `instances/`).
pub async fn inspect_prism(path: &Path) -> Result<PrismInfo> {
    let path = path.to_path_buf();
    blocking(move || inspect(&path)).await
}

fn inspect(path: &Path) -> Result<PrismInfo> {
    let meta = fs::metadata(path).map_err(|e| Error::io(path, e))?;
    if !meta.is_dir() {
        return Err(Error::InvalidPath(format!(
            "{} is not a folder",
            path.display()
        )));
    }
    let mut warnings = Warnings::default();
    if path.join("instance.cfg").is_file() {
        let folder = folder_name(path);
        return Ok(PrismInfo {
            path: path.to_path_buf(),
            is_root: false,
            instances: vec![read_instance(path, &folder)],
            warnings,
        });
    }
    // Launcher root (its `InstanceDir`, `instances/` by default) or the instances folder
    // itself.
    let list_dir = instances_dir(path).unwrap_or_else(|| path.to_path_buf());
    // `_LAUNCHER_TEMP`, `.tmp`…: the launcher's own folders.
    let names = instance_folders(&list_dir, "instance.cfg", b"._", &mut warnings)?;
    let left_out = left_out(path, &list_dir, &warnings);
    let mut instances = Vec::new();
    for name in names {
        let dir = list_dir.join(&name);
        match look_in(&dir, &name, "instance.cfg", read_instance) {
            Some(info) => instances.push(info),
            None => warnings.push(notice::prism_no_instance_cfg(&name)),
        }
    }
    // With some left out, the report is what says which.
    if !left_out {
        some_open(&instances)?;
    }
    if instances.is_empty() && !left_out {
        return Err(Error::InvalidInput(format!(
            "{} is neither an instance nor a Prism/MultiMC root (no instance.cfg or instances/)",
            path.display()
        )));
    }
    Ok(PrismInfo {
        path: path.to_path_buf(),
        is_root: true,
        instances,
        warnings,
    })
}

/// Folders of the system at the root of a disk, which nobody else can open.
const SYSTEM_DIRS: [&str; 3] = ["lost+found", "System Volume Information", "$RECYCLE.BIN"];

/// The instance in `dir`, if its `file` is there. One whose folder cannot be opened is an instance
/// that cannot be imported.
pub(super) fn look_in(
    dir: &Path,
    folder: &str,
    file: &str,
    read: fn(&Path, &str) -> PrismInstanceInfo,
) -> Option<PrismInstanceInfo> {
    match fs::metadata(dir.join(file)) {
        Ok(m) => m.is_file().then(|| read(dir, folder)),
        Err(_) if SYSTEM_DIRS.iter().any(|d| folder.eq_ignore_ascii_case(d)) => None,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let mut info = PrismInstanceInfo::new(dir, folder);
            info.unreadable(notice::unreadable_skipped(dir.display()), &e);
            Some(info)
        }
        Err(_) => None,
    }
}

/// Folders that cannot be opened do not say which launcher they are from: with nothing else, the
/// first one is the error.
pub(super) fn some_open(instances: &[PrismInstanceInfo]) -> Result<()> {
    let shut = |i: &PrismInstanceInfo| {
        let why = i.unusable_notice.as_ref();
        why.is_some_and(|n| n.kind == "unreadable_skipped")
    };
    match instances.first() {
        Some(first) if instances.iter().all(shut) => Err(Error::io(
            &first.dir,
            first
                .unread
                .unwrap_or(io::ErrorKind::PermissionDenied)
                .into(),
        )),
        _ => Ok(()),
    }
}

/// Names of the folders in `list_dir` that are read as instances; `internal` are the first
/// characters of the ones that are the launcher's own. What is not read but has an instance behind
/// (its `meta_file`) is said in `warnings`, or deleting the other launcher could lose its worlds.
pub(super) fn instance_folders(
    list_dir: &Path,
    meta_file: &str,
    internal: &[u8],
    warnings: &mut Warnings,
) -> Result<Vec<String>> {
    let mut entries = fs::read_dir(list_dir)
        .and_then(Iterator::collect::<io::Result<Vec<_>>>)
        .map_err(|e| Error::io(list_dir, e))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    let list = fs::canonicalize(list_dir).unwrap_or_else(|_| list_dir.to_path_buf());
    let mut names = Vec::new();
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
        if kind.is_symlink() {
            warnings.extend(skipped_link(&path, meta_file, &list));
        } else if kind.is_dir() {
            let name = entry.file_name();
            let first = name.as_encoded_bytes().first();
            match name.to_str() {
                Some(n) if !first.is_some_and(|c| internal.contains(c)) => names.push(n.to_owned()),
                _ if path.join(meta_file).is_file() => {
                    warnings.push(notice::invalid_name_skipped(path.display()));
                }
                _ => {}
            }
        }
    }
    Ok(names)
}

/// Whether what [`instance_folders`] said in `warnings` tells of an instance of a launcher. In a
/// `path` that is not a launcher's root (its own `list_dir`), a link that cannot be followed does
/// not: any folder can have one.
pub(super) fn left_out(path: &Path, list_dir: &Path, warnings: &Warnings) -> bool {
    warnings
        .iter()
        .any(|w| list_dir != path || matches!(w.kind, "symlink_skipped" | "invalid_name_skipped"))
}

/// What to say of a link in the folder of the instances, which is not followed. Nothing if there is
/// no instance behind it, or if it leads to another entry of `list` itself.
fn skipped_link(path: &Path, meta_file: &str, list: &Path) -> Option<Notice> {
    match fs::canonicalize(path) {
        Ok(target) if target.parent() == Some(list) || !target.is_dir() => None,
        Ok(target) => match target.join(meta_file).try_exists() {
            Ok(found) => found.then(|| notice::symlink_skipped(path.display())),
            Err(_) => Some(notice::unreadable_skipped(path.display())),
        },
        // The disk it leads to may only be unplugged.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let target = fs::read_link(path).unwrap_or_default();
            Some(notice::broken_symlink_skipped(
                path.display(),
                target.display(),
            ))
        }
        Err(_) => Some(notice::unreadable_skipped(path.display())),
    }
}

/// Settings files of Prism Launcher, PolyMC and MultiMC, in a data root.
const LAUNCHER_CFGS: [&str; 3] = ["prismlauncher.cfg", "polymc.cfg", "multimc.cfg"];

/// Folder of the instances of the launcher root `root`: the `InstanceDir` of its settings
/// (relative to the root, or absolute) or `instances/`. `None` if `root` is not a launcher
/// root (no settings file and no `instances/`).
fn instances_dir(root: &Path) -> Option<PathBuf> {
    let cfg = LAUNCHER_CFGS
        .iter()
        .map(|n| root.join(n))
        .find(|p| p.is_file());
    let configured = cfg
        .as_ref()
        .and_then(|p| read_capped(p, MAX_META_BYTES).ok())
        .and_then(|bytes| instance_dir_setting(&String::from_utf8_lossy(&bytes)))
        .map(|dir| root.join(dir));
    configured.or_else(|| {
        let default = root.join("instances");
        (cfg.is_some() || default.is_dir()).then_some(default)
    })
}

/// Value of `InstanceDir` in the launcher's settings, unescaped. Only that line is looked at:
/// the file can hold a proxy password or API keys, which are not kept.
fn instance_dir_setting(text: &str) -> Option<String> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|l| l.trim().split_once('='))
        .find(|(k, _)| k.trim() == "InstanceDir")
        .map(|(_, v)| ini_value(v))
        .filter(|v| !v.is_empty())
}

/// Data folders of Prism Launcher, PolyMC and MultiMC on this machine (native and, on Linux,
/// Flatpak) that hold instances, in the order they are looked for.
pub fn detect_roots() -> Vec<PathBuf> {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    let data = crate::paths::host_data_dir();
    detect_roots_in(home.as_deref(), data.as_deref())
}

fn detect_roots_in(home: Option<&Path>, data: Option<&Path>) -> Vec<PathBuf> {
    candidate_roots(home, data)
        .into_iter()
        .filter(|p| instances_dir(p).is_some_and(|d| d.is_dir()))
        .collect()
}

/// Where each launcher keeps its data by default. Portable builds (MultiMC on Windows and
/// macOS, Prism portable) keep it next to the program and are not looked for.
fn candidate_roots(home: Option<&Path>, data: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(data) = data {
        out.push(data.join("PrismLauncher"));
        out.push(data.join("PolyMC"));
        if cfg!(target_os = "linux") {
            out.push(data.join("multimc"));
        }
    }
    // Flatpak keeps each app's data in `~/.var/app/<id>/data`, whether the app was installed
    // for the user or for the whole system.
    if cfg!(target_os = "linux")
        && let Some(home) = home
    {
        let apps = home.join(".var/app");
        out.push(apps.join("org.prismlauncher.PrismLauncher/data/PrismLauncher"));
        out.push(apps.join("org.polymc.PolyMC/data/PolyMC"));
    }
    out
}

pub(super) fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The file with the version and the loader of an instance.
const PACK: &str = "mmc-pack.json";

/// `mmc-pack.json`: only the components.
#[derive(Debug, Default, Deserialize)]
struct Pack {
    #[serde(default)]
    components: Vec<Component>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Component {
    uid: String,
    version: Option<String>,
}

fn read_instance(dir: &Path, folder: &str) -> PrismInstanceInfo {
    let mut info = PrismInstanceInfo::new(dir, folder);

    match read_capped(&dir.join("instance.cfg"), MAX_META_BYTES) {
        Ok(bytes) => apply_cfg(&mut info, &parse_ini(&String::from_utf8_lossy(&bytes))),
        Err(e) => info.unreadable(notice::instance_file_unreadable("instance.cfg", &e), &e),
    }

    match read_capped(&dir.join(PACK), MAX_META_BYTES) {
        Ok(bytes) => match serde_json::from_slice::<Pack>(&bytes) {
            Ok(pack) => match game_from_components(&pack.components) {
                Some(game) => info.game = Some(game),
                None => info.unusable(notice::instance_no_minecraft(PACK)),
            },
            Err(e) => info.unusable(notice::instance_file_invalid(PACK, e)),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            info.unusable(notice::instance_file_missing(PACK));
        }
        Err(e) => info.unreadable(notice::instance_file_unreadable(PACK, &e), &e),
    }

    info.game_dir = [".minecraft", "minecraft"]
        .into_iter()
        .map(|n| dir.join(n))
        .find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()));
    info
}

/// `key=value` pairs of an `instance.cfg` (Qt INI). The keys are lowercased; the sections
/// are ignored.
fn parse_ini(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#', '[']) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        map.insert(key.trim().to_ascii_lowercase(), ini_value(value));
    }
    map
}

/// A value as Qt writes it: maybe between quotes, with `\"` and `\\` inside.
fn ini_value(value: &str) -> String {
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(&next @ ('"' | '\\')) if c == '\\' => {
                out.push(next);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

fn apply_cfg(info: &mut PrismInstanceInfo, cfg: &HashMap<String, String>) {
    let text = |k: &str| cfg.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    let flag = |k: &str| text(k).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let number = |k: &str| text(k).and_then(|v| v.parse::<u64>().ok());

    if let Some(name) = text("name") {
        info.name = name.to_owned();
    }
    info.icon_key = text("iconkey").map(str::to_owned);
    // Without `OverrideMemory` Prism's global memory rules, which is not read.
    if flag("overridememory") {
        info.memory_mb = number("maxmemalloc")
            .and_then(|m| u32::try_from(m).ok())
            .filter(|m| *m > 0);
    }
    if flag("overridejavaargs") {
        info.jvm_args = text("jvmargs").and_then(split_jvm_args);
    }
    if flag("overridewindow") {
        info.width = number("minecraftwinwidth")
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        info.height = number("minecraftwinheight")
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
    }
    // `lastLaunchTime` is in milliseconds; `totalTimePlayed`, in seconds.
    info.last_played = number("lastlaunchtime")
        .map(|ms| (ms / 1000) as i64)
        .filter(|t| *t > 0);
    info.playtime_seconds = number("totaltimeplayed").unwrap_or(0);
    // `JavaPath` is ignored on purpose: it points to a Java on that machine.
}

fn game_from_components(components: &[Component]) -> Option<GameVersion> {
    let version = |uid: &str| {
        components
            .iter()
            .find(|c| c.uid == uid)
            .map(|c| c.version.clone().filter(|v| !v.is_empty()))
    };
    let mc = version("net.minecraft")??;
    let (loader, loader_version) = [
        ("net.fabricmc.fabric-loader", LoaderKind::Fabric),
        ("org.quiltmc.quilt-loader", LoaderKind::Quilt),
        ("net.neoforged", LoaderKind::NeoForge),
        ("net.minecraftforge", LoaderKind::Forge),
    ]
    .into_iter()
    .find_map(|(uid, kind)| version(uid).map(|v| (kind, v)))
    .unwrap_or((LoaderKind::Vanilla, None));
    let mut game = GameVersion {
        mc,
        loader,
        loader_version,
        extra: Default::default(),
    };
    // A hand-edited `mmc-pack.json` can combine a loader and a Minecraft that do not match
    // (NeoForge 21.1.77 with 1.21.4): the loader version is discarded and the most recent one
    // remains.
    if crate::loader::check_game(&game).is_err() {
        game.loader_version = None;
    }
    Some(game)
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct PrismImport {
    /// Single instance or Prism/MultiMC root.
    pub source: PathBuf,
    /// Instances to import, by name or by folder (case-insensitive); empty = all.
    pub instances: Vec<String>,
    /// Only computes the plan.
    pub dry_run: bool,
    /// Reimports even if the instance had already been imported (with a new id).
    pub force: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrismPlanned {
    pub source_dir: PathBuf,
    pub folder: String,
    pub name: String,
    /// Id it will have (or already has, if it is skipped because it is imported).
    pub new_id: String,
    pub game: Option<GameVersion>,
    pub files: u64,
    pub bytes: u64,
    /// `Some` = it is not imported, with the reason.
    pub skipped_reason: Option<String>,
    /// The same reason with its stable type (so the UI can translate it).
    pub skipped_notice: Option<Notice>,
}

impl PrismPlanned {
    /// It is not imported, because of `why`.
    fn skip(&mut self, why: Notice) {
        self.skipped_reason = Some(why.message.clone());
        self.skipped_notice = Some(why);
    }
}

#[derive(Debug, Serialize)]
pub struct PrismReport {
    pub instances: Vec<PrismPlanned>,
    /// New ids of the imported instances.
    pub imported: Vec<String>,
    pub copied_files: u64,
    #[serde(flatten)]
    pub warnings: Warnings,
    /// The first error, if something did not come in; the rest did. Each instance that did not says
    /// why.
    #[serde(skip)]
    pub failed: Option<Error>,
}

/// A launcher whose instances this importer brings in: Prism and its forks, or one that reads its
/// own files into the same shape (`super::atlauncher`, `curseforge` and `modrinth`).
#[derive(Clone, Copy)]
pub(crate) struct Source {
    /// `imported_from.kind` of its instances.
    pub kind: &'static str,
    /// Reads a root or a single instance.
    pub inspect: fn(&Path) -> Result<PrismInfo>,
    /// Entries at the top of the game folder that belong to the launcher, not to the game.
    pub skip: &'static [&'static str],
}

const PRISM: Source = Source {
    kind: IMPORT_KIND,
    inspect,
    skip: &[],
};

struct InstWork {
    kind: &'static str,
    info: PrismInstanceInfo,
    new_id: String,
    /// Slug of the name, from which `new_id` came (`base` or `base-N`).
    base: String,
    original_id: String,
    tree: Tree,
}

impl Core {
    /// Imports Prism/MultiMC instances (copies the game as is). It is idempotent: those
    /// already imported are skipped unless `force`.
    pub async fn import_prism(&self, opts: &PrismImport) -> Result<PrismReport> {
        self.import_instances(PRISM, opts).await
    }

    /// Imports the instances of `from`.
    pub(crate) async fn import_instances(
        &self,
        from: Source,
        opts: &PrismImport,
    ) -> Result<PrismReport> {
        let _lock = (!opts.dry_run).then(|| self.lock_import()).transpose()?;
        let existing = self.imported_ids(from.kind).await?;
        let (job, paths) = (opts.clone(), self.paths().clone());
        let (mut report, work) = blocking(move || plan(&job, &paths, &existing, from)).await?;
        if opts.dry_run {
            return Ok(report);
        }

        let total = work.iter().map(|w| w.tree.files).sum();
        let progress = Arc::new(Progress::new(self.inner.events.clone(), total));
        // Without room the next ones would only be copied to be thrown away.
        let mut no_room = None;
        for iw in work {
            let result = match &no_room {
                Some(why) => Err(Notice::clone(why)),
                None => self
                    .import_prism_instance(&iw, &progress)
                    .await
                    .map_err(|e| {
                        let why = notice::import_error(&e);
                        if matches!(e.cause(), Some("disk_full" | "quota")) {
                            no_room = Some(why.clone());
                            report.failed = Some(e);
                        } else {
                            report.failed.get_or_insert(e);
                        }
                        why
                    }),
            };
            let planned = report
                .instances
                .iter_mut()
                .find(|p| p.skipped_reason.is_none() && p.source_dir == iw.info.dir);
            match result {
                Ok((id, copied, note)) => {
                    report.copied_files += copied;
                    report.warnings.extend(note);
                    // The id may differ from the planned one if another took it in the meantime.
                    if let Some(p) = planned {
                        p.new_id.clone_from(&id);
                    }
                    report.imported.push(id);
                }
                Err(why) => {
                    if let Some(p) = planned {
                        p.skip(why);
                    }
                }
            }
        }
        let result = report.failed.take().map_or(Ok(()), Err);
        progress.finish(&result);
        report.failed = result.err();
        Ok(report)
    }

    /// Copies the instance to a hidden folder and places it with the planned id (or the next
    /// free one); returns its id, the files copied and what was left out. If it is cut or fails
    /// halfway, no folder that takes up the id remains. On failure it deletes the hidden one, which
    /// is only its own.
    async fn import_prism_instance(
        &self,
        iw: &InstWork,
        progress: &Arc<Progress>,
    ) -> Result<(String, u64, Option<Notice>)> {
        let staged = self.import_staging_dir().await?;
        let result = self
            .import_prism_instance_inner(iw, progress, &staged)
            .await;
        if result.is_err() {
            staged.discard().await;
        }
        result
    }

    async fn import_prism_instance_inner(
        &self,
        iw: &InstWork,
        progress: &Arc<Progress>,
        staged: &Staging,
    ) -> Result<(String, u64, Option<Notice>)> {
        let game_dst = staged.join("game");
        let copied = match &iw.info.game_dir {
            Some(src) => {
                let (src, tree, dst, prog) = (
                    src.clone(),
                    iw.tree.clone(),
                    game_dst.clone(),
                    progress.clone(),
                );
                blocking(move || copy_tree(&src, &dst, &tree, &prog)).await?
            }
            None => {
                tokio::fs::create_dir_all(&game_dst)
                    .await
                    .map_err(|e| Error::io(&game_dst, e))?;
                0
            }
        };

        let info = &iw.info;
        let no_icon = match &info.icon {
            Some(icon) => tokio::fs::copy(icon, staged.join("icon.png")).await.err(),
            None => None,
        };
        let instance = Instance {
            schema: INSTANCE_SCHEMA,
            id: String::new(),
            name: info.name.clone(),
            game: info.game.clone().ok_or_else(|| {
                Error::InvalidInput(format!("{}: no Minecraft version", info.folder))
            })?,
            created_at: now_secs(),
            last_played: info.last_played,
            playtime_seconds: info.playtime_seconds,
            java: JavaSettings {
                path: None,
                memory_mb: info.memory_mb,
                jvm_args: info.jvm_args.clone(),
                extra: Default::default(),
            },
            window: WindowSettings {
                width: info.width,
                height: info.height,
                fullscreen: info.fullscreen,
                extra: Default::default(),
            },
            backups: BackupSettings::default(),
            dev_console: false,
            imported_from: Some(ImportedFrom {
                kind: iw.kind.to_owned(),
                original_id: iw.original_id.clone(),
                folder: None,
                extra: Default::default(),
            }),
            extra: Default::default(),
        };
        let instance = self
            .place_imported(staged, &iw.new_id, &iw.base, instance)
            .await?;
        let note = no_icon.map(|e| notice::icon_copy_failed(&instance.id, e));
        Ok((instance.id, copied, note))
    }
}

fn plan(
    opts: &PrismImport,
    paths: &crate::paths::Paths,
    existing: &HashMap<String, String>,
    from: Source,
) -> Result<(PrismReport, Vec<InstWork>)> {
    let source = fs::canonicalize(&opts.source).map_err(|e| Error::io(&opts.source, e))?;
    guard_overlap(&source, paths.root())?;
    let info = (from.inspect)(&source)?;
    // `InstanceDir` can put the instances anywhere, Shard's data folder included.
    // One that is not going to be copied may not even have a folder.
    for i in info
        .instances
        .iter()
        .filter(|i| i.unusable_notice.is_none())
    {
        guard_overlap(&i.dir, paths.root())?;
    }

    // Selection by name or folder; anything that does not match is an error.
    let wanted: Vec<String> = opts
        .instances
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let matches =
        |i: &PrismInstanceInfo, w: &str| i.name.to_lowercase() == w || i.folder.to_lowercase() == w;
    if let Some(missing) = opts
        .instances
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .find(|s| {
            let w = s.to_lowercase();
            !info.instances.iter().any(|i| matches(i, &w))
        })
    {
        let available: Vec<_> = info.instances.iter().map(|i| i.name.as_str()).collect();
        return Err(Error::InvalidInput(format!(
            "no instance {missing:?} in {} (available: {})",
            source.display(),
            available.join(", ")
        )));
    }

    let mut report = PrismReport {
        instances: Vec::new(),
        imported: Vec::new(),
        copied_files: 0,
        warnings: info.warnings.clone(),
        failed: None,
    };
    let mut work = Vec::new();
    let mut reserved = HashSet::new();

    for inst in info.instances {
        if !wanted.is_empty() && !wanted.iter().any(|w| matches(&inst, w)) {
            continue;
        }
        let original_id = fs::canonicalize(&inst.dir)
            .unwrap_or_else(|_| inst.dir.clone())
            .display()
            .to_string();
        let mut planned = PrismPlanned {
            source_dir: inst.dir.clone(),
            folder: inst.folder.clone(),
            name: inst.name.clone(),
            new_id: String::new(),
            game: inst.game.clone(),
            files: 0,
            bytes: 0,
            skipped_reason: inst.unusable_reason.clone(),
            skipped_notice: inst.unusable_notice.clone(),
        };
        if let Some(kind) = inst.unread {
            report
                .failed
                .get_or_insert(Error::io(&inst.dir, kind.into()));
        }
        if planned.skipped_reason.is_none()
            && !opts.force
            && let Some(id) = existing.get(&original_id)
        {
            planned.new_id = id.clone();
            planned.skip(notice::already_imported(id));
        }
        if planned.skipped_reason.is_some() {
            report.instances.push(planned);
            continue;
        }

        let mut tree = Tree::default();
        let mut read = || {
            match &inst.game_dir {
                Some(dir) => {
                    let shared = inst.shared_files.as_deref();
                    add_game_dir(&mut tree, dir, from.skip, shared, &mut report.warnings)
                        .map_err(|e| Error::io(unreadable_dir(dir).unwrap_or(dir.clone()), e))?;
                }
                None => report
                    .warnings
                    .push(notice::prism_no_game_dir(&inst.folder)),
            }
            alloc_id(paths, &inst.name, &mut reserved)
        };
        planned.new_id = match read() {
            Ok(id) => id,
            // Only this one is left out.
            Err(e) => {
                planned.skip(not_read(&e));
                report.instances.push(planned);
                report.failed.get_or_insert(e);
                continue;
            }
        };
        report.warnings.extend(inst.notes.iter().cloned());
        planned.files = tree.files;
        planned.bytes = tree.bytes;
        work.push(InstWork {
            kind: from.kind,
            new_id: planned.new_id.clone(),
            base: slugify(&inst.name),
            original_id,
            info: inst,
            tree,
        });
        report.instances.push(planned);
    }
    Ok((report, work))
}

/// The first folder in `dir`, itself included, that cannot be listed.
fn unreadable_dir(dir: &Path) -> Option<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Some(dir.to_path_buf());
    };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .find_map(|e| unreadable_dir(&e.path()))
}

/// The game folder whole, without the top entries in `skip`. Of the links in it, only the ones to
/// a file in `shared` are followed.
fn add_game_dir(
    tree: &mut Tree,
    dir: &Path,
    skip: &[&str],
    shared: Option<&Path>,
    warnings: &mut Warnings,
) -> io::Result<()> {
    let shared = shared.and_then(|s| fs::canonicalize(s).ok());
    if skip.is_empty() && shared.is_none() {
        return tree.add_dir(dir, Path::new(""), warnings);
    }
    let mut names: Vec<OsString> = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<io::Result<_>>()?;
    names.sort();
    for name in names {
        if skip.iter().any(|s| name.to_str() == Some(s)) {
            continue;
        }
        match shared
            .as_deref()
            .and_then(|s| shared_file(&dir.join(&name), s))
        {
            Some(size) => tree.push_file(name.into(), size),
            None => {
                tree.add_path(dir, Path::new(&name), warnings)?;
            }
        }
    }
    Ok(())
}

/// Size of the file the link `path` leads to, if it is in the folder `shared`.
fn shared_file(path: &Path, shared: &Path) -> Option<u64> {
    if !fs::symlink_metadata(path).ok()?.is_symlink() {
        return None;
    }
    let target = fs::canonicalize(path).ok()?;
    let meta = fs::metadata(&target).ok()?;
    (target.starts_with(shared) && meta.is_file()).then_some(meta.len())
}

/// `fuzz_json_red`: a Prism/MultiMC `mmc-pack.json` and `instance.cfg` (the same text read
/// both ways). The game that comes out of the components always passes `check_game`, the
/// INI keys are lowercase and the window and memory figures are not zero.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    use crate::json_red::{acotado, leer};

    if let Some(pack) = leer::<Pack>(bytes, "mmc-pack.json")
        && let Some(game) = game_from_components(&pack.components)
    {
        assert!(
            crate::loader::check_game(&game).is_ok(),
            "juego que no pasa check_game: {game:?}"
        );
    }
    let cfg = parse_ini(&String::from_utf8_lossy(bytes));
    for (k, v) in &cfg {
        assert_eq!(*k, k.to_ascii_lowercase(), "clave sin pasar a minúsculas");
        assert!(!k.contains('='), "clave con `=`: {k:?}");
        acotado(v, bytes, "valor del INI");
    }
    let mut info = PrismInstanceInfo::new(Path::new(""), "");
    apply_cfg(&mut info, &cfg);
    assert!(info.memory_mb != Some(0) && info.width != Some(0) && info.height != Some(0));
    assert!(info.last_played.is_none_or(|t| t > 0));
    assert!(
        info.jvm_args
            .iter()
            .flatten()
            .all(|a| !a.starts_with("-Xmx") && !a.starts_with("-Xms")),
        "quedó un -Xmx/-Xms"
    );
}

#[cfg(test)]
mod no_pisa {
    //! An import only writes (and only deletes) in the folder it reserved itself. The plan is
    //! computed before copying and the copy can take minutes: in the meantime the user can
    //! create an instance with the id the plan had planned.

    use std::collections::BTreeMap;

    use proptest::prelude::*;

    use super::*;
    use crate::Options;
    use crate::instance::NewInstance;
    use crate::proptest_util::config;
    use crate::secrets::MemoryStore;

    fn escribir(path: &Path, contenido: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contenido).unwrap();
    }

    /// Prism origin with one instance per folder; each with one mod.
    fn origen(raiz: &Path, carpetas: &[&str]) {
        for c in carpetas {
            let dir = raiz.join("instances").join(c);
            escribir(&dir.join("instance.cfg"), &format!("name={c}\n"));
            escribir(
                &dir.join("mmc-pack.json"),
                r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}],"formatVersion":1}"#,
            );
            escribir(&dir.join(".minecraft/mods/a.jar"), "a");
            escribir(&dir.join(".minecraft/options.txt"), "fov:70");
        }
    }

    async fn abrir(dir: &Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap()
    }

    fn game() -> GameVersion {
        GameVersion {
            mc: "1.21".into(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        }
    }

    fn run<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f)
    }

    /// Cut while it copies, the import closes its task and places nothing.
    #[tokio::test]
    async fn a_dropped_import_closes_its_task() {
        use crate::testutil::{closes, drop_at_first_progress, vaciar};
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join("origen"), tmp.path().join("data"));
        origen(&src, &["uno"]);
        for i in 0..100 {
            escribir(
                &src.join(format!("instances/uno/.minecraft/config/{i}.txt")),
                "x",
            );
        }
        let core = abrir(&data).await;
        let opts = PrismImport {
            source: src,
            ..Default::default()
        };

        let events = drop_at_first_progress(&core, core.import_prism(&opts)).await;
        assert_eq!(closes(&events), [(false, None)]);
        assert!(core.list_instances().await.unwrap().is_empty());

        let mut rx = core.subscribe();
        core.import_prism(&opts).await.unwrap();
        assert_eq!(closes(&vaciar(&mut rx)), [(true, None)]);
    }

    /// Plan made; then the user creates instances with `nombres` (with its own mark in
    /// `game/`); then the import is run with the old plan. With `rompe`, the last instance is
    /// missing a file that the plan took for granted, so its copy fails.
    ///
    /// Checks that the user's instances do not change, that the resulting ids are not repeated
    /// and that each imported one exists with its content.
    async fn caso(carpetas: &[&str], nombres: &[String], rompe: bool) -> Result<(), String> {
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join("origen"), tmp.path().join("data"));
        origen(&src, carpetas);
        let core = abrir(&data).await;

        let opts = PrismImport {
            source: src.clone(),
            instances: Vec::new(),
            force: false,
            dry_run: false,
        };
        let (job, paths) = (opts.clone(), core.paths().clone());
        let (_, work) = blocking(move || plan(&job, &paths, &HashMap::new(), PRISM))
            .await
            .unwrap();
        if rompe {
            let ultima = work.last().unwrap();
            fs::remove_file(ultima.info.game_dir.as_ref().unwrap().join("mods/a.jar")).unwrap();
        }

        // What the user creates in the meantime.
        let mut suyas: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for n in nombres {
            let i = core
                .create_instance(NewInstance {
                    name: n.clone(),
                    game: game(),
                })
                .await
                .unwrap();
            escribir(
                &core.instance_dir(&i.id).unwrap().join("game/marca.txt"),
                &i.id,
            );
            let json = fs::read(core.instance_dir(&i.id).unwrap().join("instance.json")).unwrap();
            suyas.insert(i.id, json);
        }

        let progress = Arc::new(Progress::new(core.inner.events.clone(), 0));
        let mut importadas = Vec::new();
        let mut fallo = false;
        for iw in &work {
            match core.import_prism_instance(iw, &progress).await {
                Ok((id, ..)) => importadas.push(id),
                Err(_) => {
                    fallo = true;
                    break;
                }
            }
        }
        if fallo != rompe {
            return Err(format!("fallo={fallo}, se esperaba {rompe}"));
        }

        for (id, json) in &suyas {
            let dir = core.instance_dir(id).unwrap();
            if fs::read(dir.join("instance.json")).ok().as_ref() != Some(json) {
                return Err(format!("instance.json de {id} cambió o desapareció"));
            }
            if fs::read_to_string(dir.join("game/marca.txt"))
                .ok()
                .as_deref()
                != Some(id)
            {
                return Err(format!("la marca de {id} cambió o desapareció"));
            }
            if dir.join("game/mods/a.jar").exists() || dir.join("game/options.txt").exists() {
                return Err(format!("{id} recibió archivos de la importación"));
            }
        }
        let ids: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        let unicos: HashSet<_> = ids.iter().collect();
        if unicos.len() != ids.len() {
            return Err(format!("ids repetidos: {ids:?}"));
        }
        if ids.len() != suyas.len() + importadas.len() {
            return Err(format!("{ids:?} no son {} + {importadas:?}", suyas.len()));
        }
        Ok(())
    }

    #[test]
    fn el_id_del_plan_ya_lo_tiene_otra_instancia() {
        run(async {
            caso(&["Mundo", "Otra"], &["Mundo".to_owned()], false)
                .await
                .unwrap();
        });
    }

    #[test]
    fn si_la_copia_falla_no_se_borra_la_instancia_ajena() {
        run(async {
            caso(&["Mundo"], &["Mundo".to_owned()], true).await.unwrap();
        });
    }

    proptest! {
        #![proptest_config(config(12))]

        /// Names that collide when turned into an id (`Mi Mundo`, `mi-mundo`, `MI_MUNDO`): with
        /// any mix of instances created between the plan and the copy, none changes and there are
        /// no repeated ids.
        #[test]
        fn creadas_entre_el_plan_y_la_copia(
            carpetas in prop::sample::subsequence(
                vec!["Mi Mundo", "mi-mundo", "MI_MUNDO", "Otra", "Mundo 2"], 1..=4),
            nombres in prop::collection::vec(
                prop::sample::select(vec![
                    "Mi Mundo", "mi-mundo", "MI_MUNDO", "mi mundo 2", "otra", "Mundo-2", "Mundo",
                ]),
                0..4,
            ),
            rompe in any::<bool>(),
        ) {
            let nombres: Vec<String> = nombres.into_iter().map(str::to_owned).collect();
            let r = run(caso(&carpetas, &nombres, rompe));
            prop_assert!(r.is_ok(), "{}", r.unwrap_err());
        }
    }
}

#[cfg(test)]
mod detectar {
    use super::*;

    fn escribir(path: &Path, contenido: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contenido).unwrap();
    }

    /// What Prism 12 writes for `-Da=1 -Db="c d" -De=C:\x`.
    #[test]
    fn jvm_args_that_qt_escaped() {
        let cfg = parse_ini(
            "[General]\nOverrideJavaArgs=true\nJvmArgs=\"-Da=1 -Db=\\\"c d\\\" -De=C:\\\\x\"\n",
        );
        let mut info = PrismInstanceInfo::new(Path::new("/p"), "a");
        apply_cfg(&mut info, &cfg);
        assert_eq!(info.jvm_args.unwrap(), ["-Da=1", "-Db=c d", "-De=C:\\x"]);
    }

    #[test]
    fn instance_dir_relativa_absoluta_entre_comillas_o_ausente() {
        assert_eq!(
            instance_dir_setting("[General]\nProxyPass=x\nInstanceDir=juegos/mios\n").as_deref(),
            Some("juegos/mios")
        );
        assert_eq!(
            instance_dir_setting("InstanceDir=\"C:\\\\Juegos\\\\Prism\"").as_deref(),
            Some("C:\\Juegos\\Prism")
        );
        assert_eq!(instance_dir_setting("InstanceDir=\nName=x"), None);
        assert_eq!(instance_dir_setting("ProxyPass=InstanceDir=x"), None);
    }

    /// The native folder first, then Flatpak's; a root whose `InstanceDir` does not exist is
    /// not offered.
    #[test]
    fn encuentra_las_carpetas_nativas_y_de_flatpak() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, data) = (
            tmp.path().join("home"),
            tmp.path().join("home/.local/share"),
        );
        escribir(
            &data.join("PrismLauncher/prismlauncher.cfg"),
            "InstanceDir=/no/existe\n",
        );
        escribir(
            &data.join("PolyMC/instances/Uno/instance.cfg"),
            "name=Uno\n",
        );
        let flatpak = home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher");
        escribir(
            &flatpak.join("prismlauncher.cfg"),
            "InstanceDir=instances\n",
        );
        escribir(&flatpak.join("instances/Dos/instance.cfg"), "name=Dos\n");
        let polymc = home.join(".var/app/org.polymc.PolyMC/data/PolyMC");
        fs::create_dir_all(&polymc).unwrap();

        let found = detect_roots_in(Some(&home), Some(&data));
        if cfg!(target_os = "linux") {
            assert_eq!(found, [data.join("PolyMC"), flatpak]);
        } else {
            assert_eq!(found, [data.join("PolyMC")]);
        }
    }
}

#[cfg(test)]
mod componentes {
    use super::*;

    fn comp(uid: &str, version: &str) -> Component {
        Component {
            uid: uid.into(),
            version: Some(version.into()),
        }
    }

    #[test]
    fn lo_importado_pasa_check_game() {
        // NeoForge of another Minecraft: its version is discarded.
        let g = game_from_components(&[
            comp("net.minecraft", "1.21.4"),
            comp("net.neoforged", "21.1.77"),
        ])
        .unwrap();
        assert!(crate::loader::check_game(&g).is_ok());
        assert_eq!(
            (g.mc.as_str(), g.loader, g.loader_version),
            ("1.21.4", LoaderKind::NeoForge, None)
        );
        // Consistent: it is kept.
        let g = game_from_components(&[
            comp("net.minecraft", "1.21.1"),
            comp("net.neoforged", "21.1.77"),
        ])
        .unwrap();
        assert_eq!(g.loader_version.as_deref(), Some("21.1.77"));
        // Fabric does not carry the mc in the version: it is kept.
        let g = game_from_components(&[
            comp("net.minecraft", "1.21.4"),
            comp("net.fabricmc.fabric-loader", "0.16.9"),
        ])
        .unwrap();
        assert_eq!(g.loader_version.as_deref(), Some("0.16.9"));
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, json_object_with, weird_string};

    proptest! {
        #![proptest_config(config(64))]

        /// Any instance.cfg and mmc-pack.json: the instance is read (perhaps marked as unusable),
        /// without a panic.
        #[test]
        fn instancias_raras(
            cfg in prop::collection::vec(
                (
                    prop::sample::select(&[
                        "name", "iconKey", "OverrideMemory", "MaxMemAlloc", "OverrideJavaArgs",
                        "JvmArgs", "OverrideWindow", "MinecraftWinWidth", "MinecraftWinHeight",
                        "lastLaunchTime", "totalTimePlayed", "[General]", "; x",
                    ][..]),
                    prop_oneof![weird_string(), Just("true".to_owned()), "[0-9]{1,22}", "-[0-9]{1,5}"],
                ),
                0..12,
            ),
            pack in json_object_with(&["components", "formatVersion"]),
            components in prop::collection::vec(
                json_object_with(&["uid", "version"]),
                0..4,
            ),
            raw in "\\PC{0,60}",
        ) {
            let text: String = cfg.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
            let _ = parse_ini(&raw);
            let tmp = tempfile::tempdir().unwrap();
            std::fs::write(tmp.path().join("instance.cfg"), format!("\u{feff}{text}")).unwrap();
            let mut pack = pack;
            if components.len() > 1 {
                pack["components"] = serde_json::Value::Array(components);
            }
            std::fs::write(tmp.path().join("mmc-pack.json"), pack.to_string()).unwrap();
            let info = read_instance(tmp.path(), "x");
            prop_assert!(info.memory_mb != Some(0));
        }
    }
}
