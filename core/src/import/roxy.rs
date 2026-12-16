//! Importador de Roxy Launcher 0.6.0 (docs/migracion.md).
//!
//! Principios: solo lectura sobre `.roxy`, sin secretos y primero simular.
//! Las instancias se localizan listando directorios
//! (`game/accounts/*/instances/*`); solo se abre `instance.json`,
//! `.modrinth_sources.json`, `backups/.backups.json` y el icono dentro de cada
//! instancia, más el contenido compartido (`libraries`, `assets`, `versions`,
//! `java`). Nunca se abre `session.json`, `launcher_account.json` ni
//! `latest_launch.log`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::common::{Progress, alloc_id, copy_file, copy_file_new, guard_overlap, split_jvm_args};

// Formato de `backups/<id>/backups.json`: ahora vive en el módulo de backups.
pub use crate::backup::{BackupEntry, BackupIndex};
// Se reexporta para no romper `lcore::import::{ContentFile, ContentIndex}`.
pub use crate::content::{ContentFile, ContentIndex};
use crate::fsutil::{blocking, mtime_secs, now_secs, write_json};
use crate::instance::{
    BackupSettings, GameVersion, INSTANCE_SCHEMA, ImportedFrom, Instance, JavaSettings, LoaderKind,
    TRASH_BACKUPS, WindowSettings, slugify,
};
use crate::launcher::Core;
use crate::notice::{self, Notice, Warnings};
use crate::paths::{Paths, safe_join, single_segment};
use crate::{Error, Result};

/// Valor de `imported_from.kind` de las instancias que vienen de Roxy.
pub const IMPORT_KIND: &str = "roxy";
/// Registro del último lanzamiento: puede llevar el token en la línea de
/// comandos, así que jamás se abre ni se copia.
const LAUNCH_LOG: &str = "latest_launch.log";
/// Tamaño máximo de un icono aceptado.
const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;

// ---------------------------------------------------------------------------
// API pública
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct RoxyImportOptions {
    /// Raíz de datos de Roxy (por defecto `~/.local/share/.roxy`).
    pub source_root: PathBuf,
    /// Solo calcula el plan; no escribe nada.
    pub dry_run: bool,
    /// Incluye las instancias de la papelera de Roxy (`deletedAt`).
    pub include_trash: bool,
    /// No importa los backups.
    pub skip_backups: bool,
    /// No copia `logs/` ni `crash-reports/`.
    pub skip_logs: bool,
    /// Reimporta aunque la instancia ya se hubiera importado (con id nuevo).
    pub force: bool,
    /// Enlaza (o copia, si no se puede enlazar) librerías, assets, jars de
    /// versión y Java. Con `false` no se importa nada de eso y se volverá a
    /// descargar.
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

/// `~/.local/share/.roxy` (o el equivalente del SO).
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
    /// Id que tendrá (o que ya tiene, si se omite por estar importada). Vacío
    /// si se omite por otra causa.
    pub new_id: String,
    pub mc: String,
    pub loader: String,
    /// Archivos que se copian a `game/` (sin las exclusiones).
    pub files: u64,
    pub bytes: u64,
    pub backups: usize,
    /// `Some` = no se importa, con el motivo.
    pub skipped_reason: Option<String>,
    /// El mismo motivo con su tipo estable (para que la UI lo traduzca).
    pub skipped_notice: Option<Notice>,
}

/// Contenido compartido que falta en el destino (lo que ya está, con el mismo
/// tamaño, no se cuenta).
#[derive(Debug, Clone, Default, Serialize)]
pub struct SharedPlan {
    pub libraries_files: u64,
    pub libraries_bytes: u64,
    pub assets_files: u64,
    pub assets_bytes: u64,
    pub version_jars: u64,
    /// Versiones de Java que se copiarán (las que no existen en el destino).
    pub java_majors: Vec<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportReport {
    pub plan: ImportPlan,
    /// Ids nuevos de las instancias importadas.
    pub imported: Vec<String>,
    pub linked_files: u64,
    pub copied_files: u64,
}

impl Core {
    /// Calcula qué se importaría, sin escribir nada.
    pub async fn plan_roxy_import(&self, opts: &RoxyImportOptions) -> Result<ImportPlan> {
        Ok(self.scan_roxy(opts).await?.0)
    }

    /// Importa desde Roxy. Con `dry_run` solo devuelve el plan.
    pub async fn import_roxy(&self, opts: &RoxyImportOptions) -> Result<ImportReport> {
        let (mut plan, work) = self.scan_roxy(opts).await?;
        let mut report = ImportReport {
            plan: ImportPlan::default(),
            imported: Vec::new(),
            linked_files: 0,
            copied_files: 0,
        };
        if opts.dry_run {
            report.plan = plan;
            return Ok(report);
        }

        let events = self.inner.events.clone();
        let progress = Arc::new(Progress::new(events.clone(), work.total_units));
        let result = self
            .run_roxy_import(opts, work, &mut plan, &mut report, &progress)
            .await;
        progress.finish(&result);
        report.plan = plan;
        result.map(|()| report)
    }

    async fn scan_roxy(&self, opts: &RoxyImportOptions) -> Result<(ImportPlan, Work)> {
        let existing = self.imported_ids(IMPORT_KIND).await?;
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
        for iw in &work.instances {
            let (id, done) = self.import_one(iw, opts, progress).await?;
            // El id puede diferir del previsto si otro lo ocupó mientras tanto.
            if let Some(p) = plan
                .instances
                .iter_mut()
                .find(|p| p.skipped_reason.is_none() && p.source_dir == iw.src_dir)
            {
                p.new_id.clone_from(&id);
            }
            report.imported.push(id);
            report.copied_files += done.copied;
            report.linked_files += done.linked;
            plan.warnings.extend(done.warnings);
        }
        if opts.link_shared {
            let paths = self.paths().clone();
            let shared = work.shared;
            let progress = progress.clone();
            let done = blocking(move || run_shared(&shared, &paths, &progress)).await?;
            report.copied_files += done.copied;
            report.linked_files += done.linked;
            plan.warnings.extend(done.warnings);
        }
        Ok(())
    }

    /// Importa una instancia y devuelve su id. La copia (con sus backups) a una carpeta oculta y
    /// la coloca con el id previsto (si otro lo ocupó, con el siguiente libre). Si se corta o falla
    /// a medias no queda ninguna carpeta que ocupe el id. Al fallar borra la oculta, que es solo
    /// suya.
    async fn import_one(
        &self,
        iw: &Arc<InstWork>,
        opts: &RoxyImportOptions,
        progress: &Arc<Progress>,
    ) -> Result<(String, Done)> {
        let staged = self.import_staging_dir().await?;
        let result = self.import_one_inner(iw, opts, progress, &staged).await;
        if result.is_err() {
            let _ = tokio::fs::remove_dir_all(&staged).await;
        }
        result
    }

    async fn import_one_inner(
        &self,
        iw: &Arc<InstWork>,
        opts: &RoxyImportOptions,
        progress: &Arc<Progress>,
        staged: &Path,
    ) -> Result<(String, Done)> {
        // Los backups van con la instancia y `place_imported` los pasa a `backups/<id>`.
        let backups_dst = staged.join(TRASH_BACKUPS);
        // Los avisos llevan el id previsto: el definitivo se sabe al colocarla.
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

        // Backups: lista convertida.
        if !opts.skip_backups && !iw.backups.is_empty() {
            let index = BackupIndex {
                schema: crate::backup::BACKUP_SCHEMA,
                entries: iw.backups.iter().map(|b| b.entry.clone()).collect(),
            };
            write_json(&backups_dst.join("backups.json"), &index).await?;
        }

        let instance = map_instance(&iw.raw, &iw.original_id, id, &iw.src_dir);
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

/// Quita el `-<epoch>` final del id de Roxy.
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
        // Vanilla no tiene versión de loader aunque el archivo traiga una.
        loader_version: raw
            .loader_version
            .clone()
            .filter(|v| !v.is_empty() && loader != LoaderKind::Vanilla),
        extra: Default::default(),
    };
    // Un loader de otra Minecraft (NeoForge 21.1.77 con 1.21.4) se descarta, como en Prism:
    // la instancia queda con la versión más reciente del loader.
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
// Recorrido del disco
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Kind {
    Dir,
    File,
    Symlink {
        /// Destino con el que se recrea en la copia: el texto original si es
        /// relativo, solo sube al principio, no pasa de la raíz y ninguno de
        /// sus componentes es un enlace; si no, uno relativo recalculado. Un
        /// enlace que sube por encima de la raíz y vuelve a entrar
        /// (`../<raíz>/x`), que sube tras pasar por otro enlace (`r/../x`) o
        /// que pasa por uno que no se recrea (`arriba/x`, con `arriba -> ..`),
        /// no resolvería igual en la copia. Solo hay enlaces a lo que también
        /// se copia: uno a algo que el filtro descarta (`logs/`, `backups/`)
        /// quedaría roto y se omite.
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
    /// Ignora los enlaces simbólicos.
    Skip,
    /// Los conserva si su destino queda dentro de la raíz y también se copia;
    /// si no, los omite con un aviso.
    KeepInside,
}

/// Recorre `root` (sin seguir enlaces) en preorden. `include(rel, es_dir)`
/// decide qué se descarta.
fn walk_tree(
    root: &Path,
    include: &dyn Fn(&Path, bool) -> bool,
    links: Links,
    warnings: &mut Warnings,
) -> io::Result<Vec<Entry>> {
    let canon_root = fs::canonicalize(root)?;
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
) -> io::Result<()> {
    let dir = root.join(rel_dir);
    let mut names: Vec<_> = fs::read_dir(&dir)?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<io::Result<_>>()?;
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
            Err(e) => return Err(e),
        };
        let ft = meta.file_type();
        if !include(&rel, ft.is_dir()) {
            continue;
        }
        if ft.is_symlink() {
            if links == Links::KeepInside {
                symlink_entry(&path, &rel, canon_root, include, warnings, out)?;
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

/// Si el recorrido copia `inside` (relativo a la raíz; `canon`, su ruta
/// absoluta): cada carpeta por la que pasa y él mismo tienen un nombre válido
/// y pasan el filtro, y es un archivo o una carpeta.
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

/// Lo que se descarta al copiar una instancia de Roxy.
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

struct InstWork {
    src_dir: PathBuf,
    raw: RoxyInstance,
    original_id: String,
    new_id: String,
    /// Slug del que salió `new_id` (`base` o `base-N`).
    base: String,
    entries: Vec<Entry>,
    backups: Vec<BackupFile>,
    icon_src: Option<PathBuf>,
}

struct BackupFile {
    path: PathBuf,
    name: String,
    /// Tamaño real del zip.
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
    /// Archivos que se van a crear (para el progreso).
    total_units: u64,
}

fn scan(
    opts: &RoxyImportOptions,
    paths: &Paths,
    existing: &HashMap<String, String>,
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

    for (_, account) in list_dirs(&game.join("accounts"), &mut plan.warnings)? {
        for (dir_name, dir) in list_dirs(&account.join("instances"), &mut plan.warnings)? {
            scan_instance(
                &dir_name,
                &dir,
                opts,
                paths,
                existing,
                &mut reserved,
                &mut plan,
                &mut work,
            )?;
        }
    }
    if opts.link_shared {
        scan_shared(&game, paths, &mut plan, &mut work)?;
    }

    work.total_units += work
        .instances
        .iter()
        .map(|i| stats(&i.entries).0 + i.backups.len() as u64)
        .sum::<u64>();
    Ok((plan, work))
}

/// Subdirectorios reales (no enlaces) con nombre válido, ordenados. Si `dir`
/// no existe, lista vacía.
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
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            out.push((name.to_owned(), entry.path()));
        }
    }
    out.sort();
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn scan_instance(
    dir_name: &str,
    dir: &Path,
    opts: &RoxyImportOptions,
    paths: &Paths,
    existing: &HashMap<String, String>,
    reserved: &mut HashSet<String>,
    plan: &mut ImportPlan,
    work: &mut Work,
) -> Result<()> {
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
            return Ok(());
        }
        Err(e) => {
            plan.instances
                .push(skipped(dir_name, notice::instance_json_unreadable(e)));
            return Ok(());
        }
    };
    let raw: RoxyInstance = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(e) => {
            plan.instances
                .push(skipped(dir_name, notice::instance_json_invalid(e)));
            return Ok(());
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
    } else if let Some(id) = existing.get(&original_id).filter(|_| !opts.force) {
        planned.new_id = id.clone();
        Some(notice::already_imported(id))
    } else {
        None
    };
    if let Some(why) = skip {
        planned.skipped_reason = Some(why.message.clone());
        planned.skipped_notice = Some(why);
        plan.instances.push(planned);
        return Ok(());
    }

    let base = slugify(strip_epoch(&original_id));
    let new_id = alloc_id(paths, &base, reserved)?;
    let filter = instance_filter(opts.skip_logs);
    let entries = walk_tree(dir, &filter, Links::KeepInside, &mut plan.warnings)
        .map_err(|e| Error::io(dir, e))?;
    let (files, bytes) = stats(&entries);
    let backups = if opts.skip_backups {
        Vec::new()
    } else {
        scan_backups(dir, &mut plan.warnings)
    };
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
        new_id,
        base,
        entries,
        backups,
        icon_src,
    }));
    Ok(())
}

/// `backups/backup-*.zip` + `.backups.json`. Los zip sin entrada se
/// describen a partir del archivo; las entradas sin zip se descartan.
fn scan_backups(dir: &Path, warnings: &mut Warnings) -> Vec<BackupFile> {
    let bdir = dir.join("backups");
    let Ok(rd) = fs::read_dir(&bdir) else {
        return Vec::new();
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
    for entry in rd.flatten() {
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
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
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
    out
}

/// Icono de la instancia, solo si es un archivo normal dentro de ella.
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

fn scan_shared(game: &Path, paths: &Paths, plan: &mut ImportPlan, work: &mut Work) -> Result<()> {
    let all = |_: &Path, _: bool| true;
    let mut add_tree =
        |src: PathBuf, dst: PathBuf, warnings: &mut Warnings| -> Result<(u64, u64)> {
            let mut files = 0;
            let mut bytes = 0;
            if !src.is_dir() {
                return Ok((0, 0));
            }
            let entries =
                walk_tree(&src, &all, Links::Skip, warnings).map_err(|e| Error::io(&src, e))?;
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
            Ok((files, bytes))
        };

    let (f, b) = add_tree(
        game.join("libraries"),
        paths.libraries_dir(),
        &mut plan.warnings,
    )?;
    plan.shared.libraries_files = f;
    plan.shared.libraries_bytes = b;

    for sub in ["indexes", "objects"] {
        let (f, b) = add_tree(
            game.join("assets").join(sub),
            paths.assets_dir().join(sub),
            &mut plan.warnings,
        )?;
        plan.shared.assets_files += f;
        plan.shared.assets_bytes += b;
    }

    // Jars de versión: `versions/<id>/<id>.jar` (Roxy no guarda el JSON).
    for (id, dir) in list_dirs(&game.join("versions"), &mut plan.warnings)? {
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

    // Java: solo las versiones que no existen en el destino.
    for (name, dir) in list_dirs(&game.join("java"), &mut plan.warnings)? {
        let Ok(major) = name.parse::<u32>() else {
            continue;
        };
        if paths.java_dir().join(&name).exists() {
            continue;
        }
        let entries = walk_tree(&dir, &all, Links::KeepInside, &mut plan.warnings)
            .map_err(|e| Error::io(&dir, e))?;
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
    Ok(())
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

/// Enlace duro; si falla (otro disco, permisos), copia. No toca un destino que
/// ya existe con el mismo tamaño.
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
        Err(_) => {
            copy_file(src, dst)?;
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

/// Si el texto de `target` (relativo, desde la carpeta de `rel`) se resuelve
/// igual en cualquier copia: solo `..` al principio y sin pasar por encima de
/// la raíz. Los ancestros de `rel` son carpetas reales, así que esos `..` suben
/// por ellas; un `..` después de un nombre sube desde donde esté ese nombre, y
/// si es un enlace, desde su destino (`r -> .` o `a/b/q -> ../../c`), que puede
/// quedar más arriba que el propio enlace y salirse de la raíz.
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

/// Si el texto de `target`, que ya cumple `stays_in_root`, no pasa por ningún
/// enlace: con los `..` solo al principio, sube por carpetas reales y luego
/// baja por nombres, así que si su normalización léxica desde la carpeta de
/// `rel` (quitando `.` y aplicando `..`) es justo `inside`, la ruta canónica a
/// la que resuelve, esos nombres no son enlaces. Sin esa condición no basta:
/// `x/r/../z`, con `x/r -> ../x/sub`, pasa por `r` y su forma léxica también
/// es `x/z`. Si pasara por un enlace (que quizá el recorrido omita por apuntar
/// fuera de la raíz), en la copia no existiría y el enlace quedaría roto.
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

/// Destino relativo para que el enlace `rel` resuelva a `inside` (ambos
/// relativos a la raíz): sube hasta la raíz y baja. Relativo y no absoluto,
/// para que sobreviva a mover o renombrar la carpeta copiada.
fn relative_link(rel: &Path, inside: &Path) -> PathBuf {
    let ups = rel.parent().map_or(0, |p| p.components().count());
    let mut target: PathBuf = std::iter::repeat_n("..", ups).collect();
    target.push(inside);
    if target.as_os_str().is_empty() {
        target.push(".");
    }
    target
}

/// Una entrada que ya existe en el destino (vacío al empezar): otra del origen
/// cayó en el mismo nombre, en un disco que no distingue mayúsculas o acentos.
fn choque(src: &Path, path: &Path, e: io::Error) -> Error {
    if e.kind() == io::ErrorKind::AlreadyExists {
        let msg = "two source entries clash at the destination (does the disk ignore letter case?)";
        Error::io(src, io::Error::new(io::ErrorKind::AlreadyExists, msg))
    } else {
        Error::io(path, e)
    }
}

/// Copia las entradas de `src_root` a `dst_root`. Devuelve los archivos creados.
/// Cada entrada se crea nueva (`create_dir`, `create_new`): si su nombre ya
/// existe, falla en vez de seguirlo, así nunca escribe a través de un enlace.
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

/// Copia `game/`, el icono y los backups de una instancia (todo menos los
/// JSON, que escribe quien llama).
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

    // Verificación: lo copiado debe coincidir con lo planeado. Las diferencias
    // se avisan (Roxy puede estar escribiendo), no abortan.
    let mut ignored = Warnings::default();
    let copied = walk_tree(&game_dir, &|_, _| true, Links::KeepInside, &mut ignored)
        .map_err(|e| Error::io(&game_dir, e))?;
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
            match link_or_copy(&backup.path, &dst, backup.size)
                .map_err(|e| Error::io(&backup.path, e))?
            {
                LinkOutcome::Linked => done.linked += 1,
                LinkOutcome::Copied => done.copied += 1,
                LinkOutcome::Skipped => {}
            }
            progress.tick(1);
        }
    }
    Ok(done)
}

/// Enlaza el contenido compartido y copia las versiones de Java que falten.
fn run_shared(shared: &SharedWork, paths: &Paths, progress: &Progress) -> Result<Done> {
    let mut done = Done::default();
    for job in &shared.links {
        match link_or_copy(&job.src, &job.dst, job.size).map_err(|e| Error::io(&job.src, e))? {
            LinkOutcome::Linked => done.linked += 1,
            LinkOutcome::Copied => done.copied += 1,
            LinkOutcome::Skipped => {}
        }
        progress.tick(1);
    }

    for job in &shared.java {
        let java_dir = paths.java_dir();
        let dst = java_dir.join(job.major.to_string());
        if dst.exists() {
            continue;
        }
        // Se copia a un temporal y se renombra: nunca queda una Java a medias.
        let tmp = java_dir.join(format!(".{}.importando", job.major));
        if tmp.exists() {
            fs::remove_dir_all(&tmp).map_err(|e| Error::io(&tmp, e))?;
        }
        done.copied += copy_entries(&job.src, &tmp, &job.entries, progress)?;
        fs::rename(&tmp, &dst).map_err(|e| Error::io(&dst, e))?;
    }
    Ok(done)
}

/// `fuzz_json_red`: lo que Roxy deja en disco como JSON: `instance.json`,
/// `.backups.json` y `.modrinth_sources.json`. La instancia que sale de un
/// `instance.json` se escribe y se lee igual, con un id usable como carpeta; el
/// `content.json` sale con una entrada por clave y sin romper los `.disabled`.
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
        // Vanilla con una versión de loader sobrante (o vacía): se importa sin ella.
        for v in [Some("0.16.1"), Some(""), None] {
            let g = juego("vanilla", v, "1.21.1");
            assert_eq!(g.loader_version, None, "{v:?}");
            assert!(crate::loader::check_game(&g).is_ok());
        }
        // Un loader real conserva su versión.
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
        // 1.20.1 usa las compilaciones 47.x.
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

            /// Con cualquier mezcla de loader, versión de loader y Minecraft, lo importado
            /// pasa `check_game`; si ya era coherente, la versión se conserva.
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
                // Si el original ya era coherente, la versión no se pierde.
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
    //! La importación solo escribe (y solo borra) en lo que reservó ella: si
    //! entre el plan y la copia el usuario crea una instancia con el id previsto
    //! (o aparecen sus backups), nada de eso se toca, ni al terminar ni al fallar.

    use super::*;
    use crate::Options;
    use crate::instance::NewInstance;
    use crate::secrets::MemoryStore;

    fn escribir(path: &Path, contenido: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contenido).unwrap();
    }

    /// Qué aparece en el destino después del plan.
    #[derive(Clone, Copy)]
    enum Ajeno {
        /// Una instancia con el id previsto.
        Instancia,
        /// Solo `backups/<id>` (restos de una instancia borrada).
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
        let (mut plan, work) = blocking(move || scan(&job, &paths, &HashMap::new()))
            .await
            .unwrap();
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

        /// El icono solo puede ser un archivo de dentro de la instancia.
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

/// Los enlaces que se recrean en la copia se resuelven dentro de ella, en el
/// mismo sitio relativo que en el origen, también tras renombrar la carpeta
/// copiada; los que no podrían, se omiten.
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

    /// `<tmp>/instances/foo` con carpetas, un archivo, un enlace interno `s`,
    /// lo que `instance_filter` descarta (`backups/`, `logs/`) y una carpeta
    /// hermana `otro` (fuera de la raíz) con un enlace `vuelta` que vuelve a
    /// entrar.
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
        // Una entrada de la carpeta hermana que vuelve a entrar en la raíz.
        symlink("../foo/mundos", tmp.join("instances/otro/vuelta")).unwrap();
        root
    }

    /// Recorre `src` (con `instance_filter` si `filtra`), copia a una carpeta
    /// oculta, la mueve a `dst` como hace la importación y comprueba cada
    /// enlace recreado. Devuelve cuántos hay.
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
        // Lo que verifica `copy_instance`: la copia tiene lo planeado.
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
        // El caso de la ficha: `saves -> ../foo/mundos` (dentro, en el origen).
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("../foo/mundos", src.join("saves")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(2));
    }

    #[test]
    fn sube_tras_un_enlace_interno_a_la_raiz() {
        // `r -> .` hace que `r/..` sea la carpeta que contiene a la raíz: el
        // texto parece quedarse dentro, pero resuelve fuera de ella.
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink(".", src.join("r")).unwrap();
        symlink("r/../foo/mundos", src.join("saves")).unwrap();
        // En la copia existe una carpeta `foo/mundos` hermana de `game/`.
        let dst = tmp.path().join("shard/instances/foo-2/game");
        fs::create_dir_all(dst.parent().unwrap().join("foo/mundos")).unwrap();
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(3));
    }

    #[test]
    fn sube_tras_un_enlace_interno_a_una_carpeta_mas_alta() {
        // `a/b/q -> ../../c` resuelve a `c`, dos niveles más arriba que el
        // enlace; los dos `..` que siguen a `q` suben desde `c`, no desde `a/b`.
        let tmp = tempfile::tempdir().unwrap();
        let src = origen(tmp.path());
        symlink("../../c", src.join("a/b/q")).unwrap();
        symlink("a/b/q/../../foo/mundos", src.join("saves")).unwrap();
        let dst = tmp.path().join("shard/instances/foo-2/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(3));
    }

    #[test]
    fn pasa_por_un_enlace_que_sale_y_vuelve_a_entrar() {
        // `ext` sale de la raíz y se omite; `saves` lo cruza sin ningún `..`
        // en su texto, pero la copia no tiene `ext` ni `otro`.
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
        // `arriba -> ..` resuelve fuera de la raíz y se omite; `saves` pasa
        // por él y vuelve a entrar.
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
        // Los relativos que no salen de la raíz conservan su texto.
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
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(1)); // solo `s`
        assert!(fs::symlink_metadata(dst.join("fuera")).is_err());
    }

    #[test]
    fn sube_tras_una_carpeta_que_no_se_copia() {
        // `backups/..` es la raíz en el origen, pero `backups/` no se copia.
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
        assert_eq!(copia_y_comprueba(&src, &dst, true), Ok(1)); // solo `s`
        // Sin filtro (`logs/` se copia) se conservan.
        let dst = tmp.path().join("shard/instances/foo-3/game");
        assert_eq!(copia_y_comprueba(&src, &dst, false), Ok(3));
    }

    #[test]
    fn java_con_enlaces_sobrevive_al_renombrado() {
        // Los enlaces se escriben en un temporal que luego se renombra.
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
        run_shared(&shared, &paths, &progress).unwrap();
        let destino = paths.java_dir().join("17");
        for enlace in ["bin/rel", "bin/abs"] {
            assert_eq!(
                fs::read(destino.join(enlace)).unwrap(),
                b"x",
                "{enlace} debe resolverse tras el renombrado"
            );
        }
    }

    /// Enlaces internos que pueden existir en el origen: apuntan a la raíz, a
    /// carpetas más altas que ellos mismos o a otro enlace, o salen de la raíz.
    /// Es lo que hace que un `..` posterior suba desde un sitio distinto al
    /// que dice el texto, o que el texto pase por un enlace que no se recrea.
    const PREVIOS: [(&str, &str); 8] = [
        ("r", "."),
        ("a/b/q", "../../c"),
        ("a/arriba", ".."),
        ("links/h", "../a"),
        ("c/m", "../mundos"),
        ("a/cadena", "b"),
        // Salen de la raíz: el recorrido los omite, pero los textos que
        // pasan por ellos (`ext/vuelta`, `arriba/foo/mundos`) siguen
        // resolviendo en el origen.
        ("ext", "../otro"),
        ("arriba", ".."),
    ];

    /// Dónde se pone el enlace que se prueba.
    const DONDE: [&str; 5] = ["l", "links/l", "a/b/l", "c/l", "a/l"];

    #[derive(Debug, Clone)]
    struct Caso {
        previos: Vec<bool>,
        donde: usize,
        /// Un destino absoluto (desde la raíz) o relativo (desde la carpeta
        /// del enlace).
        absoluto: bool,
        /// Si se recorre con `instance_filter`, que descarta `backups/` y `logs/`.
        filtra: bool,
        /// Cada número elige un paso del recorrido que arma el texto.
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

    /// Texto de un destino que resuelve: camina desde `inicio` por el disco
    /// real, eligiendo en cada paso `..` o una entrada de la carpeta donde
    /// está (siguiendo los enlaces, como el kernel), sin pasar de `techo`. Así
    /// salen `..` tras enlaces, subidas por encima de la raíz y vueltas a
    /// entrar, que un texto al azar casi nunca resuelve.
    fn camina(inicio: &Path, techo: &Path, pasos: &[usize]) -> PathBuf {
        let mut texto = PathBuf::new();
        let mut actual = fs::canonicalize(inicio).unwrap();
        for paso in pasos {
            if !actual.is_dir() {
                break;
            }
            // `..` pesa doble: es lo que más se parece a los casos de interés.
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
                // Los enlaces pesan doble: es por donde se cuelan los `..`.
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

    /// Qué pasó con el enlace probado.
    #[derive(Debug, PartialEq)]
    enum Destino {
        /// El recorrido lo descartó (roto, fuera de la raíz o a algo que no se
        /// copia).
        Omitido,
        /// Se recreó con su texto original.
        Conservado,
        /// Se recreó con otro texto.
        Reescrito,
    }

    /// Arma el origen del caso, lo copia y comprueba todos sus enlaces.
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
        // La copia cuelga de una ruta con otra profundidad y otros nombres;
        // `foo` existe a su lado para que un enlace que se escapa encuentre algo.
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

        /// Cualquier enlace (relativo o absoluto, con `..` tras otros enlaces
        /// o tras lo que el filtro descarta) que el recorrido acepte queda, en
        /// la copia ya renombrada, en el mismo sitio relativo que en el origen,
        /// y la copia tiene lo planeado.
        #[test]
        fn enlaces_recreados_quedan_dentro(caso in casos()) {
            let res = ejecuta(&caso);
            prop_assert!(res.is_ok(), "{:?}: {:?}", caso, res);
        }
    }

    /// La propiedad anterior no pasa en vacío: con su semilla, muchos casos
    /// recrean el enlace, y de ellos varios conservan el texto y varios lo
    /// reescriben, también con el filtro de la instancia.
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

/// La copia nunca escribe a través de un enlace del destino. En un disco que
/// no distingue mayúsculas (o acentos), dos entradas del origen pueden caer en
/// el mismo nombre: si la primera es un enlace, la segunda no debe seguirlo.
#[cfg(test)]
mod choques {
    use super::*;
    use crate::events::EventBus;

    /// Crea el enlace `link -> target`; `Err` si el sistema no deja (Windows
    /// sin permiso de enlaces).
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
        // Como si otra entrada del origen ya hubiera dejado en el destino un
        // enlace con el mismo nombre (una carpeta y un archivo).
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

    /// El choque real: un origen de Linux con `X -> .` y una carpeta `x/`
    /// copiado a APFS. Aquí el origen no puede tener los dos nombres, así que
    /// `X` se añade al plan como lo dejaría el escaneo en Linux.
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
        // Nada cae en `game/` a través de `X`, ni queda un `l -> ../m` que
        // resolvería fuera de `game/`.
        assert_eq!(nombres(&oculta), ["game"]);
        assert!(fs::symlink_metadata(game.join("f.txt")).is_err());
        assert!(fs::symlink_metadata(game.join("l")).is_err());
        let err = r.expect_err("la copia debe fallar al chocar").to_string();
        assert!(err.contains("clash"), "{err}");
    }
}
