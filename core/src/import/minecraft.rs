//! Importer for the `.minecraft` directory of the official launcher, and of TLauncher and
//! SKlauncher, which use the same folder and format.
//!
//! Read-only on the origin. From `launcher_profiles.json` only
//! `profiles.*.{name,lastVersionId,gameDir,type,lastUsed}` is deserialized; the rest of the
//! file (including `authenticationDatabase`) is discarded without being stored.
//! `launcher_accounts*.json`, `launcher_msa_credentials*.bin` and anything outside the list
//! of copyable sections are never opened. When the chosen profile has its own `gameDir`, the
//! sections are copied from that folder; the versions still come from `.minecraft`.
//!
//! TLauncher keeps its accounts in `.minecraft/TlauncherProfiles.json` and SKlauncher its own
//! files in `.minecraft/sklauncher/`: only their names are looked at, to say whose folder it
//! is. Of TLauncher's settings (`tlauncher-2.0.properties`) only `minecraft.gamedir` is kept.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::common::{
    Entry, MAX_META_BYTES, Progress, Tree, alloc_id, copy_aside, copy_tree, guard_overlap,
    read_capped,
};
use crate::fsutil::{blocking, mtime_secs, now_secs};
use crate::instance::{
    BackupSettings, GameVersion, INSTANCE_SCHEMA, ImportedFrom, Instance, JavaSettings, LoaderKind,
    Staging, WindowSettings, slugify,
};
use crate::launcher::Core;
use crate::notice::{self, Warnings};
use crate::paths::single_segment;
use crate::{Error, Result};

/// Value of `imported_from.kind` for instances that come from `.minecraft`.
pub const IMPORT_KIND: &str = "dot-minecraft";

// ---------------------------------------------------------------------------
// Secciones
// ---------------------------------------------------------------------------

/// Part of `.minecraft` that can be copied to the instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Section {
    #[serde(rename = "saves")]
    Saves,
    #[serde(rename = "mods")]
    Mods,
    #[serde(rename = "config")]
    Config,
    #[serde(rename = "resourcepacks")]
    ResourcePacks,
    #[serde(rename = "shaderpacks")]
    ShaderPacks,
    #[serde(rename = "screenshots")]
    Screenshots,
    #[serde(rename = "options")]
    Options,
    #[serde(rename = "servers")]
    Servers,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Saves,
        Section::Mods,
        Section::Config,
        Section::ResourcePacks,
        Section::ShaderPacks,
        Section::Screenshots,
        Section::Options,
        Section::Servers,
    ];

    /// Stable name (the one of the CLI and the JSON).
    pub fn as_str(self) -> &'static str {
        match self {
            Section::Saves => "saves",
            Section::Mods => "mods",
            Section::Config => "config",
            Section::ResourcePacks => "resourcepacks",
            Section::ShaderPacks => "shaderpacks",
            Section::Screenshots => "screenshots",
            Section::Options => "options",
            Section::Servers => "servers",
        }
    }

    /// Archivo o carpeta dentro de `.minecraft`.
    pub fn rel_path(self) -> &'static str {
        match self {
            Section::Options => "options.txt",
            Section::Servers => "servers.dat",
            other => other.as_str(),
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|sec| s == sec.as_str() || s == sec.rel_path())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SectionInfo {
    pub section: Section,
    pub present: bool,
    pub files: u64,
    pub bytes: u64,
}

// ---------------------------------------------------------------------------
// Inspection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LauncherProfile {
    /// Clave en `launcher_profiles.json`.
    pub id: String,
    pub name: String,
    pub last_version_id: Option<String>,
    pub game_dir: Option<PathBuf>,
    /// `latest-release`, `latest-snapshot` o `custom`.
    pub kind: Option<String>,
    pub last_used: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledVersion {
    pub id: String,
    pub inherits_from: Option<String>,
    /// Version and loader deduced from the id and from `inheritsFrom`.
    pub game: GameVersion,
    /// Modification date of the version JSON (Unix seconds).
    pub modified_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DotMinecraftInfo {
    pub path: PathBuf,
    pub launcher: DotMinecraftLauncher,
    pub profiles: Vec<LauncherProfile>,
    pub versions: Vec<InstalledVersion>,
    pub sections: Vec<SectionInfo>,
    #[serde(flatten)]
    pub warnings: Warnings,
}

/// Default `.minecraft` directory of the system.
pub fn default_source_root() -> PathBuf {
    let dirs = directories::BaseDirs::new();
    #[cfg(target_os = "windows")]
    {
        dirs.map(|d| d.data_dir().join(".minecraft"))
            .unwrap_or_else(|| PathBuf::from(".minecraft"))
    }
    #[cfg(target_os = "macos")]
    {
        dirs.map(|d| d.data_dir().join("minecraft"))
            .unwrap_or_else(|| PathBuf::from("minecraft"))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        dirs.map(|d| d.home_dir().join(".minecraft"))
            .unwrap_or_else(|| PathBuf::from(".minecraft"))
    }
}

/// The `.minecraft` of the official launcher's Flatpak (`com.mojang.Minecraft` keeps it with
/// `--persist=.minecraft`), relative to the home folder.
const FLATPAK_DOT_MINECRAFT: &str = ".var/app/com.mojang.Minecraft/.minecraft";

/// The launcher a `.minecraft` belongs to, by what it leaves there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DotMinecraftLauncher {
    #[default]
    Official,
    Tlauncher,
    Sklauncher,
}

impl DotMinecraftLauncher {
    /// By name only: `TlauncherProfiles.json` holds TLauncher's accounts and is never opened.
    pub fn of(dir: &Path) -> Self {
        const TLAUNCHER: [&str; 4] = [
            "TlauncherProfiles.json",
            "tlauncher_profiles.json",
            "tlauncher_libraries",
            "tlLoader",
        ];
        if TLAUNCHER.iter().any(|m| dir.join(m).exists()) {
            Self::Tlauncher
        } else if dir.join("sklauncher").is_dir() {
            Self::Sklauncher
        } else {
            Self::Official
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Tlauncher => "tlauncher",
            Self::Sklauncher => "sklauncher",
        }
    }
}

/// A `.minecraft` with a game on this machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FoundDotMinecraft {
    pub path: PathBuf,
    pub launcher: DotMinecraftLauncher,
}

/// The `.minecraft` folders with a game: the system one, on Linux the official launcher's
/// Flatpak one, and TLauncher's own game folder if its settings move it. Each once.
pub fn find_sources() -> Vec<FoundDotMinecraft> {
    let dirs = directories::BaseDirs::new();
    let home = dirs.as_ref().map(|d| d.home_dir().to_path_buf());
    let data = dirs.as_ref().map(|d| d.data_dir().to_path_buf());
    let tlauncher = tlauncher_settings_dir(home.as_deref(), data.as_deref());
    find_sources_in(default_source_root(), home.as_deref(), tlauncher.as_deref())
}

/// The `.minecraft` to import when none is given: the first of [`find_sources`], or the
/// system one if there is none.
pub fn find_source_root() -> PathBuf {
    find_sources()
        .into_iter()
        .next()
        .map_or_else(default_source_root, |f| f.path)
}

/// TLauncher's own folder (`.tlauncher`): in `%APPDATA%` on Windows and in the home folder on
/// Linux. Where it goes on macOS is not known, so there only the marks in `.minecraft` count.
fn tlauncher_settings_dir(home: Option<&Path>, data: Option<&Path>) -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        data.map(|d| d.join(".tlauncher"))
    } else if cfg!(target_os = "linux") {
        home.map(|h| h.join(".tlauncher"))
    } else {
        None
    }
}

fn find_sources_in(
    native: PathBuf,
    home: Option<&Path>,
    tlauncher: Option<&Path>,
) -> Vec<FoundDotMinecraft> {
    // The launcher of each folder: by its marks, except the one TLauncher's settings point
    // to, which is TLauncher's whatever it holds.
    let mut candidates = vec![(native, None)];
    if cfg!(target_os = "linux")
        && let Some(home) = home
    {
        candidates.push((home.join(FLATPAK_DOT_MINECRAFT), None));
    }
    candidates.extend(
        tlauncher
            .and_then(tlauncher_game_dir)
            .map(|p| (p, Some(DotMinecraftLauncher::Tlauncher))),
    );
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|(p, _)| looks_like_dot_minecraft(p))
        .filter(|(p, _)| seen.insert(fs::canonicalize(p).unwrap_or_else(|_| p.clone())))
        .map(|(path, launcher)| FoundDotMinecraft {
            launcher: launcher.unwrap_or_else(|| DotMinecraftLauncher::of(&path)),
            path,
        })
        .collect()
}

/// `minecraft.gamedir` of TLauncher's settings, if it is set.
fn tlauncher_game_dir(settings_dir: &Path) -> Option<PathBuf> {
    let bytes = read_capped(
        &settings_dir.join("tlauncher-2.0.properties"),
        MAX_META_BYTES,
    )
    .ok()?;
    properties_value(&String::from_utf8_lossy(&bytes), "minecraft.gamedir")
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
}

/// The value of `key` in a Java `.properties` file, unescaped: Java writes `C\:\\Users` for
/// `C:\Users` and `\u00e9` for `é`.
fn properties_value(text: &str, key: &str) -> Option<String> {
    text.lines()
        .map(str::trim_start)
        .filter(|l| !l.starts_with('#') && !l.starts_with('!'))
        .find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim_end() == key).then(|| unescape_properties(v.trim_start()))
        })
}

fn unescape_properties(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\u{c}'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(c);
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Does `dir` look like a launcher's `.minecraft`: installed versions, profiles or worlds?
pub fn looks_like_dot_minecraft(dir: &Path) -> bool {
    ["versions", "launcher_profiles.json", "saves"]
        .iter()
        .any(|m| dir.join(m).exists())
}

/// Examines a `.minecraft`: profiles, installed versions and copyable sections with their
/// size.
pub async fn inspect_dot_minecraft(path: &Path) -> Result<DotMinecraftInfo> {
    let path = path.to_path_buf();
    blocking(move || inspect(&path).map(|(info, _)| info)).await
}

/// `launcher_profiles.json`: only the `profiles` map.
#[derive(Debug, Default, Deserialize)]
struct ProfilesFile {
    #[serde(default)]
    profiles: BTreeMap<String, RawProfile>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawProfile {
    name: Option<String>,
    last_version_id: Option<String>,
    game_dir: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    last_used: Option<String>,
}

/// `versions/<id>/<id>.json`: only `inheritsFrom`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawVersion {
    inherits_from: Option<String>,
}

/// What the inspection leaves ready to copy.
struct Scanned {
    sections: Vec<(Section, Tree)>,
}

fn inspect(root: &Path) -> Result<(DotMinecraftInfo, Scanned)> {
    let meta = fs::metadata(root).map_err(|e| Error::io(root, e))?;
    if !meta.is_dir() {
        return Err(Error::InvalidPath(format!(
            "{} is not a folder",
            root.display()
        )));
    }
    let mut warnings = Warnings::default();
    let profiles = read_profiles(root, &mut warnings);
    let versions = read_versions(root, &mut warnings);
    let (infos, scanned) = scan_sections(root, &mut warnings)?;

    if versions.is_empty() && profiles.is_empty() && scanned.sections.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{} does not look like a .minecraft directory (no versions/, launcher_profiles.json or content)",
            root.display()
        )));
    }
    Ok((
        DotMinecraftInfo {
            path: root.to_path_buf(),
            launcher: DotMinecraftLauncher::of(root),
            profiles,
            versions,
            sections: infos,
            warnings,
        },
        scanned,
    ))
}

/// The copyable sections of a game folder (`.minecraft` or a profile's `gameDir`).
fn scan_sections(root: &Path, warnings: &mut Warnings) -> Result<(Vec<SectionInfo>, Scanned)> {
    let mut infos = Vec::new();
    let mut scanned = Vec::new();
    for section in Section::ALL {
        let mut tree = Tree::default();
        let present = tree
            .add_path(root, Path::new(section.rel_path()), warnings)
            .map_err(|e| Error::io(root.join(section.rel_path()), e))?;
        infos.push(SectionInfo {
            section,
            present,
            files: tree.files,
            bytes: tree.bytes,
        });
        if present {
            scanned.push((section, tree));
        }
    }
    Ok((infos, Scanned { sections: scanned }))
}

fn read_profiles(root: &Path, warnings: &mut Warnings) -> Vec<LauncherProfile> {
    let path = root.join("launcher_profiles.json");
    let bytes = match read_capped(&path, MAX_META_BYTES) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            warnings.push(notice::launcher_profiles_unreadable(e));
            return Vec::new();
        }
    };
    let file: ProfilesFile = match serde_json::from_slice(&bytes) {
        Ok(f) => f,
        Err(e) => {
            warnings.push(notice::launcher_profiles_invalid(e));
            return Vec::new();
        }
    };
    file.profiles
        .into_iter()
        .map(|(id, p)| LauncherProfile {
            name: p
                .name
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| id.clone()),
            id,
            last_version_id: p.last_version_id.filter(|v| !v.is_empty()),
            game_dir: p.game_dir.filter(|d| !d.is_empty()).map(PathBuf::from),
            kind: p.kind,
            last_used: p.last_used,
        })
        .collect()
}

fn read_versions(root: &Path, warnings: &mut Warnings) -> Vec<InstalledVersion> {
    let dir = root.join("versions");
    let rd = match fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            warnings.push(notice::versions_dir_unreadable(e));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let Some(id) = entry
            .file_name()
            .to_str()
            .filter(|n| single_segment(n).is_ok())
            .map(str::to_owned)
        else {
            continue;
        };
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let json = dir.join(&id).join(format!("{id}.json"));
        let Ok(meta) = fs::metadata(&json) else {
            continue; // folder without JSON: not an installed version
        };
        let inherits_from = match read_capped(&json, MAX_META_BYTES)
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_slice::<RawVersion>(&b).map_err(|e| e.to_string()))
        {
            Ok(v) => v.inherits_from.filter(|s| !s.is_empty()),
            Err(e) => {
                warnings.push(notice::version_json_invalid(&id, e));
                continue;
            }
        };
        let modified_at = mtime_secs(&meta);
        out.push(InstalledVersion {
            game: infer_game(&id, inherits_from.as_deref()),
            id,
            inherits_from,
            modified_at,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Version and loader from the id of an installed version.
///
/// Recognizes `fabric-loader-<v>-<mc>`, `quilt-loader-<v>-<mc>`, `<mc>-forge-<v>` (and the
/// old `<mc>-forge<mc>-<v>`) and `neoforge-<v>`. An id with `inheritsFrom` that does not
/// fit is `Custom`: the id is kept in `loader_version` so that version can be copied as
/// it is.
pub fn infer_game(id: &str, inherits_from: Option<&str>) -> GameVersion {
    let custom = |mc: &str| GameVersion {
        mc: mc.to_owned(),
        loader: LoaderKind::Custom,
        loader_version: Some(id.to_owned()),
        extra: Default::default(),
    };
    for (prefix, loader) in [
        ("fabric-loader-", LoaderKind::Fabric),
        ("quilt-loader-", LoaderKind::Quilt),
    ] {
        if let Some(rest) = id.strip_prefix(prefix)
            && let Some((version, mc)) = rest.split_once('-')
            && !version.is_empty()
        {
            let mc = inherits_from.unwrap_or(mc);
            if !mc.is_empty() {
                return GameVersion {
                    mc: mc.to_owned(),
                    loader,
                    loader_version: Some(version.to_owned()),
                    extra: Default::default(),
                };
            }
        }
    }
    if let Some(version) = id.strip_prefix("neoforge-").filter(|v| !v.is_empty()) {
        return match inherits_from
            .map(str::to_owned)
            .or_else(|| neoforge_mc(version))
        {
            Some(mc) => GameVersion {
                mc,
                loader: LoaderKind::NeoForge,
                loader_version: Some(version.to_owned()),
                extra: Default::default(),
            },
            None => custom(id),
        };
    }
    if let Some((mc_in_id, rest)) = id.split_once("-forge")
        && !mc_in_id.is_empty()
    {
        let rest = rest.trim_start_matches('-');
        let version = rest
            .strip_prefix(mc_in_id)
            .map_or(rest, |r| r.trim_start_matches('-'));
        if !version.is_empty() {
            return GameVersion {
                mc: inherits_from.unwrap_or(mc_in_id).to_owned(),
                loader: LoaderKind::Forge,
                loader_version: Some(version.to_owned()),
                extra: Default::default(),
            };
        }
    }
    match inherits_from {
        Some(mc) => custom(mc),
        None => GameVersion {
            mc: id.to_owned(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        },
    }
}

/// Minecraft of a NeoForge version, the reverse of `neoforge_prefix`: `21.1.77` ->
/// `1.21.1`; `20.2.3` -> `1.20.2`; `21.0.5` -> `1.21`; and by year (`<mc>.<build>`)
/// `26.2.0.5` -> `26.2`; `26.2.1.5` -> `26.2.1`. Other numberings (without `inheritsFrom`)
/// are left without mc.
fn neoforge_mc(version: &str) -> Option<String> {
    let mut parts = version.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    match major {
        // NeoForge has not published `20.1.x` builds: 1.20.1 uses Forge numbering (`47.x`).
        20 if minor == 1 => None,
        19..=21 if minor == 0 => Some(format!("1.{major}")),
        19..=21 => Some(format!("1.{major}.{minor}")),
        // Up to 46: 47 is the NeoForge of 1.20.1, which follows Forge numbering.
        26..=46 => {
            let patch: u32 = parts.next()?.parse().ok()?;
            parts.next()?;
            Some(if patch == 0 {
                format!("{major}.{minor}")
            } else {
                format!("{major}.{minor}.{patch}")
            })
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DotMinecraftImport {
    /// Carpeta `.minecraft`.
    pub source: PathBuf,
    /// Name of the instance; `None` = `Minecraft <versión>`.
    pub name: Option<String>,
    /// Id of an installed version, id or name of a profile, or a Minecraft version. `None` =
    /// the one of the most recently used profile (or the newest installed version).
    pub mc_version: Option<String>,
    /// Forces the loader. If it differs from the deduced one, its version is discarded.
    pub loader: Option<LoaderKind>,
    /// What to copy; empty = everything that exists.
    pub sections: Vec<Section>,
    /// Brings nothing if an instance already came from `source`: the wizard offers it once.
    pub once: bool,
    /// Only computes the plan.
    pub dry_run: bool,
}

impl DotMinecraftImport {
    pub fn new(source: impl Into<PathBuf>) -> Self {
        Self {
            source: source.into(),
            name: None,
            mc_version: None,
            loader: None,
            sections: Vec::new(),
            once: false,
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DotMinecraftPlan {
    pub source: PathBuf,
    /// Whose `.minecraft` it is.
    pub launcher: DotMinecraftLauncher,
    /// The chosen profile's own game folder (`gameDir`), where the sections are copied from;
    /// `None` = `source`.
    pub game_dir: Option<PathBuf>,
    pub name: String,
    /// Id the instance will have.
    pub new_id: String,
    pub game: GameVersion,
    /// The requested sections (with `present: false` those that do not exist).
    pub sections: Vec<SectionInfo>,
    pub files: u64,
    pub bytes: u64,
    /// `versions/<id>` is also copied (`Custom` loader).
    pub copies_version_dir: bool,
    #[serde(flatten)]
    pub warnings: Warnings,
}

#[derive(Debug, Clone, Serialize)]
pub struct DotMinecraftReport {
    pub plan: DotMinecraftPlan,
    /// Id of the created instance; `None` in a dry run, or with `once` if there was one.
    pub imported: Option<String>,
    pub copied_files: u64,
}

struct Work {
    /// Slug of the name, from which `plan.new_id` came (`base` or `base-N`).
    base: String,
    /// Folder the sections are copied from: `.minecraft` or the profile's `gameDir`.
    content_root: PathBuf,
    tree: Tree,
    version_dir: Option<(PathBuf, Tree)>,
}

impl Core {
    /// Whether an instance came from the `.minecraft` in `source`.
    pub async fn dot_minecraft_in(&self, source: &Path) -> Result<bool> {
        // As the import saves it.
        let id = tokio::fs::canonicalize(source)
            .await
            .map_err(|e| Error::io(source, e))?
            .display()
            .to_string();
        Ok(self.imported_ids(IMPORT_KIND).await?.contains_key(&id))
    }

    /// Imports a `.minecraft` as a new instance (copies, does not link). With `dry_run` it only
    /// returns the plan.
    pub async fn import_dot_minecraft(
        &self,
        opts: &DotMinecraftImport,
    ) -> Result<DotMinecraftReport> {
        let _lock = (!opts.dry_run).then(|| self.lock_import()).transpose()?;
        let paths = self.paths().clone();
        let job = opts.clone();
        let (plan, work) = blocking(move || plan(&job, &paths)).await?;
        let report = DotMinecraftReport {
            plan,
            imported: None,
            copied_files: 0,
        };
        if opts.dry_run || (opts.once && self.dot_minecraft_in(&opts.source).await?) {
            return Ok(report);
        }
        self.run_planned_dot_minecraft(report, work).await
    }

    /// Copies what the plan says into a hidden folder and places it as an instance. If another
    /// took the planned id in the meantime, it uses the next free one (it goes in the report).
    /// If it is cut or fails halfway, no folder that takes up the id remains.
    async fn run_planned_dot_minecraft(
        &self,
        mut report: DotMinecraftReport,
        work: Work,
    ) -> Result<DotMinecraftReport> {
        let total = work.tree.files + work.version_dir.as_ref().map_or(0, |(_, t)| t.files);
        let progress = std::sync::Arc::new(Progress::new(self.inner.events.clone(), total));
        let result = match self.import_staging_dir().await {
            Ok(staged) => {
                let r = self
                    .run_dot_minecraft(&report.plan, work, &staged, &progress)
                    .await;
                if r.is_err() {
                    staged.discard().await;
                }
                r
            }
            Err(e) => Err(e),
        };
        progress.finish(&result);
        let (id, copied) = result?;
        report.plan.new_id.clone_from(&id);
        report.copied_files = copied;
        report.imported = Some(id);
        Ok(report)
    }

    async fn run_dot_minecraft(
        &self,
        plan: &DotMinecraftPlan,
        work: Work,
        staged: &Staging,
        progress: &std::sync::Arc<Progress>,
    ) -> Result<(String, u64)> {
        let base = work.base.clone();
        let (source, staging, data_root) = (
            plan.source.clone(),
            staged.to_path_buf(),
            self.paths().root().to_path_buf(),
        );
        let prog = progress.clone();
        let copied = blocking(move || -> Result<u64> {
            let mut copied =
                copy_tree(&work.content_root, &staging.join("game"), &work.tree, &prog)?;
            if let Some((rel, tree)) = &work.version_dir {
                copied += copy_version_dir(&source, &data_root, rel, tree, &prog)?;
            }
            Ok(copied)
        })
        .await?;

        let instance = Instance {
            schema: INSTANCE_SCHEMA,
            id: String::new(),
            name: plan.name.clone(),
            game: plan.game.clone(),
            created_at: now_secs(),
            last_played: None,
            playtime_seconds: 0,
            java: JavaSettings::default(),
            window: WindowSettings::default(),
            backups: BackupSettings::default(),
            dev_console: false,
            imported_from: Some(ImportedFrom {
                kind: IMPORT_KIND.to_owned(),
                original_id: plan.source.display().to_string(),
                folder: None,
                extra: Default::default(),
            }),
            extra: Default::default(),
        };
        let instance = self
            .place_imported(staged, &plan.new_id, &base, instance)
            .await?;
        Ok((instance.id, copied))
    }
}

/// Copies the files of `versions/<id>` (`rel`) in `tree` from `source` to `data_root`, each one
/// whole or not at all. If it fails, a folder that was not there does not stay; if it is cut,
/// [`missing_version`] tells the next import what is left.
fn copy_version_dir(
    source: &Path,
    data_root: &Path,
    rel: &Path,
    tree: &Tree,
    progress: &Progress,
) -> Result<u64> {
    let dir = data_root.join(rel);
    let versions = dir.parent().unwrap_or(data_root);
    fs::create_dir_all(versions).map_err(|e| Error::io(versions, e))?;
    let new = fs::create_dir(&dir).is_ok();
    let copy = |entry: &Entry| {
        let (src, dst) = (source.join(&entry.rel), data_root.join(&entry.rel));
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        copy_aside(&src, &dst).map_err(|e| Error::io(&src, e))?;
        progress.tick(1);
        Ok(())
    };
    let copied = tree.entries.iter().try_for_each(copy);
    if copied.is_err() && new {
        let _ = fs::remove_dir_all(&dir);
    }
    copied.map(|()| tree.files)
}

/// What `data_root` lacks of the Custom version `rel` (`versions/<id>`) of `source`. It cannot be
/// downloaded, and one that was cut while it was copied may be there: with files missing, or the
/// last one with only its beginning. Any other difference is someone's own and stays. The JSON goes
/// last: without it, it is not an installed version.
fn missing_version(
    source: &Path,
    data_root: &Path,
    rel: &Path,
    warnings: &mut Warnings,
) -> io::Result<Tree> {
    let mut whole = Tree::default();
    whole.add_path(source, rel, warnings)?;
    let mut missing = Tree::default();
    for entry in whole.entries.into_iter().filter(|e| !e.is_dir) {
        let src = source.join(&entry.rel);
        let size = fs::metadata(&src)?.len();
        if is_cut(&src, size, &data_root.join(&entry.rel))? {
            missing.push_file(entry.rel, size);
        }
    }
    let mut json = rel
        .join(rel.file_name().unwrap_or_default())
        .into_os_string();
    json.push(".json");
    let json = Path::new(&json);
    // The JSON that is there is whole and says something else: it is another version with the same
    // id, and nothing of this one goes into its folder.
    let there = data_root.join(json);
    if !missing.entries.iter().any(|e| e.rel == json)
        && there.try_exists()?
        && fs::read(source.join(json))? != fs::read(there)?
    {
        return Ok(Tree::default());
    }
    missing.entries.sort_by_key(|e| e.rel == json);
    Ok(missing)
}

/// Whether `dst` is not there or has only the beginning of `src`, which takes up `size`.
fn is_cut(src: &Path, size: u64, dst: &Path) -> io::Result<bool> {
    match fs::metadata(dst) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() || m.len() >= size => return Ok(false),
        Ok(_) => {}
    }
    let there = fs::read(dst)?;
    let mut start = vec![0; there.len()];
    fs::File::open(src)?.read_exact(&mut start)?;
    Ok(there == start)
}

fn plan(
    opts: &DotMinecraftImport,
    paths: &crate::paths::Paths,
) -> Result<(DotMinecraftPlan, Work)> {
    let source = fs::canonicalize(&opts.source).map_err(|e| Error::io(&opts.source, e))?;
    guard_overlap(&source, paths.root())?;
    let (info, scanned) = inspect(&source)?;
    let mut warnings = info.warnings.clone();

    let (game, profile) = resolve_game(&info, opts)?;

    // A profile with its own `gameDir` keeps its worlds, mods and options there; the versions
    // stay in `.minecraft`.
    let mut game_dir = None;
    if let Some(p) = profile
        && let Some(dir) = &p.game_dir
    {
        let dir = source.join(dir);
        match fs::canonicalize(&dir) {
            Ok(d) if d == source => {}
            Ok(d) if d.is_dir() => {
                guard_overlap(&d, paths.root())?;
                game_dir = Some(d);
            }
            _ => warnings.push(notice::profile_game_dir_missing(&p.name, dir.display())),
        }
    }
    let scanned = match &game_dir {
        Some(d) => scan_sections(d, &mut warnings)?.1.sections,
        None => scanned.sections,
    };

    // Chosen sections, without repeats and in canonical order.
    let wanted: HashSet<Section> = if opts.sections.is_empty() {
        Section::ALL.into_iter().collect()
    } else {
        opts.sections.iter().copied().collect()
    };
    let mut sections = Vec::new();
    let mut tree = Tree::default();
    for section in Section::ALL.into_iter().filter(|s| wanted.contains(s)) {
        match scanned.iter().find(|(s, _)| *s == section) {
            Some((_, t)) => {
                sections.push(SectionInfo {
                    section,
                    present: true,
                    files: t.files,
                    bytes: t.bytes,
                });
                tree.entries.extend(t.entries.iter().cloned());
                tree.files += t.files;
                tree.bytes += t.bytes;
            }
            None => {
                if !opts.sections.is_empty() {
                    warnings.push(notice::section_missing(section.rel_path()));
                }
                sections.push(SectionInfo {
                    section,
                    present: false,
                    files: 0,
                    bytes: 0,
                });
            }
        }
    }

    // A Custom version (OptiFine, hand-made profiles…) exists only here: what the app's
    // `versions/` lacks of its folder is copied there.
    let mut version_dir = None;
    if game.loader == LoaderKind::Custom
        && let Some(id) = game.loader_version.as_deref()
        && single_segment(id).is_ok()
        && info.versions.iter().any(|v| v.id == id)
    {
        let rel = PathBuf::from("versions").join(id);
        let t = missing_version(&source, paths.root(), &rel, &mut warnings)
            .map_err(|e| Error::io(source.join(&rel), e))?;
        version_dir = (t.files > 0).then_some((rel, t));
    }

    let name = opts
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map_or_else(|| format!("Minecraft {}", game.mc), str::to_owned);
    let base = slugify(&name);
    let new_id = alloc_id(paths, &base, &mut HashSet::new())?;

    let content_root = game_dir.clone().unwrap_or_else(|| source.clone());
    let plan = DotMinecraftPlan {
        launcher: DotMinecraftLauncher::of(&source),
        source,
        game_dir,
        name,
        new_id,
        game,
        sections,
        files: tree.files,
        bytes: tree.bytes,
        copies_version_dir: version_dir.is_some(),
        warnings,
    };
    Ok((
        plan,
        Work {
            base,
            content_root,
            tree,
            version_dir,
        },
    ))
}

/// Version of the instance: the requested one or, by default, the one of the most
/// recently used profile (or the newest installed version). Also the profile it came from, if
/// it came from one.
fn resolve_game<'a>(
    info: &'a DotMinecraftInfo,
    opts: &DotMinecraftImport,
) -> Result<(GameVersion, Option<&'a LauncherProfile>)> {
    let installed = |id: &str| info.versions.iter().find(|v| v.id == id);
    let from_profile = |p: &'a LauncherProfile| {
        p.last_version_id
            .as_deref()
            .and_then(installed)
            .map(|v| (v.game.clone(), Some(p)))
    };

    let (mut game, profile) = match opts.mc_version.as_deref().map(str::trim) {
        Some(wanted) if !wanted.is_empty() => {
            if let Some(v) = installed(wanted) {
                (v.game.clone(), None)
            } else if let Some(found) = info
                .profiles
                .iter()
                .find(|p| p.id == wanted || p.name == wanted)
                .and_then(from_profile)
            {
                found
            } else {
                let game = GameVersion {
                    mc: wanted.to_owned(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                };
                (game, None)
            }
        }
        _ => {
            let mut profiles: Vec<&LauncherProfile> = info.profiles.iter().collect();
            profiles.sort_by(|a, b| b.last_used.cmp(&a.last_used));
            profiles
                .into_iter()
                .find_map(from_profile)
                .or_else(|| {
                    info.versions
                        .iter()
                        .max_by_key(|v| v.modified_at)
                        .map(|v| (v.game.clone(), None))
                })
                .ok_or_else(|| {
                    Error::InvalidInput(
                        "could not infer the Minecraft version: pass it with --version".into(),
                    )
                })?
        }
    };

    if let Some(loader) = opts.loader
        && loader != game.loader
    {
        game.loader = loader;
        game.loader_version = None;
        // Horizon needs a build (`shard horizon create`): without one it does not exist.
        crate::loader::check_game(&game)?;
    }
    Ok((game, profile))
}

/// `fuzz_json_red`: a `launcher_profiles.json` and a `.minecraft` version JSON. A version
/// id always yields a game with Minecraft, and if the version has `inheritsFrom` that is
/// the Minecraft.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    use crate::json_red::leer;

    if let Some(f) = leer::<ProfilesFile>(bytes, "launcher_profiles.json") {
        for (id, p) in f.profiles {
            let _ = (id, p.name, p.game_dir, p.kind, p.last_used);
            if let Some(v) = p.last_version_id.filter(|v| !v.is_empty()) {
                let g = infer_game(&v, None);
                assert!(!g.mc.is_empty() || v.is_empty());
            }
        }
    }
    if let Some(v) = leer::<RawVersion>(bytes, "version JSON") {
        let hereda = v.inherits_from.filter(|s| !s.is_empty());
        let id = String::from_utf8_lossy(&bytes[..bytes.len().min(64)]).into_owned();
        let g = infer_game(&id, hereda.as_deref());
        if let Some(mc) = hereda {
            assert_eq!(g.mc, mc);
        }
    }
    // And the bare id, which is what most resembles folder names.
    let id = String::from_utf8_lossy(bytes);
    let g = infer_game(&id, None);
    let _ = crate::loader::check_game(&g);
    let _ = neoforge_mc(&id);
}

#[cfg(test)]
mod no_pisa {
    //! The import only writes (and only deletes) in the folder it reserved itself: if between
    //! the plan and the copy the user creates an instance with the planned id, theirs is not
    //! touched, neither on success nor on failure.

    use std::sync::Arc;

    use super::*;
    use crate::Options;
    use crate::instance::NewInstance;
    use crate::secrets::MemoryStore;

    fn escribir(path: &Path, contenido: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contenido).unwrap();
    }

    async fn caso(rompe: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join(".minecraft"), tmp.path().join("data"));
        escribir(
            &src.join("versions/1.20.1/1.20.1.json"),
            r#"{"id":"1.20.1","type":"release"}"#,
        );
        escribir(&src.join("mods/a.jar"), "a");
        escribir(&src.join("options.txt"), "fov:70");
        let core = Core::open(Options {
            data_dir: Some(data),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();

        let mut opts = DotMinecraftImport::new(&src);
        opts.name = Some("Mi mundo".into());
        let (job, paths) = (opts.clone(), core.paths().clone());
        let (plan, work) = blocking(move || plan(&job, &paths)).await.unwrap();
        assert_eq!(plan.new_id, "mi-mundo");
        if rompe {
            fs::remove_file(src.join("mods/a.jar")).unwrap();
        }

        // The user creates "Mi mundo" in the meantime.
        let suya = core
            .create_instance(NewInstance {
                name: "Mi mundo".into(),
                game: GameVersion {
                    mc: "1.21".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        assert_eq!(suya.id, "mi-mundo");
        let dir = core.instance_dir(&suya.id).unwrap();
        escribir(&dir.join("game/marca.txt"), "mía");
        let json = fs::read(dir.join("instance.json")).unwrap();

        let report = DotMinecraftReport {
            plan,
            imported: None,
            copied_files: 0,
        };
        let r = core.run_planned_dot_minecraft(report, work).await;

        assert_eq!(r.is_err(), rompe);
        assert_eq!(fs::read(dir.join("instance.json")).unwrap(), json);
        assert_eq!(
            fs::read_to_string(dir.join("game/marca.txt")).unwrap(),
            "mía"
        );
        assert!(!dir.join("game/options.txt").exists());
        let ids: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        if let Ok(r) = r {
            let nueva = r.imported.unwrap();
            assert_ne!(nueva, "mi-mundo");
            assert_eq!(r.plan.new_id, nueva);
            assert!(ids.contains(&nueva));
            assert_eq!(
                fs::read_to_string(core.instance_dir(&nueva).unwrap().join("game/options.txt"))
                    .unwrap(),
                "fov:70"
            );
        }
        assert_eq!(ids.len(), if rompe { 1 } else { 2 });
    }

    #[tokio::test]
    async fn el_id_del_plan_ya_lo_tiene_otra_instancia() {
        caso(false).await;
    }

    #[tokio::test]
    async fn si_la_copia_falla_no_se_borra_la_instancia_ajena() {
        caso(true).await;
    }

    /// A Custom version that is cut while it is copied does not stay in `versions/`: the next
    /// import would take it for a good one, and it cannot be downloaded again.
    #[tokio::test]
    async fn una_version_propia_a_medias_no_se_queda() {
        const ID: &str = "OptiFine_1.20.1_HD_U_I6";
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join(".minecraft"), tmp.path().join("data"));
        let version = src.join("versions").join(ID);
        escribir(
            &version.join(format!("{ID}.json")),
            &format!(r#"{{"id":"{ID}","inheritsFrom":"1.20.1","type":"release"}}"#),
        );
        // Copied before the one that fails.
        escribir(&version.join("0.txt"), "0");
        let jar = version.join(format!("{ID}.jar"));
        escribir(&jar, "jar");
        let core = Core::open(Options {
            data_dir: Some(data.clone()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();

        let opts = DotMinecraftImport::new(&src);
        let (job, paths) = (opts.clone(), core.paths().clone());
        let (plan, work) = blocking(move || plan(&job, &paths)).await.unwrap();
        assert!(plan.copies_version_dir);
        fs::remove_file(&jar).unwrap();
        let report = DotMinecraftReport {
            plan,
            imported: None,
            copied_files: 0,
        };
        assert!(core.run_planned_dot_minecraft(report, work).await.is_err());
        let (versions, instances) = (data.join("versions"), data.join("instances"));
        for dir in [&versions, &instances] {
            let left = fs::read_dir(dir).map_or(0, |d| d.count());
            assert_eq!(left, 0, "nothing half copied in {dir:?}");
        }

        // The second try brings it whole.
        escribir(&jar, "jar");
        let r = core.import_dot_minecraft(&opts).await.unwrap();
        assert!(r.plan.copies_version_dir);
        assert_eq!(r.copied_files, 3);
        let mut names: Vec<_> = fs::read_dir(versions.join(ID))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let whole = [
            "0.txt".to_owned(),
            format!("{ID}.jar"),
            format!("{ID}.json"),
        ];
        assert_eq!(names, whole);
        assert_eq!(fs::read_dir(&versions).unwrap().count(), 1);
        let instance = instances.join(r.imported.unwrap());
        assert!(!instance.join(".version").exists());
    }

    /// An older Shard copied a Custom version straight into `versions/`, and one that was cut there
    /// stayed. Importing again finishes it, and leaves alone a file that is another one.
    #[tokio::test]
    async fn una_version_propia_que_quedo_a_medias_se_completa() {
        const ID: &str = "OptiFine_1.20.1_HD_U_I6";
        let json = format!(r#"{{"id":"{ID}","inheritsFrom":"1.20.1","type":"release"}}"#);
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join(".minecraft"), tmp.path().join("data"));
        let (from, to) = (
            src.join("versions").join(ID),
            data.join("versions").join(ID),
        );
        escribir(&from.join(format!("{ID}.json")), &json);
        escribir(&from.join(format!("{ID}.jar")), "the whole jar");
        escribir(&from.join("notes.txt"), "theirs, longer");
        escribir(&to.join(format!("{ID}.jar")), "the who");
        escribir(&to.join("notes.txt"), "mine");
        let core = Core::open(Options {
            data_dir: Some(data),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let read = |name: &str| fs::read_to_string(to.join(name)).unwrap();
        for copies in [true, false] {
            let r = core
                .import_dot_minecraft(&DotMinecraftImport::new(&src))
                .await
                .unwrap();
            assert_eq!(r.plan.copies_version_dir, copies);
            assert_eq!(read(&format!("{ID}.json")), json);
            assert_eq!(read(&format!("{ID}.jar")), "the whole jar");
            assert_eq!(read("notes.txt"), "mine");
            assert_eq!(fs::read_dir(&to).unwrap().count(), 3);
        }
    }

    /// The files of a version that is another one, with the same id, do not get into the one that is
    /// installed.
    #[tokio::test]
    async fn a_foreign_version_does_not_fill_in_an_installed_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join(".minecraft"), tmp.path().join("data"));
        let from = src.join("versions/1.21.1");
        escribir(
            &from.join("1.21.1.json"),
            r#"{"id":"1.21.1","inheritsFrom":"1.21","type":"release"}"#,
        );
        escribir(&from.join("1.21.1.jar"), "theirs");
        let installed = data.join("versions/1.21.1/1.21.1.json");
        escribir(&installed, r#"{"id":"1.21.1","type":"release"}"#);
        let core = Core::open(Options {
            data_dir: Some(data.clone()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        core.import_dot_minecraft(&DotMinecraftImport::new(&src))
            .await
            .unwrap();
        assert!(!data.join("versions/1.21.1/1.21.1.jar").exists());
    }

    /// With `instances/` on another disk than `versions/`, a Custom version comes in too.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn una_version_propia_llega_a_otro_disco() {
        use std::os::unix::fs::MetadataExt;
        const ID: &str = "OptiFine_1.20.1_HD_U_I6";
        let tmp = tempfile::tempdir().unwrap();
        let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
            return;
        };
        let dev = |p: &Path| fs::metadata(p).unwrap().dev();
        if dev(tmp.path()) == dev(other.path()) {
            return;
        }
        let (src, data) = (tmp.path().join(".minecraft"), tmp.path().join("data"));
        let version = src.join("versions").join(ID);
        escribir(
            &version.join(format!("{ID}.json")),
            &format!(r#"{{"id":"{ID}","inheritsFrom":"1.20.1","type":"release"}}"#),
        );
        escribir(&version.join("natives/a.so"), "so");
        fs::create_dir_all(&data).unwrap();
        std::os::unix::fs::symlink(other.path(), data.join("instances")).unwrap();
        let core = Core::open(Options {
            data_dir: Some(data.clone()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();

        let r = core
            .import_dot_minecraft(&DotMinecraftImport::new(&src))
            .await
            .unwrap();
        assert!(r.imported.is_some());
        let versions = data.join("versions");
        assert_eq!(fs::read_dir(&versions).unwrap().count(), 1);
        assert!(versions.join(ID).join(format!("{ID}.json")).is_file());
        assert!(versions.join(ID).join("natives/a.so").is_file());
    }

    /// A name that ends in a number continues from its own id: `survival-2024` taken gives
    /// `survival-2024-2` (as on create), not `survival-2025`.
    #[tokio::test]
    async fn nombre_acabado_en_numero_sigue_desde_su_id() {
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join(".minecraft"), tmp.path().join("data"));
        escribir(
            &src.join("versions/1.20.1/1.20.1.json"),
            r#"{"id":"1.20.1","type":"release"}"#,
        );
        escribir(&src.join("options.txt"), "fov:70");
        let core = Core::open(Options {
            data_dir: Some(data),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let mut opts = DotMinecraftImport::new(&src);
        opts.name = Some("Survival 2024".into());
        let (job, paths) = (opts.clone(), core.paths().clone());
        let (plan, work) = blocking(move || plan(&job, &paths)).await.unwrap();
        assert_eq!(plan.new_id, "survival-2024");

        let suya = core
            .create_instance(NewInstance {
                name: "Survival 2024".into(),
                game: GameVersion {
                    mc: "1.21".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        assert_eq!(suya.id, "survival-2024");

        let report = DotMinecraftReport {
            plan,
            imported: None,
            copied_files: 0,
        };
        let r = core.run_planned_dot_minecraft(report, work).await.unwrap();
        assert_eq!(r.imported.as_deref(), Some("survival-2024-2"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(found: &[FoundDotMinecraft]) -> Vec<(&Path, DotMinecraftLauncher)> {
        found
            .iter()
            .map(|f| (f.path.as_path(), f.launcher))
            .collect()
    }

    /// On Linux the official launcher's Flatpak `.minecraft` counts too, after the system one.
    #[test]
    fn sin_juego_en_la_del_sistema_toma_la_de_flatpak() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let native = home.join(".minecraft");
        let flatpak = home.join(FLATPAK_DOT_MINECRAFT);
        assert!(find_sources_in(native.clone(), Some(home), None).is_empty());
        std::fs::create_dir_all(flatpak.join("versions")).unwrap();
        let found = find_sources_in(native.clone(), Some(home), None);
        if cfg!(target_os = "linux") {
            assert_eq!(
                paths(&found),
                [(flatpak.as_path(), DotMinecraftLauncher::Official)]
            );
        } else {
            assert!(found.is_empty());
        }
        std::fs::create_dir_all(native.join("saves")).unwrap();
        let found = find_sources_in(native.clone(), Some(home), None);
        assert_eq!(found[0].path, native);
    }

    /// TLauncher and SKlauncher leave the game in `.minecraft` and are told apart by what they
    /// leave next to it; TLauncher's settings can move its game folder elsewhere.
    #[test]
    fn tlauncher_y_sklauncher_por_sus_marcas_y_su_carpeta() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let native = home.join(".minecraft");
        std::fs::create_dir_all(native.join("versions")).unwrap();
        let found = find_sources_in(native.clone(), Some(home), None);
        assert_eq!(
            paths(&found),
            [(native.as_path(), DotMinecraftLauncher::Official)]
        );
        std::fs::create_dir_all(native.join("sklauncher")).unwrap();
        assert_eq!(
            DotMinecraftLauncher::of(&native),
            DotMinecraftLauncher::Sklauncher
        );
        std::fs::write(native.join("TlauncherProfiles.json"), "{}").unwrap();
        assert_eq!(
            DotMinecraftLauncher::of(&native),
            DotMinecraftLauncher::Tlauncher
        );

        // `minecraft.gamedir` as Java writes it: escaped, with é as \u00e9.
        let settings = home.join(".tlauncher");
        let other = home.join("Juegos/Josué/.minecraft");
        std::fs::create_dir_all(other.join("saves")).unwrap();
        std::fs::create_dir_all(&settings).unwrap();
        let escaped = other
            .display()
            .to_string()
            .replace('\\', "\\\\")
            .replace(':', "\\:")
            .replace('é', "\\u00e9");
        std::fs::write(
            settings.join("tlauncher-2.0.properties"),
            format!("#TLauncher\nminecraft.versions.release=true\nminecraft.gamedir={escaped}\n"),
        )
        .unwrap();
        let found = find_sources_in(native.clone(), None, Some(&settings));
        assert_eq!(
            paths(&found),
            [
                (native.as_path(), DotMinecraftLauncher::Tlauncher),
                (other.as_path(), DotMinecraftLauncher::Tlauncher),
            ]
        );
        // Pointing at the system one, or empty: listed once.
        for value in [
            native.display().to_string().replace('\\', "\\\\"),
            String::new(),
        ] {
            std::fs::write(
                settings.join("tlauncher-2.0.properties"),
                format!("minecraft.gamedir={value}\n"),
            )
            .unwrap();
            assert_eq!(
                find_sources_in(native.clone(), None, Some(&settings)).len(),
                1
            );
        }
    }

    #[test]
    fn properties_de_java() {
        let text = "#c\n! otro\nminecraft.gamedir = C\\:\\\\Users\\\\Jos\\u00E9\\\\.minecraft\nx=1";
        assert_eq!(
            properties_value(text, "minecraft.gamedir").as_deref(),
            Some("C:\\Users\\José\\.minecraft")
        );
        assert_eq!(properties_value(text, "x").as_deref(), Some("1"));
        assert_eq!(properties_value(text, "y"), None);
    }

    #[test]
    fn forzar_el_loader_no_deja_una_instancia_incoherente() {
        let info = DotMinecraftInfo {
            path: PathBuf::new(),
            launcher: DotMinecraftLauncher::Official,
            profiles: Vec::new(),
            versions: Vec::new(),
            sections: Vec::new(),
            warnings: Warnings::default(),
        };
        let con = |loader| DotMinecraftImport {
            mc_version: Some("1.21.1".into()),
            loader: Some(loader),
            ..DotMinecraftImport::new(".")
        };
        // Horizon without a build does not exist: it is rejected instead of saving an instance
        // that does not launch.
        let err = resolve_game(&info, &con(LoaderKind::Horizon)).unwrap_err();
        assert_eq!(err.kind(), "invalid_input");
        // The other loaders are left with their version to be chosen.
        for loader in [LoaderKind::Fabric, LoaderKind::NeoForge, LoaderKind::Forge] {
            let (g, _) = resolve_game(&info, &con(loader)).unwrap();
            assert!(crate::loader::check_game(&g).is_ok());
            assert_eq!((g.loader, g.loader_version), (loader, None));
        }
    }

    #[test]
    fn neoforge_sin_inherits_from() {
        for (id, mc) in [
            ("neoforge-21.1.77", Some("1.21.1")),
            ("neoforge-21.0.5", Some("1.21")),
            ("neoforge-20.2.3", Some("1.20.2")),
            // Year scheme: `<mc>.<build>`, with an implicit patch 0.
            ("neoforge-26.2.0.5", Some("26.2")),
            ("neoforge-26.2.1.5", Some("26.2.1")),
            ("neoforge-26.1.0.0-beta", Some("26.1")),
            // No deducible mc (Forge numbering or partial): Custom.
            ("neoforge-47.1.106", None),
            ("neoforge-26.2", None),
            ("neoforge-26.2.0", None),
        ] {
            let g = infer_game(id, None);
            match mc {
                Some(mc) => {
                    assert_eq!(
                        (g.loader, g.mc.as_str()),
                        (LoaderKind::NeoForge, mc),
                        "{id}"
                    );
                }
                None => assert_eq!(g.loader, LoaderKind::Custom, "{id}"),
            }
        }
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, weird_string};

    proptest! {
        #![proptest_config(config(256))]

        #[test]
        fn ids_cualquiera(id in prop_oneof![weird_string(), "(fabric-loader-|quilt-loader-|neoforge-|[0-9.]{0,6}-forge-?)\\PC{0,12}"], parent in prop::option::of(weird_string())) {
            let g = infer_game(&id, parent.as_deref());
            if let Some(p) = &parent {
                prop_assert!(g.mc == *p || g.loader == LoaderKind::Custom);
            }
            let _ = neoforge_mc(&id);
        }

        /// What is inferred from ids shaped like the real ones meets the invariant of instances
        /// (`loader::check_game`): imports save without going through it.
        #[test]
        fn lo_inferido_es_coherente(
            mc in "1\\.(1[6-9]|2[0-1])(\\.[0-9]{1,2})?",
            // `20.1.x` apart: it is the boundary between NeoForge and the Forge numbering of
            // 1.20.1.
            loader in prop_oneof![
                "[1-9][0-9]?\\.(0|[1-9][0-9]?)\\.[0-9]{1,3}",
                "20\\.[01]\\.[0-9]{1,3}",
            ],
            vanilla in "[0-9][0-9a-z.]{0,8}",
        ) {
            let ids = [
                format!("fabric-loader-{loader}-{mc}"),
                format!("quilt-loader-{loader}-{mc}"),
                format!("{mc}-forge-{loader}"),
                // Without `inheritsFrom` the mc comes from the NeoForge number.
                format!("neoforge-{loader}"),
                vanilla,
            ];
            for id in ids {
                let g = infer_game(&id, None);
                prop_assert!(crate::loader::check_game(&g).is_ok(), "{id}: {g:?}");
            }
        }

        /// `neoforge_mc` undoes `neoforge_prefix`: from the Minecraft version that the installer
        /// uses to choose the loader we get back to the same one when importing a
        /// `neoforge-<versión>` profile without `inheritsFrom`, whatever the scheme.
        #[test]
        fn neoforge_ida_y_vuelta(
            mc in prop_oneof![
                "1\\.(19|20|21)",
                // Without 1.20.1: NeoForge did not publish `20.1.x` (it uses Forge numbering).
                "1\\.(19|21)\\.[1-9]",
                "1\\.20\\.[2-9]",
                "2[6-9]\\.[1-4]",
                "2[6-9]\\.[1-4]\\.[1-9]",
            ],
            build in "[0-9]{1,3}(-(alpha|beta)[.0-9]{0,3})?",
        ) {
            let prefix = crate::loader::forge::neoforge_prefix(&mc).expect("tiene prefijo");
            let version = format!("{prefix}{build}");
            prop_assert_eq!(neoforge_mc(&version), Some(mc.clone()), "{}", version);
            // And the profile is recognized as NeoForge of that mc, not as Custom.
            let g = infer_game(&format!("neoforge-{version}"), None);
            prop_assert_eq!(g.loader, LoaderKind::NeoForge);
            prop_assert_eq!(g.mc, mc);
        }

        /// `fabric-loader-<loader>-<mc>` is always understood the same way.
        #[test]
        fn ids_de_fabric(loader in "[0-9][0-9a-z.+]{0,8}", mc in "[0-9a-z.-]{1,10}") {
            let g = infer_game(&format!("fabric-loader-{loader}-{mc}"), None);
            prop_assert_eq!(g.loader, LoaderKind::Fabric);
            prop_assert_eq!(g.mc, mc);
            prop_assert_eq!(g.loader_version, Some(loader));
        }
    }
}
