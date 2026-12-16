//! Importador del directorio `.minecraft` del launcher oficial.
//!
//! Solo lectura sobre el origen. De `launcher_profiles.json` se deserializa
//! únicamente `profiles.*.{name,lastVersionId,gameDir,type,lastUsed}`; el resto
//! del archivo (incluida `authenticationDatabase`) se descarta sin guardarse.
//! Nunca se abren `launcher_accounts*.json`, `launcher_msa_credentials*.bin`
//! ni nada fuera de la lista de secciones copiables.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::common::{
    MAX_META_BYTES, Progress, Tree, alloc_id, copy_tree, guard_overlap, read_capped,
};
use crate::fsutil::{blocking, mtime_secs, now_secs};
use crate::instance::{
    BackupSettings, GameVersion, INSTANCE_SCHEMA, ImportedFrom, Instance, JavaSettings, LoaderKind,
    WindowSettings, slugify,
};
use crate::launcher::Core;
use crate::notice::{self, Warnings};
use crate::paths::single_segment;
use crate::{Error, Result};

/// Valor de `imported_from.kind` de las instancias que vienen de `.minecraft`.
pub const IMPORT_KIND: &str = "dot-minecraft";

// ---------------------------------------------------------------------------
// Secciones
// ---------------------------------------------------------------------------

/// Parte de `.minecraft` que se puede copiar a la instancia.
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

    /// Nombre estable (el de la CLI y el JSON).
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
// Inspección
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
    /// Versión y loader deducidos del id y de `inheritsFrom`.
    pub game: GameVersion,
    /// Fecha de modificación del JSON de la versión (segundos Unix).
    pub modified_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DotMinecraftInfo {
    pub path: PathBuf,
    pub profiles: Vec<LauncherProfile>,
    pub versions: Vec<InstalledVersion>,
    pub sections: Vec<SectionInfo>,
    #[serde(flatten)]
    pub warnings: Warnings,
}

/// Directorio `.minecraft` por defecto del sistema.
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

/// Examina un `.minecraft`: perfiles, versiones instaladas y secciones
/// copiables con su tamaño.
pub async fn inspect_dot_minecraft(path: &Path) -> Result<DotMinecraftInfo> {
    let path = path.to_path_buf();
    blocking(move || inspect(&path).map(|(info, _)| info)).await
}

/// `launcher_profiles.json`: solo el mapa `profiles`.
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

/// `versions/<id>/<id>.json`: solo `inheritsFrom`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawVersion {
    inherits_from: Option<String>,
}

/// Lo que la inspección deja listo para copiar.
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

    let mut infos = Vec::new();
    let mut scanned = Vec::new();
    for section in Section::ALL {
        let mut tree = Tree::default();
        let present = tree
            .add_path(root, Path::new(section.rel_path()), &mut warnings)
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

    if versions.is_empty() && profiles.is_empty() && scanned.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{} does not look like a .minecraft directory (no versions/, launcher_profiles.json or content)",
            root.display()
        )));
    }
    Ok((
        DotMinecraftInfo {
            path: root.to_path_buf(),
            profiles,
            versions,
            sections: infos,
            warnings,
        },
        Scanned { sections: scanned },
    ))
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
            continue; // carpeta sin JSON: no es una versión instalada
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

/// Versión y loader a partir del id de una versión instalada.
///
/// Reconoce `fabric-loader-<v>-<mc>`, `quilt-loader-<v>-<mc>`,
/// `<mc>-forge-<v>` (y el antiguo `<mc>-forge<mc>-<v>`) y `neoforge-<v>`.
/// Un id con `inheritsFrom` que no encaja es `Custom`: se conserva el id en
/// `loader_version` para poder copiar esa versión tal cual.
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

/// Minecraft de una versión de NeoForge, al revés que `neoforge_prefix`:
/// `21.1.77` -> `1.21.1`; `20.2.3` -> `1.20.2`; `21.0.5` -> `1.21`; y por año
/// (`<mc>.<compilación>`) `26.2.0.5` -> `26.2`; `26.2.1.5` -> `26.2.1`. Otras
/// numeraciones (sin `inheritsFrom`) quedan sin mc.
fn neoforge_mc(version: &str) -> Option<String> {
    let mut parts = version.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    match major {
        // NeoForge no ha publicado compilaciones `20.1.x`: 1.20.1 usa la numeración de Forge (`47.x`).
        20 if minor == 1 => None,
        19..=21 if minor == 0 => Some(format!("1.{major}")),
        19..=21 => Some(format!("1.{major}.{minor}")),
        // Hasta el 46: el 47 es el NeoForge de 1.20.1, que sigue la numeración de Forge.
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
// Importación
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DotMinecraftImport {
    /// Carpeta `.minecraft`.
    pub source: PathBuf,
    /// Nombre de la instancia; `None` = `Minecraft <versión>`.
    pub name: Option<String>,
    /// Id de una versión instalada, id o nombre de un perfil, o una versión de
    /// Minecraft. `None` = la del perfil usado más recientemente (o la
    /// versión instalada más nueva).
    pub mc_version: Option<String>,
    /// Fuerza el loader. Si difiere del deducido, se descarta su versión.
    pub loader: Option<LoaderKind>,
    /// Qué copiar; vacío = todo lo que haya.
    pub sections: Vec<Section>,
    /// Solo calcula el plan.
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
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DotMinecraftPlan {
    pub source: PathBuf,
    pub name: String,
    /// Id que tendrá la instancia.
    pub new_id: String,
    pub game: GameVersion,
    /// Las secciones pedidas (con `present: false` las que no existen).
    pub sections: Vec<SectionInfo>,
    pub files: u64,
    pub bytes: u64,
    /// Se copia también `versions/<id>` (loader `Custom`).
    pub copies_version_dir: bool,
    #[serde(flatten)]
    pub warnings: Warnings,
}

#[derive(Debug, Clone, Serialize)]
pub struct DotMinecraftReport {
    pub plan: DotMinecraftPlan,
    /// Id de la instancia creada; `None` en simulación.
    pub imported: Option<String>,
    pub copied_files: u64,
}

struct Work {
    /// Slug del nombre, del que salió `plan.new_id` (`base` o `base-N`).
    base: String,
    tree: Tree,
    version_dir: Option<(PathBuf, Tree)>,
}

impl Core {
    /// Importa un `.minecraft` como instancia nueva (copia, no enlaza). Con
    /// `dry_run` solo devuelve el plan.
    pub async fn import_dot_minecraft(
        &self,
        opts: &DotMinecraftImport,
    ) -> Result<DotMinecraftReport> {
        let paths = self.paths().clone();
        let job = opts.clone();
        let (plan, work) = blocking(move || plan(&job, &paths)).await?;
        let report = DotMinecraftReport {
            plan,
            imported: None,
            copied_files: 0,
        };
        if opts.dry_run {
            return Ok(report);
        }
        self.run_planned_dot_minecraft(report, work).await
    }

    /// Copia lo que dice el plan a una carpeta oculta y la coloca como instancia. Si otro ocupó
    /// el id previsto mientras tanto, usa el siguiente libre (queda en el informe). Si se corta o
    /// falla a medias no queda ninguna carpeta que ocupe el id.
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
                    // La carpeta oculta es solo de esta importación.
                    let _ = tokio::fs::remove_dir_all(&staged).await;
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
        staged: &Path,
        progress: &std::sync::Arc<Progress>,
    ) -> Result<(String, u64)> {
        let base = work.base.clone();
        let (source, game_dir, data_root) = (
            plan.source.clone(),
            staged.join("game"),
            self.paths().root().to_path_buf(),
        );
        let prog = progress.clone();
        let copied = blocking(move || -> Result<u64> {
            let mut copied = copy_tree(&source, &game_dir, &work.tree, &prog)?;
            if let Some((_, tree)) = &work.version_dir {
                copied += copy_tree(&source, &data_root, tree, &prog)?;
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

fn plan(
    opts: &DotMinecraftImport,
    paths: &crate::paths::Paths,
) -> Result<(DotMinecraftPlan, Work)> {
    let source = fs::canonicalize(&opts.source).map_err(|e| Error::io(&opts.source, e))?;
    guard_overlap(&source, paths.root())?;
    let (info, scanned) = inspect(&source)?;
    let mut warnings = info.warnings.clone();

    let game = resolve_game(&info, opts)?;

    // Secciones elegidas, sin repetir y en el orden canónico.
    let wanted: HashSet<Section> = if opts.sections.is_empty() {
        Section::ALL.into_iter().collect()
    } else {
        opts.sections.iter().copied().collect()
    };
    let mut sections = Vec::new();
    let mut tree = Tree::default();
    for section in Section::ALL.into_iter().filter(|s| wanted.contains(s)) {
        match scanned.sections.iter().find(|(s, _)| *s == section) {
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

    // Una versión Custom (OptiFine, perfiles a mano…) solo existe aquí: se
    // copia su carpeta a `versions/` de la app si aún no está.
    let mut version_dir = None;
    if game.loader == LoaderKind::Custom
        && let Some(id) = game.loader_version.as_deref()
        && single_segment(id).is_ok()
        && info.versions.iter().any(|v| v.id == id)
        && !paths.versions_dir().join(id).exists()
    {
        let rel = PathBuf::from("versions").join(id);
        let mut t = Tree::default();
        t.add_path(&source, &rel, &mut warnings)
            .map_err(|e| Error::io(source.join(&rel), e))?;
        version_dir = Some((rel, t));
    }

    let name = opts
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map_or_else(|| format!("Minecraft {}", game.mc), str::to_owned);
    let base = slugify(&name);
    let new_id = alloc_id(paths, &base, &mut HashSet::new())?;

    let plan = DotMinecraftPlan {
        source,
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
            tree,
            version_dir,
        },
    ))
}

/// Versión de la instancia: la pedida o, por defecto, la del perfil usado
/// más recientemente (o la versión instalada más nueva).
fn resolve_game(info: &DotMinecraftInfo, opts: &DotMinecraftImport) -> Result<GameVersion> {
    let installed = |id: &str| info.versions.iter().find(|v| v.id == id);
    let from_profile = |p: &LauncherProfile| {
        p.last_version_id
            .as_deref()
            .and_then(installed)
            .map(|v| v.game.clone())
    };

    let mut game = match opts.mc_version.as_deref().map(str::trim) {
        Some(wanted) if !wanted.is_empty() => {
            if let Some(v) = installed(wanted) {
                v.game.clone()
            } else if let Some(game) = info
                .profiles
                .iter()
                .find(|p| p.id == wanted || p.name == wanted)
                .and_then(from_profile)
            {
                game
            } else {
                GameVersion {
                    mc: wanted.to_owned(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                }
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
                        .map(|v| v.game.clone())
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
        // Horizon necesita una build (`shard horizon create`): sin ella no existe.
        crate::loader::check_game(&game)?;
    }
    Ok(game)
}

/// `fuzz_json_red`: un `launcher_profiles.json` y un JSON de versión de
/// `.minecraft`. De un id de versión sale siempre un juego con Minecraft, y si
/// la versión trae `inheritsFrom` esa es la Minecraft.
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
    // Y el id suelto, que es lo que más se parece a los nombres de carpeta.
    let id = String::from_utf8_lossy(bytes);
    let g = infer_game(&id, None);
    let _ = crate::loader::check_game(&g);
    let _ = neoforge_mc(&id);
}

#[cfg(test)]
mod no_pisa {
    //! La importación solo escribe (y solo borra) en la carpeta que reservó ella:
    //! si entre el plan y la copia el usuario crea una instancia con el id
    //! previsto, la suya no se toca, ni al terminar ni al fallar.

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

        // El usuario crea «Mi mundo» mientras tanto.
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

    /// Un nombre que acaba en número sigue desde su propio id: `survival-2024` ocupado da
    /// `survival-2024-2` (como al crear), no `survival-2025`.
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

    #[test]
    fn forzar_el_loader_no_deja_una_instancia_incoherente() {
        let info = DotMinecraftInfo {
            path: PathBuf::new(),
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
        // Horizon sin build no existe: se rechaza en vez de guardar una instancia que no lanza.
        let err = resolve_game(&info, &con(LoaderKind::Horizon)).unwrap_err();
        assert_eq!(err.kind(), "invalid_input");
        // Los demás loaders quedan con su versión por elegir.
        for loader in [LoaderKind::Fabric, LoaderKind::NeoForge, LoaderKind::Forge] {
            let g = resolve_game(&info, &con(loader)).unwrap();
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
            // Esquema por año: `<mc>.<compilación>`, con parche 0 implícito.
            ("neoforge-26.2.0.5", Some("26.2")),
            ("neoforge-26.2.1.5", Some("26.2.1")),
            ("neoforge-26.1.0.0-beta", Some("26.1")),
            // Sin mc deducible (numeración de Forge o a medias): Custom.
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

        /// Lo que se infiere de ids con la forma de los reales cumple la invariante de las
        /// instancias (`loader::check_game`): las importaciones guardan sin pasar por ella.
        #[test]
        fn lo_inferido_es_coherente(
            mc in "1\\.(1[6-9]|2[0-1])(\\.[0-9]{1,2})?",
            // `20.1.x` aparte: es el límite entre NeoForge y la numeración de Forge de 1.20.1.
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
                // Sin `inheritsFrom` la mc sale del número de NeoForge.
                format!("neoforge-{loader}"),
                vanilla,
            ];
            for id in ids {
                let g = infer_game(&id, None);
                prop_assert!(crate::loader::check_game(&g).is_ok(), "{id}: {g:?}");
            }
        }

        /// `neoforge_mc` deshace `neoforge_prefix`: de la versión de Minecraft que
        /// el instalador usa para elegir el loader se vuelve a la misma al importar
        /// un perfil `neoforge-<versión>` sin `inheritsFrom`, sea cual sea el esquema.
        #[test]
        fn neoforge_ida_y_vuelta(
            mc in prop_oneof![
                "1\\.(19|20|21)",
                // Sin 1.20.1: NeoForge no publicó `20.1.x` (usa la numeración de Forge).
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
            // Y el perfil se reconoce como NeoForge de esa mc, no como Custom.
            let g = infer_game(&format!("neoforge-{version}"), None);
            prop_assert_eq!(g.loader, LoaderKind::NeoForge);
            prop_assert_eq!(g.mc, mc);
        }

        /// `fabric-loader-<loader>-<mc>` se entiende siempre igual.
        #[test]
        fn ids_de_fabric(loader in "[0-9][0-9a-z.+]{0,8}", mc in "[0-9a-z.-]{1,10}") {
            let g = infer_game(&format!("fabric-loader-{loader}-{mc}"), None);
            prop_assert_eq!(g.loader, LoaderKind::Fabric);
            prop_assert_eq!(g.mc, mc);
            prop_assert_eq!(g.loader_version, Some(loader));
        }
    }
}
