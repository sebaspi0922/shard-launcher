//! Instances: `instances/<id>/{instance.json, content.json, icon.png, logs/, game/}`
//! (docs/arquitectura.md §4). When deleted they go to `trash/<id>__<epoch>/` for 30 days.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{
    blocking, mtime_secs, now_secs, read_json, sync_dir, sync_tree, write_atomic_std, write_json,
    write_json_std,
};
use crate::import::common::copy_folder;
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

pub const INSTANCE_SCHEMA: u32 = 1;
pub const TRASH_RETENTION_SECS: i64 = 30 * 24 * 3600;
const TRASH_SEPARATOR: &str = "__";
/// Folder, inside the instance in the trash, with its backups.
pub(crate) const TRASH_BACKUPS: &str = ".backups";
/// Prefix of the folders of `instances/` (and `backups/`) where an import or a modpack is prepared,
/// of `hosting/` for a new server, and of what goes to the trash or comes back from another disk.
const IMPORT_STAGING: &str = ".importando-";
/// After this, that folder belongs to an import or a modpack that was interrupted.
const IMPORT_STAGING_MAX_SECS: i64 = 24 * 3600;
/// Inside that folder: whoever fills it keeps this file locked (see `Staging`).
pub(crate) const IMPORT_STAGING_LOCK: &str = ".in-use";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LoaderKind {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    LabyMod,
    Custom,
    /// Horizon (Rust) client; `loader_version` is the build tag.
    Horizon,
    /// Minecraft Bedrock with an external engine; `loader_version` is the engine and `mc` the
    /// version (`latest` = the one the engine has). See `crate::bedrock`.
    Bedrock,
}

impl LoaderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LoaderKind::Vanilla => "vanilla",
            LoaderKind::Fabric => "fabric",
            LoaderKind::Quilt => "quilt",
            LoaderKind::Forge => "forge",
            LoaderKind::NeoForge => "neoforge",
            LoaderKind::LabyMod => "labymod",
            LoaderKind::Custom => "custom",
            LoaderKind::Horizon => "horizon",
            LoaderKind::Bedrock => "bedrock",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "vanilla" => LoaderKind::Vanilla,
            "fabric" => LoaderKind::Fabric,
            "quilt" => LoaderKind::Quilt,
            "forge" => LoaderKind::Forge,
            "neoforge" => LoaderKind::NeoForge,
            "labymod" => LoaderKind::LabyMod,
            "custom" => LoaderKind::Custom,
            "horizon" => LoaderKind::Horizon,
            "bedrock" => LoaderKind::Bedrock,
            _ => return None,
        })
    }

    /// Like `parse`, but with the invalid-input error that the CLI, the MCP and the UI show.
    pub fn parse_or_err(s: &str) -> Result<Self> {
        Self::parse(s).ok_or_else(|| Error::InvalidInput(format!("unknown loader: {s}")))
    }
}

/// Game edition that an instance opens. It is derived from the loader: it is not saved in
/// `instance.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Java,
    Bedrock,
    Horizon,
}

impl Edition {
    pub const ALL: [Edition; 3] = [Edition::Java, Edition::Bedrock, Edition::Horizon];

    pub fn as_str(self) -> &'static str {
        match self {
            Edition::Java => "java",
            Edition::Bedrock => "bedrock",
            Edition::Horizon => "horizon",
        }
    }

    /// In any case, like [`LoaderKind::parse`].
    pub fn parse(s: &str) -> Option<Edition> {
        match s.to_ascii_lowercase().as_str() {
            "java" => Some(Edition::Java),
            "bedrock" => Some(Edition::Bedrock),
            "horizon" => Some(Edition::Horizon),
            _ => None,
        }
    }
}

impl LoaderKind {
    /// The edition this loader opens: Bedrock and Horizon are their own; the rest is Java.
    pub fn edition(&self) -> Edition {
        match self {
            LoaderKind::Bedrock => Edition::Bedrock,
            LoaderKind::Horizon => Edition::Horizon,
            _ => Edition::Java,
        }
    }
}

/// Like `parse`: a hand-edited `instance.json` with "Fabric" is still the same instance and
/// does not disappear from the list. On save it is written in lowercase. The error is the one
/// from `parse_or_err`, so it does not repeat the list of variants.
impl<'de> Deserialize<'de> for LoaderKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        LoaderKind::parse_or_err(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameVersion {
    pub mc: String,
    pub loader: LoaderKind,
    #[serde(default)]
    pub loader_version: Option<String>,
    /// Fields that this version does not know (written by a newer Shard); they are kept as they
    /// are, like `Instance::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JavaSettings {
    /// Specific Java for this instance; `None` = automatic.
    pub path: Option<PathBuf>,
    /// `None` = valor global.
    pub memory_mb: Option<u32>,
    /// `None` = argumentos globales; `Some(vec![])` = ninguno.
    pub jvm_args: Option<Vec<String>>,
    /// Fields that this version does not know (written by a newer Shard); they are kept as they
    /// are, like `Instance::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fullscreen: bool,
    /// Fields that this version does not know (written by a newer Shard); they are kept as they
    /// are, like `Instance::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSettings {
    pub auto: bool,
    pub interval_hours: Option<u32>,
    pub max_count: Option<u32>,
    /// Fields that this version does not know (written by a newer Shard); they are kept as they
    /// are, like `Instance::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedFrom {
    /// `roxy`, `dot-minecraft`, `prism`…
    pub kind: String,
    pub original_id: String,
    /// Folder it came from, where the id is not enough: Roxy's, relative to its `accounts/`. In
    /// Roxy two instances share the id if one is a copy made by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Fields that this version does not know (written by a newer Shard); they are kept as they
    /// are, like `Instance::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instance {
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub game: GameVersion,
    pub created_at: i64,
    #[serde(default)]
    pub last_played: Option<i64>,
    #[serde(default)]
    pub playtime_seconds: u64,
    #[serde(default)]
    pub java: JavaSettings,
    #[serde(default)]
    pub window: WindowSettings,
    #[serde(default)]
    pub backups: BackupSettings,
    #[serde(default)]
    pub dev_console: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<ImportedFrom>,
    /// Top-level fields that this version does not know (written by a newer Shard). They are saved
    /// as they are when the file is rewritten, so that an old version does not delete them; `game`,
    /// `java`, `window`, `backups` and `imported_from` do the same with theirs. Numbers that do not
    /// fit in `i64`/`u64` are not exact either (they go to `f64`: `1e20` loses zeros, a 128-bit
    /// integer is rounded), nor are decimals with more than ~17 digits; integers and texts are kept
    /// as they are.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// The most characters of a name that comes in with a new instance or with `servers.dat`.
pub(crate) const MAX_NAME: usize = 200;

/// A name from outside (a modpack, another launcher, `servers.dat`) as it is shown and saved: one
/// line, without control characters and at most [`MAX_NAME`] characters.
pub(crate) fn one_line_name(name: &str) -> String {
    let clean: String = name
        .trim()
        .chars()
        .take(MAX_NAME)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    clean.trim().to_owned()
}

/// Data to create an instance.
#[derive(Debug, Clone)]
pub struct NewInstance {
    pub name: String,
    pub game: GameVersion,
}

/// Instancia en la papelera.
#[derive(Debug, Clone, Serialize)]
pub struct TrashedInstance {
    /// Nombre de la carpeta en `trash/`.
    pub trash_id: String,
    pub instance: Instance,
    pub deleted_at: i64,
}

/// Name → folder identifier: ASCII lowercase and hyphens.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = deunicode_basic(c);
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut slug: String = out.trim_matches('-').chars().take(48).collect();
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "instancia".into()
    } else if es_reservado_de_windows(&slug) {
        // `CON`, `AUX`… are devices on Windows: a folder like that cannot be created.
        format!("instancia-{slug}")
    } else {
        slug
    }
}

/// Windows device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`). It
/// receives the slug, already in ASCII lowercase and without dots.
fn es_reservado_de_windows(slug: &str) -> bool {
    matches!(slug, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|p| {
            slug.strip_prefix(p)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        })
}

/// Removes accents from the most common Latin letters.
fn deunicode_basic(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' | 'Á' | 'À' | 'Ä' | 'Â' => 'a',
        'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'Ó' | 'Ò' | 'Ö' | 'Ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => 'u',
        'ñ' | 'Ñ' => 'n',
        'ç' | 'Ç' => 'c',
        other => other,
    }
}

/// Id without uppercase, to compare ids like the disks that do not distinguish it (NTFS on
/// Windows, APFS on macOS): letter by letter with the Unicode lowercase, not only ASCII,
/// because those disks also treat `Ñ` and `ñ` as the same folder. It is the simple rule,
/// without context: it does not join `ß` with `ss` or a composed `é` with `e` + accent. The
/// final sigma `ς` counts as `σ` (both are the lowercase of `Σ`); other letter variants
/// (`ſ`, `ϐ`…) are not joined.
fn sin_mayusculas(id: &str) -> String {
    id.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ς' { 'σ' } else { c })
        .collect()
}

/// Groups of `instances` ids that differ only in case (`survival` and `Survival`), sorted.
/// On Windows and macOS they would be the same folder: they cannot be created like that,
/// but they can be on disk (copied by hand on Linux). The CLI, the MCP and the UI warn
/// about it when listing.
pub fn case_conflicts(instances: &[Instance]) -> Vec<Vec<String>> {
    let mut grupos: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for i in instances {
        grupos
            .entry(sin_mayusculas(&i.id))
            .or_default()
            .push(i.id.clone());
    }
    let mut out: Vec<Vec<String>> = grupos
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|mut g| {
            g.sort();
            g
        })
        .collect();
    out.sort();
    out
}

/// Warning for a group of `case_conflicts`, for the CLI and the MCP.
pub fn case_conflict_warning(ids: &[String]) -> String {
    format!(
        "instances {} differ only in letter case: on Windows and macOS they would be the same \
         folder; rename one of their folders in instances",
        ids.join(", ")
    )
}

/// Another `instances` folder with the same name as `id` except for case.
pub(crate) fn otra_con_mayusculas(instances: &Path, id: &str) -> Result<Option<String>> {
    let entradas = match std::fs::read_dir(instances) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(instances, e)),
    };
    let clave = sin_mayusculas(id);
    for e in entradas {
        let e = e.map_err(|e| Error::io(instances, e))?;
        if let Ok(nombre) = e.file_name().into_string()
            && nombre != id
            && sin_mayusculas(&nombre) == clave
        {
            return Ok(Some(nombre));
        }
    }
    Ok(None)
}

/// Folder from `import_staging_dir` being filled. Its lock tells the sweep of any process that it
/// is in use, however old it is: a computer can sleep for days halfway through a download. The
/// system releases it if the process dies.
pub(crate) struct Staging {
    dir: PathBuf,
    /// Where the backups it brings are gathered, a folder of the same name in `backups/` that is
    /// only created if it brings any. `instances/` may be a link to another disk, and a folder
    /// cannot be moved from one to the other.
    pub(crate) backups: PathBuf,
    lock: std::sync::Mutex<Option<std::fs::File>>,
}

impl Staging {
    fn new(dir: PathBuf, backups: PathBuf) -> Result<Self> {
        let path = dir.join(IMPORT_STAGING_LOCK);
        let file = std::fs::File::create(&path).map_err(|e| Error::io(&path, e))?;
        // On a disk without locks the sweep cannot take it either, and leaves the folder.
        if let Err(e) = file.try_lock() {
            tracing::warn!(error = %e, "could not lock the staging folder");
        }
        Ok(Self {
            dir,
            backups,
            lock: std::sync::Mutex::new(Some(file)),
        })
    }

    /// Lets go of the lock: Windows does not move a folder with an open file inside. The file
    /// gets today's date first, so the sweep does not take the folder for an old one before it
    /// is moved.
    pub(crate) fn release(&self) {
        if let Some(file) = self.lock.lock().unwrap().take() {
            if let Err(e) = file.set_modified(std::time::SystemTime::now()) {
                tracing::warn!(error = %e, "could not date the staging folder");
            }
            let _ = file.unlock();
        }
    }

    /// Deletes the folder and its backups, which are only its owner's.
    pub(crate) async fn discard(self) {
        self.release();
        let _ = tokio::fs::remove_dir_all(&self.backups).await;
        let _ = tokio::fs::remove_dir_all(&self.dir).await;
    }
}

/// Closing the file is not enough: a process that another thread starts at that moment has a copy
/// of it until its own program begins, and the folder would still look in use.
impl Drop for Staging {
    fn drop(&mut self) {
        if let Ok(Some(file)) = self.lock.get_mut() {
            let _ = file.unlock();
        }
    }
}

impl std::ops::Deref for Staging {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.dir
    }
}

/// Whether the staging folder `dir`, created at `created`, was left by an import or a modpack
/// interrupted more than a day before `now`.
pub(crate) fn is_stale_staging(dir: &Path, created: i64, now: i64) -> bool {
    let old = |t: i64| now - t >= IMPORT_STAGING_MAX_SECS;
    if !old(created) {
        return false;
    }
    let lock = dir.join(IMPORT_STAGING_LOCK);
    // For writing: NFS does not lock a file that is only open for reading.
    match std::fs::File::options().write(true).open(lock) {
        // First the lock and then its date: `Staging::release` does them the other way round.
        Ok(file) => {
            file.try_lock().is_ok()
                && file
                    .metadata()
                    .is_ok_and(|m| mtime_secs(&m).is_none_or(old))
        }
        // From a version without locks, or cut before creating it.
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

impl Instance {
    /// A new instance with default settings; its id is set when it is placed.
    pub(crate) fn nueva(name: &str, game: GameVersion) -> Instance {
        Instance {
            schema: INSTANCE_SCHEMA,
            id: String::new(),
            name: name.to_owned(),
            game,
            created_at: now_secs(),
            last_played: None,
            playtime_seconds: 0,
            java: JavaSettings::default(),
            window: WindowSettings::default(),
            backups: BackupSettings::default(),
            dev_console: false,
            imported_from: None,
            extra: Default::default(),
        }
    }

    /// Memoria efectiva en MB.
    pub fn memory_mb(&self, default_mb: u32) -> u32 {
        self.java.memory_mb.unwrap_or(default_mb)
    }
}

impl Core {
    pub fn instance_dir(&self, id: &str) -> Result<PathBuf> {
        self.paths().instance_dir(id)
    }

    /// Game directory (`--gameDir`).
    pub fn instance_game_dir(&self, id: &str) -> Result<PathBuf> {
        Ok(self.instance_dir(id)?.join("game"))
    }

    /// The instance of an edition that was played most recently; if none was played, the one
    /// created most recently. `NoInstanceOfEdition` if there is none.
    pub async fn latest_instance_of(&self, edition: Edition) -> Result<Instance> {
        // A game that ended with no Shard watching it has not updated its `last_played` yet.
        if let Err(e) = self.reconcile_sessions().await {
            tracing::warn!(error = %e, "could not check the running games");
        }
        self.list_instances()
            .await?
            .into_iter()
            .filter(|i| i.game.loader.edition() == edition)
            .max_by_key(|i| (i.last_played, i.created_at))
            .ok_or(Error::NoInstanceOfEdition(edition.as_str()))
    }

    /// Instances in `instances/`, with the id of their folder. If there are ids that differ only
    /// in case (copied by hand), they are listed anyway: the CLI, the MCP and the UI warn about
    /// it with `case_conflicts` (not here, or the CLI would print it twice and outside the JSON).
    pub async fn list_instances(&self) -> Result<Vec<Instance>> {
        let dir = self.paths().instances_dir();
        // A single jump to the blocking pool: with hundreds of instances, one `tokio::fs` `await`
        // per file costs more than reading it.
        let mut out = blocking(move || {
            leer_instancias(&dir, |e| tracing::warn!(error = %e, "unreadable instance"))
        })
        .await?;
        out.sort_by(|a, b| {
            b.last_played
                .cmp(&a.last_played)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(out)
    }

    /// Why each instance that `list_instances` leaves out cannot be read. The CLI and the MCP warn
    /// about it, or it would seem that it no longer exists.
    pub async fn unreadable_instances(&self) -> Result<Vec<Error>> {
        let dir = self.paths().instances_dir();
        blocking(move || {
            let mut out = Vec::new();
            leer_instancias(&dir, |e| out.push(e))?;
            Ok(out)
        })
        .await
    }

    /// The instance id is the real name of its folder, not the one its `instance.json` says.
    /// With `Mismo` on a disk that does not distinguish case, the folder `mismo` is opened and
    /// the id is `mismo` (`find_instance` uses it so as not to accept `Mismo`); on Linux
    /// `survival` and `SURVIVAL` are different folders and each one is its own id. If the system
    /// opens the folder under another name that is not an uppercase variant (on Windows
    /// `survival.` or `SURVIV~1`, on macOS an NFC or NFD accent), it does not exist: the id is
    /// never something that is not the name of a folder.
    pub async fn get_instance(&self, id: &str) -> Result<Instance> {
        let mut i: Instance = read_json(&self.instance_dir(id)?.join("instance.json"))
            .await?
            .ok_or_else(|| Error::InstanceNotFound(id.to_owned()))?;
        i.id = self
            .folder_name(id)
            .await
            .ok_or_else(|| Error::InstanceNotFound(id.to_owned()))?;
        Ok(i)
    }

    /// Name under which the folder of `id` is in `instances/`: the identical one if it exists,
    /// and otherwise the one that differs only in case (disks that do not distinguish it).
    async fn folder_name(&self, id: &str) -> Option<String> {
        let mut entries = tokio::fs::read_dir(self.paths().instances_dir())
            .await
            .ok()?;
        let mut similar = None;
        while let Ok(Some(entry)) = entries.next_entry().await {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name == id {
                return Some(name);
            }
            if similar.is_none() && sin_mayusculas(&name) == sin_mayusculas(id) {
                similar = Some(name);
            }
        }
        similar
    }

    /// Searches by exact id, name (case-insensitive) or unique id prefix.
    pub async fn find_instance(&self, query: &str) -> Result<Instance> {
        // Every id starts with "": with an empty query (or only spaces) the only instance would
        // come out as resolved without anybody asking for it.
        if query.trim().is_empty() {
            return Err(Error::InstanceNotFound(query.to_owned()));
        }
        // On disks that do not distinguish case (Windows, macOS) `Mismo` opens the folder of
        // `mismo`: it only counts as an id if it matches as is.
        if single_segment(query).is_ok() {
            match self.get_instance(query).await {
                Ok(i) if i.id == query => return Ok(i),
                Ok(_) | Err(Error::InstanceNotFound(_)) => {}
                // It exists and cannot be read: another one with a similar name is not it.
                Err(e) if self.folder_name(query).await.as_deref() == Some(query) => return Err(e),
                Err(_) => {}
            }
        }
        let mut all: Vec<(String, Option<String>)> = self
            .list_instances()
            .await?
            .into_iter()
            .map(|i| (i.id, Some(i.name)))
            .collect();
        // Those that cannot be read count too: another one is not to be taken for them.
        let dir = self.paths().instances_dir();
        all.extend(blocking(move || Ok(unreadable_instances(&dir))).await?);
        let named = |same: &dyn Fn(&str) -> bool| -> Vec<&String> {
            let is = |name: &Option<String>| name.as_deref().is_some_and(same);
            all.iter().filter(|i| is(&i.1)).map(|i| &i.0).collect()
        };
        // Only names that differ in the case of a letter with an accent (`Época`, `época`) can be
        // told apart: for the rest the case never counted.
        let mut matches = named(&|n| n.eq_ignore_ascii_case(query));
        if matches.is_empty() {
            let name = query.to_lowercase();
            matches = named(&|n| n.to_lowercase() == name);
        }
        let slug = slugify(query);
        let nameless = all.iter().filter(|i| i.1.is_none()).map(|i| &i.0);
        matches.extend(nameless.filter(|id| could_be_named(id, &slug)));
        if matches.is_empty() {
            let ids = all.iter().map(|(id, _)| id);
            matches = ids.filter(|id| id.starts_with(query)).collect();
        }
        match matches.as_slice() {
            [] => Err(Error::InstanceNotFound(query.to_owned())),
            [one] => self.get_instance(one).await,
            many => Err(Error::AmbiguousInstance {
                query: query.to_owned(),
                candidates: many.iter().map(|id| (*id).clone()).collect(),
            }),
        }
    }

    /// Free id from a name (`slug`, `slug-2`…), with the rule of `create_instance`: error
    /// `instance_id_case_conflict` if the slug differs only in case from another instance. An id
    /// is taken if its instance exists, another that changes only in case, or its backups folder
    /// (so as not to inherit someone else's backups).
    pub async fn unique_instance_id(&self, name: &str) -> Result<String> {
        let base = slugify(name);
        self.sin_choque_de_mayusculas(&base).await?;
        self.free_id(&base, 1).await
    }

    async fn free_id(&self, base: &str, n: u32) -> Result<String> {
        self.free_id_con(base, n, true).await
    }

    /// Like `free_id`, but `backups_cuentan` decides whether `backups/<id>` takes up the id.
    async fn free_id_con(&self, base: &str, mut n: u32, backups_cuentan: bool) -> Result<String> {
        loop {
            let candidate = if n <= 1 {
                base.to_owned()
            } else {
                format!("{base}-{n}")
            };
            if !self.id_taken(&candidate, backups_cuentan).await? {
                return Ok(candidate);
            }
            n = n.max(1) + 1;
        }
    }

    async fn otra_con_mayusculas(&self, id: &str) -> Result<Option<String>> {
        let (dir, id) = (self.paths().instances_dir(), id.to_owned());
        blocking(move || otra_con_mayusculas(&dir, &id)).await
    }

    /// Error if there is already an instance whose id differs from `id` only in case. Create and
    /// import check it with the id that comes from the name; numbered ones (`id-2`) that collide
    /// like that are skipped as taken (`free_id`).
    async fn sin_choque_de_mayusculas(&self, id: &str) -> Result<()> {
        match self.otra_con_mayusculas(id).await? {
            Some(existing) => Err(Error::InstanceIdCaseConflict {
                id: id.to_owned(),
                existing,
            }),
            None => Ok(()),
        }
    }

    /// An id is taken if its instance exists, another whose id changes only in case or, with
    /// `backups_cuentan`, its backups folder. An error while checking (permissions, I/O) is
    /// returned: counting it as "taken" made the `free_id` loop never end.
    async fn id_taken(&self, id: &str, backups_cuentan: bool) -> Result<bool> {
        let dir = self.instance_dir(id)?;
        if tokio::fs::try_exists(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?
            || self.otra_con_mayusculas(id).await?.is_some()
        {
            return Ok(true);
        }
        if !backups_cuentan {
            return Ok(false);
        }
        let backups = self.paths().backups_dir().join(single_segment(id)?);
        tokio::fs::try_exists(&backups)
            .await
            .map_err(|e| Error::io(&backups, e))
    }

    /// New hidden folder in `instances/` where an import or a modpack builds the instance before
    /// placing it with `place_imported`. It is never listed and no id starts with a dot, so if it
    /// is interrupted it takes up no id; a later start deletes it.
    pub(crate) async fn import_staging_dir(&self) -> Result<Staging> {
        self.staging_dir_in(&self.paths().instances_dir()).await
    }

    /// `import_staging_dir` in `parent`, a folder that `purge_stale_imports` sweeps.
    pub(crate) async fn staging_dir_in(&self, parent: &Path) -> Result<Staging> {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| Error::io(parent, e))?;
        loop {
            let nombre = staging_name();
            let dir = parent.join(&nombre);
            match tokio::fs::create_dir(&dir).await {
                Ok(()) => return Staging::new(dir, self.paths().backups_dir().join(nombre)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(Error::io(&dir, e)),
            }
        }
    }

    /// Places `staged` (an import or a modpack, from `import_staging_dir`, with its backups if
    /// any) as the instance `planned`, the id the plan foresaw. If between the plan and now
    /// another took it (its folder or `backups/<id>`), it uses the next free one: nothing is ever
    /// written into someone else's folder.
    ///
    /// `base` is the slug of the name that `planned` came from: `planned` is `base` or `base-N`,
    /// and the next free one continues from there (`base-2`, `base-3`…), as on create. The base
    /// is not deduced from the text: `survival-2024` is a whole base, not `survival` in the 2024
    /// release.
    pub(crate) async fn place_imported(
        &self,
        staged: &Staging,
        planned: &str,
        base: &str,
        mut instance: Instance,
    ) -> Result<Instance> {
        staged.release();
        // Queued with the recoveries, which also move a folder to a reserved id (see
        // `restore_instance`).
        let _guard = self.inner.instances_lock.lock().await;
        self.sin_choque_de_mayusculas(base).await?;
        // `base-N` -> continue from `N + 1`; `base` (or anything else) -> from 2.
        let mut n = planned
            .strip_prefix(base)
            .and_then(|resto| resto.strip_prefix('-'))
            .and_then(|k| k.parse::<u32>().ok())
            .filter(|k| *k >= 2)
            .and_then(|k| k.checked_add(1))
            .unwrap_or(2);
        instance.id = planned.to_owned();
        instance.name = match one_line_name(&instance.name) {
            name if name.is_empty() => planned.to_owned(),
            name => name,
        };
        loop {
            let (de, a) = (staged.to_path_buf(), self.instance_dir(&instance.id)?);
            let backups = self.paths().backups_dir().join(&instance.id);
            let (nueva, trae) = (instance.clone(), staged.backups.clone());
            // Writing `instance.json`, reserving (exclusive `create_dir`), moving and placing
            // the backups all go on the same thread: if the future is dropped halfway, the thread
            // finishes anyway and no folder without an instance is left taking up the id. The
            // `instance.json` goes first, so that not even a power cut leaves the files under the
            // id without it: they are either hidden or a whole instance.
            let instances = self.paths().instances_dir();
            let id = instance.id.clone();
            let colocada = blocking(move || {
                if backups.try_exists().map_err(|e| Error::io(&backups, e))?
                    || otra_con_mayusculas(&instances, &id)?.is_some()
                {
                    return Ok(Err(std::io::ErrorKind::AlreadyExists.into()));
                }
                write_json_std(&de.join("instance.json"), &nueva)?;
                if let Err(e) = reservar_y_mover(&de, &a) {
                    return Ok(Err(e));
                }
                let _ = std::fs::remove_file(a.join(IMPORT_STAGING_LOCK));
                let r = colocar_backups(&trae, &backups);
                if r.is_err() {
                    // This import or modpack reserved the folder: everything inside is its own.
                    let _ = std::fs::remove_dir_all(&a);
                }
                r.map(Ok)
            });
            match colocada.await? {
                Ok(()) => return Ok(instance),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    instance.id = self.free_id(base, n).await?;
                    n = siguiente_n(base, &instance.id);
                }
                Err(e) => return Err(Error::io(&**staged, e)),
            }
        }
    }

    /// Deletes the folders of interrupted imports, modpacks, new servers and moves to or from the
    /// trash (`staging_dir_in`, `retire`) older than a day at `ahora`: by the name they belong to
    /// one of them and by the lock none is still running, neither here nor in another process.
    pub(crate) async fn purge_stale_imports(&self, ahora: i64) {
        let (instances, backups) = (self.paths().instances_dir(), self.paths().backups_dir());
        let (hosting, trash) = (self.paths().hosting_dir(), self.paths().trash_dir());
        let _ = blocking(move || {
            let entradas = |dir| std::fs::read_dir(dir).into_iter().flatten().flatten();
            // The lock is in `instances/`: backups are left over once that folder is gone.
            for e in entradas(&instances)
                .chain(entradas(&backups))
                .chain(entradas(&hosting))
                .chain(entradas(&trash))
            {
                let nombre = e.file_name().to_string_lossy().into_owned();
                let creada = nombre
                    .strip_prefix(IMPORT_STAGING)
                    .and_then(|resto| resto.split('-').next())
                    .and_then(|t| t.parse::<i64>().ok());
                let es_carpeta = e.file_type().is_ok_and(|t| t.is_dir());
                let owner = instances.join(&nombre);
                if e.path() != owner && owner.exists() {
                    continue;
                }
                if es_carpeta && creada.is_some_and(|t| is_stale_staging(&e.path(), t, ahora)) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
            Ok(())
        })
        .await;
    }

    pub async fn create_instance(&self, new: NewInstance) -> Result<Instance> {
        let name = one_line_name(&new.name);
        let name = name.as_str();
        if name.is_empty() {
            return Err(Error::InvalidInput("the name cannot be empty".into()));
        }
        self.validate_game(&new.game).await?;
        let instances = self.paths().instances_dir();
        tokio::fs::create_dir_all(&instances)
            .await
            .map_err(|e| Error::io(&instances, e))?;
        let mut instance = Instance::nueva(name, new.game);
        let base = slugify(name);
        // Queued with import and recover: otherwise, checking case and reserving the folder do not
        // go together, and creating "Survival" while `SURVIVAL` is recovered left both.
        let _guard = self.inner.instances_lock.lock().await;
        self.sin_choque_de_mayusculas(&base).await?;
        let mut n = 1;
        loop {
            instance.id = self.free_id(&base, n).await?;
            let (dir, nueva) = (self.instance_dir(&instance.id)?, instance.clone());
            // The reservation (exclusive `create_dir`: two creations at once do not share a folder)
            // and `instance.json` go on the same thread: if the future is dropped halfway, the
            // thread finishes anyway and no folder without an instance is left taking up the id.
            if blocking(move || crear_en(&dir, &nueva)).await? {
                return Ok(instance);
            }
            n = siguiente_n(&base, &instance.id);
        }
    }

    /// Copies the instance `id` into a new one with its own id: `game/` (worlds, mods, config),
    /// `content.json` and the settings. It does not copy its backups, nor its game log, nor
    /// Doctor's undo (it points to the original's backups), nor a half-done bisection (it belongs
    /// to the original), nor symbolic links; play time starts from zero. The default name is
    /// "<nombre> (copia)" and the id comes from it as on create (`-2`, `-3`… if taken): it never
    /// writes over another instance. With the game open it fails with `instance_running` (the
    /// worlds would be copied half saved), also if it is the one of another instance that plays
    /// these worlds by a link; a backup or a restore under way is waited for. In
    /// Bedrock only the record is copied: the packs and worlds live in the engine's folder, which
    /// both share.
    pub async fn duplicate_instance(&self, id: &str, name: Option<&str>) -> Result<Instance> {
        // Until the copy is made: in the middle of a restore it would mix two states.
        let (original, _turn) = self.copy_turn(id).await?;
        let has_its_worlds = self.has_its_worlds(&original.id)?;
        let last_game = self.last_game_opened(&original.id).await;
        let worlds = self.worlds_of(&original.id, false);
        let last_games = self.last_games_in_worlds(&original.id, &worlds).await;
        self.ensure_own_worlds_free(&original.id).await?;
        let name = match name.map(str::trim) {
            Some("") => return Err(Error::InvalidInput("the name cannot be empty".into())),
            Some(n) => n.to_owned(),
            None => format!("{} (copia)", original.name),
        };
        let planned = self.unique_instance_id(&name).await?;
        let staged = self.import_staging_dir().await?;
        let (from, to) = (self.instance_dir(&original.id)?, staged.to_path_buf());
        let original_id = original.id.clone();
        let copiada = blocking(move || {
            use crate::import::common::{Progress, Tree, copy_tree};
            // As on import: without following symbolic links (an absolute one would keep pointing
            // to the original and writing to the copy would change it).
            let propios = [
                crate::sessions::RECORD_FILE,
                crate::doctor::autofix::UNDO_FILE,
                crate::doctor::settled::APPLIED_FILE,
                crate::doctor::bisect::SNAPSHOT_DIR,
                TRASH_BACKUPS,
                crate::content::upgrade::swap::STAGING,
                IMPORT_STAGING_LOCK,
            ];
            let (mut tree, mut enlaces) = (Tree::default(), crate::notice::Warnings::default());
            let mut nombres: Vec<std::ffi::OsString> = std::fs::read_dir(&from)
                .map_err(|e| Error::io(&from, e))?
                .map(|e| e.map(|e| e.file_name()))
                .collect::<std::io::Result<_>>()
                .map_err(|e| Error::io(&from, e))?;
            nombres.sort();
            for nombre in nombres.iter().filter(|n| !propios.iter().any(|p| n == p)) {
                tree.add_path(&from, Path::new(nombre), &mut enlaces)
                    .map_err(|e| Error::io(from.join(nombre), e))?;
            }
            for aviso in enlaces.messages() {
                tracing::warn!(instance = %original_id, "{aviso}");
            }
            copy_tree(
                &from,
                &to,
                &tree,
                &Progress::new(crate::events::EventBus::new(), tree.files),
            )?;
            Ok(())
        })
        .await;
        #[cfg(test)]
        crate::sessions::tests::pausa(&self.instance_dir(&original.id)?).await;
        // Copying takes a while: a game that opened meanwhile, even if it already ended, may have
        // been saving the worlds.
        let copiada = match copiada {
            Ok(()) if self.last_game_opened(&original.id).await != last_game => {
                Err(Error::InstanceRunning(original.id.clone()))
            }
            Ok(()) if has_its_worlds => {
                self.ensure_not_played_since(&original.id, &worlds, &last_games)
                    .await
            }
            e => e,
        };
        let copiada = match copiada {
            Ok(()) => self.ensure_own_worlds_free(&original.id).await,
            e => e,
        };
        let copia = Instance {
            name,
            created_at: now_secs(),
            last_played: None,
            playtime_seconds: 0,
            imported_from: None,
            ..original
        };
        let colocada = match copiada {
            Ok(()) => {
                self.place_imported(&staged, &planned, &slugify(&copia.name), copia)
                    .await
            }
            Err(e) => Err(e),
        };
        if colocada.is_err() {
            staged.discard().await;
        }
        colocada
    }

    /// Which game was the last one to open, by its record (`None`: there is none or it cannot be
    /// read).
    pub(crate) async fn last_game_opened(&self, id: &str) -> Option<(i64, Option<u32>)> {
        let record = self.last_launch(id).await.ok()??;
        Some((record.started_at, record.pid))
    }

    pub async fn save_instance(&self, instance: &Instance) -> Result<()> {
        write_json(
            &self.instance_dir(&instance.id)?.join("instance.json"),
            instance,
        )
        .await
    }

    /// Reads, modifies and saves an instance. If the game changes, the loader has to be
    /// compatible with the Minecraft version (`loader::check_game`); if not, nothing is saved.
    ///
    /// The core only validates: it does not fix the game on its own. Whoever changes `mc` or
    /// `loader` and wants "the most recent" has to leave `loader_version` as `None` themselves
    /// (the CLI in `instance set mc|loader`, the UI Picker); if they leave it as it was, they
    /// chose it.
    pub async fn update_instance(
        &self,
        id: &str,
        f: impl FnOnce(&mut Instance),
    ) -> Result<Instance> {
        self.update_instance_checking(id, true, f).await
    }

    /// Like [`Core::update_instance`]. Without `check_game`, for whoever already checked the new
    /// version and cannot wait now: checking one of Forge can ask the network.
    pub(crate) async fn update_instance_checking(
        &self,
        id: &str,
        check_game: bool,
        f: impl FnOnce(&mut Instance),
    ) -> Result<Instance> {
        let _guard = self.inner.instances_lock.lock().await;
        let mut _turn = self.save_turn("instances").await;
        let saved = self.get_instance(id).await?;
        let mut instance = saved.clone();
        // `get_instance` already returns the folder id (on disks that do not distinguish case
        // `Survival` opens `survival`); `f` does not change it.
        let id_carpeta = instance.id.clone();
        f(&mut instance);
        // Only what changes: an already saved instance can still be edited.
        if check_game && instance.game != saved.game {
            // It can ask the network: the other processes do not wait for that.
            drop(_turn);
            self.validate_game(&instance.game).await?;
            _turn = self.save_turn("instances").await;
            let now = self.get_instance(&id_carpeta).await?;
            if now != saved {
                instance = with_changes(&saved, &instance, &now)?;
            }
        }
        instance.id = id_carpeta;
        // A file from a newer version keeps its `schema` (lowering it would make it pass for one of
        // this version) and its unknown top-level fields. The write is not rejected: this version
        // saves the whole file with the fields it knows, and that is a conscious decision, not an
        // oversight.
        instance.schema = instance.schema.max(INSTANCE_SCHEMA);
        // If the folder is a link, the JSON is that of the folder it points to (another instance):
        // it is saved with the id it already had, not with the link's.
        let dir = self.instance_dir(&instance.id)?;
        let es_enlace = tokio::fs::symlink_metadata(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?
            .file_type()
            .is_symlink();
        if es_enlace {
            let json = dir.join("instance.json");
            let mut guardada = instance.clone();
            if let Some(id) = read_json::<serde_json::Value>(&json)
                .await?
                .and_then(|v| v.get("id")?.as_str().map(str::to_owned))
            {
                guardada.id = id;
            }
            write_json(&json, &guardada).await?;
        } else {
            self.save_instance(&instance).await?;
        }
        Ok(instance)
    }

    /// Adds a game session to the counter.
    pub async fn record_play_session(&self, id: &str, seconds: u64) -> Result<Instance> {
        self.update_instance(id, |i| {
            i.playtime_seconds = i.playtime_seconds.saturating_add(seconds);
            i.last_played = Some(now_secs());
        })
        .await
    }

    /// Sends the instance to the trash.
    /// Its backups go with it (`trash/<trash_id>/.backups`). If something is on another disk than
    /// the trash, it is copied there and then deleted.
    pub async fn delete_instance(&self, id: &str) -> Result<TrashedInstance> {
        // A save halfway would create the folder again after the move, with only `instance.json`.
        let guard = self.inner.instances_lock.lock().await;
        let turn = self.save_turn("instances").await;
        let instance = self.get_instance(id).await?;
        // From here on, the real folder id: `id` may come with other case (Windows, macOS) and
        // would not match the one of the watched game.
        let id = instance.id.as_str();
        self.ensure_own_worlds_free(id).await?;
        let from = self.instance_dir(id)?;
        // A link in the trash cannot be recovered (relative, it is not even listed; absolute, it
        // fails on restore): it is rejected before touching anything. The original is not touched.
        if tokio::fs::symlink_metadata(&from)
            .await
            .map_err(|e| Error::io(&from, e))?
            .file_type()
            .is_symlink()
        {
            return Err(Error::InvalidInput(format!(
                "instance \"{id}\" is a symbolic link and cannot be deleted: remove the link by hand"
            )));
        }
        // With the clock behind, an instance played after "now" would have expired once it is right.
        let now = now_secs()
            .max(instance.created_at)
            .max(instance.last_played.unwrap_or(0));
        let trash = self.paths().trash_dir();
        tokio::fs::create_dir_all(&trash)
            .await
            .map_err(|e| Error::io(&trash, e))?;
        // The trash JSON carries the folder id: that of a hand-made copy carries the original's and
        // `restore_instance` would return it with that one. It is only rewritten if it differs (a
        // normal delete leaves the file as is, byte by byte) and only the `id` field is changed,
        // without going through `Instance`, so as not to lose fields that this version does not
        // know. It is written before moving: if it fails, nothing was moved.
        let json = from.join("instance.json");
        if let Some(mut crudo) = read_json::<serde_json::Value>(&json).await?
            && crudo.get("id").and_then(|v| v.as_str()) != Some(instance.id.as_str())
            && let Some(obj) = crudo.as_object_mut()
        {
            obj.insert("id".into(), instance.id.clone().into());
            write_json(&json, &crudo).await?;
        }
        // Deleting the same id twice in the same second collides on the name: it is numbered
        // (`<id>-2__<epoch>`). The date stays at the end and `instance.json` keeps the real id.
        let mut trash_id = format!("{id}{TRASH_SEPARATOR}{now}");
        let mut n = 1;
        // If the name cannot be checked (permissions, I/O) the error is returned: treating it as
        // taken would leave the loop spinning forever.
        while tokio::fs::try_exists(trash.join(&trash_id))
            .await
            .map_err(|e| Error::io(&trash, e))?
        {
            n += 1;
            trash_id = format!("{id}-{n}{TRASH_SEPARATOR}{now}");
        }
        let to = trash.join(&trash_id);
        // It is checked before moving anything: if it cannot be checked, the error is returned with
        // the instance in its place (treating it as "no backups" would leave them loose).
        let backups = self.paths().backups_dir().join(single_segment(id)?);
        let con_backups = tokio::fs::try_exists(&backups)
            .await
            .map_err(|e| Error::io(&backups, e))?;
        // Nor are there none if `backups/` is a link to a disk that is not there.
        if !con_backups {
            let all = self.paths().backups_dir();
            if let (true, Err(e)) = (all.is_symlink(), tokio::fs::metadata(&all).await) {
                return Err(Error::io(&all, e));
            }
        }
        let mut moved = tokio::fs::rename(&from, &to)
            .await
            .map_err(|e| Error::io(&from, e));
        if moved.is_ok()
            && con_backups
            && let Err(e) = tokio::fs::rename(&backups, to.join(TRASH_BACKUPS)).await
        {
            // Without the backups the instance does not stay in the trash: it would go split.
            let _ = tokio::fs::rename(&to, &from).await;
            moved = Err(Error::io(&backups, e));
        }
        match moved {
            Err(Error::Io { source, .. })
                if source.kind() == std::io::ErrorKind::CrossesDevices =>
            {
                // Copying can take minutes: the other changes to instances do not wait for it.
                drop((turn, guard));
                self.trash_by_copy(id, con_backups.then_some(backups), to)
                    .await?;
            }
            r => r?,
        }
        let mut deletions = self.inner.deletions.lock().unwrap();
        *deletions.entry(instance.id.clone()).or_default() += 1;
        drop(deletions);
        Ok(TrashedInstance {
            trash_id,
            instance,
            deleted_at: now,
        })
    }

    /// Its `saves/` is inside the instance, and not in another place by a link.
    fn has_its_worlds(&self, id: &str) -> Result<bool> {
        let real = |path: PathBuf| std::fs::canonicalize(path).ok();
        let dir = real(self.instance_dir(id)?);
        let saves = real(self.instance_game_dir(id)?.join("saves"));
        Ok(dir
            .zip(saves)
            .is_some_and(|(dir, saves)| saves.starts_with(dir)))
    }

    /// Its game is closed, and so are those of the instances that play its worlds by a link. If the
    /// link is this one's, the worlds stay where they are.
    async fn ensure_own_worlds_free(&self, id: &str) -> Result<()> {
        if self.has_its_worlds(id)? {
            self.ensure_worlds_free(id, &self.worlds_of(id, false))
                .await
        } else {
            self.ensure_instance_stopped(id).await
        }
    }

    /// The rest of `delete_instance` when the instance or its `backups` cannot be moved to the
    /// trash because they are on another disk. Until the copy of both is whole in the trash as
    /// `to`, the originals are not touched.
    async fn trash_by_copy(&self, id: &str, backups: Option<PathBuf>, to: PathBuf) -> Result<()> {
        let from = self.instance_dir(id)?;
        // No backup is made or restored meanwhile: the copy would not have it.
        let _backup = self.copy_turn(id).await?;
        let worlds = self.worlds_of(id, false);
        let last_games = self.last_games_in_worlds(id, &worlds).await;
        self.ensure_own_worlds_free(id).await?;
        let trash = self.paths().trash_dir();
        let staged = self.staging_dir_in(&trash).await?;
        let copy = staged.join("instance");
        let trashed = async {
            let (de, a, b) = (from.clone(), copy.clone(), backups.clone());
            blocking(move || {
                copy_folder(&de, &a, None)?;
                if let Some(b) = b {
                    copy_folder(&b, &a.join(TRASH_BACKUPS), None)?;
                }
                sync_tree(&a)
            })
            .await?;
            #[cfg(test)]
            crate::sessions::tests::pausa(&from).await;
            let _guard = self.inner.instances_lock.lock().await;
            let _turn = self.save_turn("instances").await;
            // It may be gone by now, and a game that opened meanwhile, even if it already ended,
            // may have been saving the worlds.
            self.get_instance(id).await?;
            self.ensure_not_played_since(id, &worlds, &last_games).await?;
            self.ensure_own_worlds_free(id).await?;
            blocking(move || {
                // What was saved in it during the copy.
                let json = from.join("instance.json");
                let saved = std::fs::read(&json).map_err(|e| Error::io(&json, e))?;
                write_atomic_std(&copy.join("instance.json"), &saved)?;
                rename_waiting(&copy, &to).map_err(|e| Error::io(&copy, e))?;
                sync_dir(&trash);
                retire(&from).inspect_err(|_| {
                    let _ = std::fs::rename(&to, &copy);
                })?;
                // They are already in the trash: what is left of them is only a copy.
                if let Some(Err(e)) = backups.as_deref().map(retire) {
                    tracing::warn!(error = %e, "could not delete the backups that are in the trash");
                }
                Ok(())
            })
            .await
        }
        .await;
        staged.discard().await;
        trashed
    }

    /// After something that was writing in the instance failed: if it was deleted meanwhile, the
    /// folders created again are removed, or they would keep its id. Never a file.
    pub(crate) async fn forget_recreated(&self, id: &str) {
        fn remove_empty(dir: &Path) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    remove_empty(&e.path());
                }
            }
            let _ = std::fs::remove_dir(dir);
        }
        let _guard = self.inner.instances_lock.lock().await;
        let _turn = self.save_turn("instances").await;
        // A link is an instance on another disk, which may be away; `remove_dir` takes out a link on
        // Windows.
        if let Ok(dir) = self.instance_dir(id)
            && std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
            && !dir.join("instance.json").exists()
        {
            let _ = blocking(move || {
                remove_empty(&dir);
                Ok(())
            })
            .await;
        }
    }

    pub async fn list_trash(&self) -> Result<Vec<TrashedInstance>> {
        let dir = self.paths().trash_dir();
        let mut out = Vec::new();
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !dir.is_symlink() => {
                return Ok(out);
            }
            Err(e) => return Err(Error::io(&dir, e)),
        };
        while let Some(entry) = entries.next_entry().await.map_err(|e| Error::io(&dir, e))? {
            // Only what `restore_instance` and `purge_instance` can find again.
            let Ok(trash_id) = entry.file_name().into_string() else {
                tracing::warn!(path = %entry.path().display(), "trash folder with a non-UTF-8 name; skipped");
                continue;
            };
            if single_segment(&trash_id).is_err() {
                continue;
            }
            let Some(deleted_at) = trash_deleted_at(&trash_id) else {
                continue;
            };
            if let Ok(Some(instance)) =
                read_json::<Instance>(&entry.path().join("instance.json")).await
            {
                out.push(TrashedInstance {
                    trash_id,
                    instance,
                    deleted_at,
                });
            }
        }
        // Most recent first; with the same date, by `trash_id` (stable order).
        out.sort_by(|a, b| {
            b.deleted_at
                .cmp(&a.deleted_at)
                .then_with(|| a.trash_id.cmp(&b.trash_id))
        });
        Ok(out)
    }

    /// Recovers an instance from the trash (with another id if the original is taken, also if
    /// it is only taken by another that differs in case: `Survival` in the trash and `survival`
    /// in `instances/` gives `Survival-2`). It does not fail because of that, so as not to leave
    /// it trapped. If the trash is on another disk, it is copied and then deleted from the trash.
    pub async fn restore_instance(&self, trash_id: &str) -> Result<Instance> {
        // Two recoveries at once are queued and the second no longer finds the entry. The
        // reservations alone are not enough: on Windows `rename` can follow the open folder and not
        // its path, and both would end well with the same folder.
        let guard = self.inner.instances_lock.lock().await;
        let from = self.paths().trash_dir().join(single_segment(trash_id)?);
        let instance: Instance = read_json(&from.join("instance.json"))
            .await?
            .ok_or_else(|| Error::InstanceNotFound(trash_id.to_owned()))?;
        // An error while checking is returned, with everything in the trash: treating it as "no
        // backups" would leave `.backups` inside `instances/<id>`.
        let trashed_backups_dir = from.join(TRASH_BACKUPS);
        let con_backups = tokio::fs::try_exists(&trashed_backups_dir)
            .await
            .map_err(|e| Error::io(&trashed_backups_dir, e))?;
        let instances = self.paths().instances_dir();
        tokio::fs::create_dir_all(&instances)
            .await
            .map_err(|e| Error::io(&instances, e))?;
        match self
            .place_trashed(&from, None, con_backups, instance.clone())
            .await
        {
            Err(Error::Io { source, .. })
                if source.kind() == std::io::ErrorKind::CrossesDevices => {}
            r => return r,
        }
        // Copying can take minutes: the other changes to instances do not wait for it.
        drop(guard);
        let staged = self.import_staging_dir().await?;
        let restored = self
            .restore_by_copy(&staged, trash_id, from, con_backups, instance)
            .await;
        staged.discard().await;
        restored
    }

    /// The rest of `restore_instance` when `from` cannot be moved out of the trash because it is
    /// on another disk. The trash is not touched until the instance is in its place.
    async fn restore_by_copy(
        &self,
        staged: &Staging,
        trash_id: &str,
        from: PathBuf,
        con_backups: bool,
        instance: Instance,
    ) -> Result<Instance> {
        let copy = staged.join("instance");
        let (de, a, b) = (from.clone(), copy.clone(), staged.backups.clone());
        blocking(move || {
            copy_folder(&de, &a, Some(TRASH_BACKUPS))?;
            sync_tree(&a)?;
            if con_backups {
                if let Some(dir) = b.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
                }
                copy_folder(&de.join(TRASH_BACKUPS), &b, None)?;
                sync_tree(&b)?;
            }
            Ok(())
        })
        .await?;
        let _guard = self.inner.instances_lock.lock().await;
        let _turn = self.save_turn("instances").await;
        // Meanwhile it may have been recovered or deleted for good.
        if !from.join("instance.json").exists() {
            return Err(Error::InstanceNotFound(trash_id.to_owned()));
        }
        let restored = self
            .place_trashed(&copy, Some(&staged.backups), con_backups, instance)
            .await?;
        let (instances, backups) = (self.paths().instances_dir(), self.paths().backups_dir());
        blocking(move || {
            sync_dir(&instances);
            sync_dir(&backups);
            if let Err(e) = retire(&from) {
                tracing::warn!(error = %e, "the recovered instance is still in the trash");
            }
            Ok(())
        })
        .await?;
        Ok(restored)
    }

    /// Moves the instance in `from` to `instances/`, with the backups in `backups` (`None`: those
    /// it has inside). The caller has `instances_lock`.
    async fn place_trashed(
        &self,
        from: &Path,
        backups: Option<&Path>,
        con_backups: bool,
        mut instance: Instance,
    ) -> Result<Instance> {
        // The destination is a free id reserved with an exclusive `create_dir`, as on create or
        // import: never someone else's folder. If the trash brings backups, `backups/<id>` also
        // takes up the id (leftovers that must not be overwritten). If it does not bring them,
        // those in `backups/<id>` belong to this instance (an old delete that failed halfway) and
        // reconnect by themselves with the original id.
        let base = std::mem::take(&mut instance.id);
        let mut n = 1;
        loop {
            instance.id = self.free_id_con(&base, n, con_backups).await?;
            let (de, a) = (from.to_path_buf(), self.instance_dir(&instance.id)?);
            let trae = backups.map_or_else(|| a.join(TRASH_BACKUPS), Path::to_path_buf);
            let backups = self.paths().backups_dir().join(&instance.id);
            let recuperada = instance.clone();
            // Reserving, moving, putting the new id in `instance.json` and extracting the backups
            // all go on the same thread: if the future is dropped halfway, the thread finishes
            // anyway and no empty reservation or instance with the id of another folder is left.
            let movida = blocking(move || {
                if let Err(e) = reservar_y_mover(&de, &a) {
                    return Ok(Err(e));
                }
                // The trash `instance.json` as is, to return it byte by byte.
                let antes = std::fs::read(a.join("instance.json")).ok();
                match colocar_recuperada(&a, &recuperada, &trae, &backups) {
                    Ok(()) => Ok(Ok(())),
                    Err(e) => {
                        // All or nothing: if any step fails, the instance goes back to the trash as
                        // it was, with its original `instance.json`.
                        match std::fs::rename(&a, &de) {
                            Ok(()) => {
                                if let Some(antes) = antes {
                                    let path = de.join("instance.json");
                                    if let Err(e) = write_atomic_std(&path, &antes) {
                                        tracing::warn!(error = %e, "the instance is in the trash with another id");
                                    }
                                }
                            }
                            Err(e) => tracing::warn!(
                                error = %e,
                                "could not put the instance back in the trash"
                            ),
                        }
                        Err(e)
                    }
                }
            });
            match movida.await? {
                Ok(()) => return Ok(instance),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    n = siguiente_n(&base, &instance.id);
                }
                Err(e) => return Err(Error::io(from, e)),
            }
        }
    }

    /// Permanently deletes an instance from the trash.
    pub async fn purge_instance(&self, trash_id: &str) -> Result<()> {
        let dir = self.paths().trash_dir().join(single_segment(trash_id)?);
        let hidden = dir.with_file_name(staging_name());
        // It leaves the trash in one step, before losing any file: it can no longer be recovered,
        // here or from another Shard, and if this is cut it is not shown as if it were whole.
        let guard = self.inner.instances_lock.lock().await;
        let (from, to) = (dir.clone(), hidden.clone());
        let gone = Error::InstanceNotFound(trash_id.to_owned());
        blocking(move || {
            rename_waiting(&from, &to).map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => gone,
                _ => Error::io(&from, e),
            })
        })
        .await?;
        drop(guard);
        tokio::fs::remove_dir_all(&hidden)
            .await
            .map_err(|e| Error::io(&hidden, e))
    }

    /// Deletes what has been in the trash for more than 30 days. Returns how many.
    ///
    /// It looks at the folders, not `list_trash`: an entry with an unreadable `instance.json` is
    /// not listed (it can be neither shown nor recovered), but its name `<id>__<epoch>` proves
    /// that `delete_instance` put it there and when, so it expires all the same. What does not
    /// have that name is of unknown origin and is not touched.
    ///
    /// The app calls it on startup (`Backend::schedule_maintenance`, in shard-ui).
    pub async fn purge_expired_trash(&self) -> Result<usize> {
        let dir = self.paths().trash_dir();
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(Error::io(&dir, e)),
        };
        let now = now_secs();
        let mut n = 0;
        while let Some(entry) = entries.next_entry().await.map_err(|e| Error::io(&dir, e))? {
            let trash_id = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().await.is_ok_and(|t| t.is_dir());
            if is_dir
                && trash_deleted_at(&trash_id).is_some_and(|t| now - t >= TRASH_RETENTION_SECS)
            {
                // One that cannot be deleted does not keep the others there.
                match self.purge_instance(&trash_id).await {
                    Ok(()) => n += 1,
                    Err(e) => tracing::warn!(error = %e, "expired instance still in the trash"),
                }
            }
        }
        Ok(n)
    }
}

/// Reads the `instance.json` of each folder in `dir`, in disk order, with the folder id.
/// Without a folder or without `instance.json`, it is skipped, and so is the one an import or a
/// modpack is still building; an unreadable one is told to `unreadable` and skipped.
fn leer_instancias(dir: &Path, mut unreadable: impl FnMut(Error)) -> Result<Vec<Instance>> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        // A link whose disk is not there is not an empty folder.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !dir.is_symlink() => return Ok(out),
        Err(e) => return Err(Error::io(dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(IMPORT_STAGING)
        {
            continue;
        }
        let path = entry.path().join("instance.json");
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Instance>(&bytes) {
                Ok(mut i) => {
                    // The id is the folder name, whatever the JSON says (a hand-copied folder
                    // carries the original's id).
                    let Ok(carpeta) = entry.file_name().into_string() else {
                        tracing::warn!(path = %entry.path().display(), "folder with a non-UTF-8 name; skipped");
                        continue;
                    };
                    if single_segment(&carpeta).is_err() {
                        tracing::warn!(path = %entry.path().display(), "folder whose name is not a valid id; skipped");
                        continue;
                    }
                    i.id = carpeta;
                    out.push(i);
                }
                Err(e) => unreadable(Error::json(path.display().to_string(), e)),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            // A loose file, such as the `.DS_Store` of macOS.
            Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => {}
            Err(e) => unreadable(Error::io(&path, e)),
        }
    }
    Ok(out)
}

/// The id of the instances of `dir` whose `instance.json` cannot be read, with their name if it is
/// still JSON.
fn unreadable_instances(dir: &Path) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        if id.starts_with(IMPORT_STAGING) || single_segment(&id).is_err() {
            continue;
        }
        let name = match std::fs::read(entry.path().join("instance.json")) {
            Ok(bytes) if serde_json::from_slice::<Instance>(&bytes).is_ok() => continue,
            Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|v| Some(v.get("name")?.as_str()?.to_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => None,
        };
        out.push((id, name));
    }
    out
}

/// Whether `id` is one that `free_id` gives to a name of slug `slug`: it, or `<slug>-<n>`.
fn could_be_named(id: &str, slug: &str) -> bool {
    id.strip_prefix(slug).is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('-')
                .is_some_and(|n| n.parse::<u32>().is_ok())
    })
}

/// `now` with the top-level fields that changed from `before` to `after`.
fn with_changes(before: &Instance, after: &Instance, now: &Instance) -> Result<Instance> {
    type Fields = serde_json::Map<String, serde_json::Value>;
    let error = |e| Error::json("instance.json", e);
    let fields = |i: &Instance| {
        serde_json::to_value(i)
            .and_then(serde_json::from_value::<Fields>)
            .map_err(error)
    };
    let (before, after, mut out) = (fields(before)?, fields(after)?, fields(now)?);
    out.retain(|k, _| after.contains_key(k) || !before.contains_key(k));
    out.extend(after.into_iter().filter(|(k, v)| before.get(k) != Some(v)));
    serde_json::from_value(out.into()).map_err(error)
}

/// Number from which to keep searching for an id after seeing `candidate` (`base` or
/// `base-N`) taken.
fn siguiente_n(base: &str, candidate: &str) -> u32 {
    candidate
        .strip_prefix(base)
        .and_then(|resto| resto.strip_prefix('-'))
        .and_then(|k| k.parse::<u32>().ok())
        .unwrap_or(1)
        .saturating_add(1)
}

/// Moves `from` to `to` only if `to` did not exist: it reserves it empty with an exclusive
/// `create_dir` (`AlreadyExists` if it belongs to someone else) and renames on top. If it
/// cannot be moved, it removes its reservation.
pub(crate) fn reservar_y_mover(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    // `rename` replaces the own empty folder: on Linux, macOS and Windows 10+ on NTFS.
    let r = std::fs::rename(from, to);
    // FAT, exFAT or an old Windows do not overwrite a folder: the reservation is removed and it is
    // tried again. If in that gap another one reserves it, the `rename` collides and it moves on to
    // the next id.
    #[cfg(windows)]
    if r.as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
    {
        std::fs::remove_dir(to)?;
        return rename_waiting(from, to).map_err(|e| {
            if to.exists() && from.exists() {
                std::io::ErrorKind::AlreadyExists.into()
            } else {
                e
            }
        });
    }
    if r.is_err() {
        let _ = std::fs::remove_dir(to);
    }
    r
}

/// Renames the folder `from` to `to`, which does not exist. On Windows, an antivirus or the indexer
/// with a freshly copied file open make it fail for a moment: it is tried again, with a few short
/// waits.
pub(crate) fn rename_waiting(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    for ms in [50, 100, 200, 400, 800] {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && !to.exists() => {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            r => return r,
        }
    }
    std::fs::rename(from, to)
}

/// Name for a folder that is being filled or deleted: nothing lists it, and if that is cut
/// `purge_stale_imports` deletes it a day later.
fn staging_name() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{IMPORT_STAGING}{}-{}-{n}", now_secs(), std::process::id())
}

/// Deletes the folder `dir`, which is already whole on another disk: it disappears at once, so if
/// it is cut nothing is left that looks like an instance or its backups.
fn retire(dir: &Path) -> Result<()> {
    let hidden = dir.with_file_name(staging_name());
    rename_waiting(dir, &hidden).map_err(|e| Error::io(dir, e))?;
    if let Err(e) = std::fs::remove_dir_all(&hidden) {
        tracing::warn!(error = %Error::io(&hidden, e), "leftovers of a move to another disk");
    }
    Ok(())
}

/// Creates the instance in `dir` if it was free (`false` if it belongs to someone else). If
/// it fails halfway it removes what it created, which is still empty: without
/// `instance.json` the folder is not listed and would take up the id.
fn crear_en(dir: &Path, instance: &Instance) -> Result<bool> {
    match std::fs::create_dir(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(Error::io(dir, e)),
    }
    let game = dir.join("game");
    let r = std::fs::create_dir(&game)
        .map_err(|e| Error::io(&game, e))
        .and_then(|()| write_json_std(&dir.join("instance.json"), instance));
    if r.is_err() {
        let _ = std::fs::remove_dir(&game);
        let _ = std::fs::remove_dir(dir);
    }
    r.map(|()| true)
}

/// Leaves the instance just recovered to `dir` with its id in `instance.json` and its backups, now
/// in `brought`, in `backups`. The id first: it is what the following actions use.
fn colocar_recuperada(
    dir: &Path,
    instance: &Instance,
    brought: &Path,
    backups: &Path,
) -> Result<()> {
    write_json_std(&dir.join("instance.json"), instance)?;
    colocar_backups(brought, backups)
}

/// Moves the backups `de` that an instance brings (from the trash or the import), if any, to
/// `backups`.
pub(crate) fn colocar_backups(de: &Path, backups: &Path) -> Result<()> {
    if de.exists() {
        if let Some(padre) = backups.parent() {
            std::fs::create_dir_all(padre).map_err(|e| Error::io(padre, e))?;
        }
        rename_waiting(de, backups).map_err(|e| Error::io(de, e))?;
    }
    Ok(())
}

/// Deletion date carried by the name of a trash folder (`<id>__<epoch>`).
fn trash_deleted_at(trash_id: &str) -> Option<i64> {
    trash_id
        .rsplit_once(TRASH_SEPARATOR)
        .and_then(|(_, t)| t.parse::<i64>().ok())
}

#[cfg(test)]
mod ida_y_vuelta;

#[cfg(test)]
mod mayusculas;

#[cfg(test)]
mod other_disk;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::core;
    use std::sync::Arc;

    /// All the variants, in the order of `posicion` (its exhaustive `match` fails the
    /// compilation when one is added and forces it to be put here).
    const LOADERS: [LoaderKind; 9] = [
        LoaderKind::Vanilla,
        LoaderKind::Fabric,
        LoaderKind::Quilt,
        LoaderKind::Forge,
        LoaderKind::NeoForge,
        LoaderKind::LabyMod,
        LoaderKind::Custom,
        LoaderKind::Horizon,
        LoaderKind::Bedrock,
    ];

    fn posicion(l: LoaderKind) -> usize {
        match l {
            LoaderKind::Vanilla => 0,
            LoaderKind::Fabric => 1,
            LoaderKind::Quilt => 2,
            LoaderKind::Forge => 3,
            LoaderKind::NeoForge => 4,
            LoaderKind::LabyMod => 5,
            LoaderKind::Custom => 6,
            LoaderKind::Horizon => 7,
            LoaderKind::Bedrock => 8,
        }
    }

    #[test]
    fn edicion_de_cada_loader() {
        for l in LOADERS {
            let esperada = match l {
                LoaderKind::Bedrock => Edition::Bedrock,
                LoaderKind::Horizon => Edition::Horizon,
                _ => Edition::Java,
            };
            assert_eq!(l.edition(), esperada, "{l:?}");
        }
        for e in Edition::ALL {
            assert_eq!(Edition::parse(e.as_str()), Some(e));
        }
        // Like `LoaderKind::parse`: `--edition Java` works as `--loader Fabric` does.
        assert_eq!(Edition::parse("Java"), Some(Edition::Java));
        assert_eq!(Edition::parse("BEDROCK"), Some(Edition::Bedrock));
        assert_eq!(Edition::parse("pocket"), None);
    }

    #[test]
    fn loader_serde_acepta_cada_variante_en_cualquier_caja() {
        let pos: Vec<usize> = LOADERS.iter().map(|l| posicion(*l)).collect();
        assert_eq!(
            pos,
            (0..LOADERS.len()).collect::<Vec<_>>(),
            "falta una variante en LOADERS"
        );
        for l in LOADERS {
            let nombre = l.as_str();
            for texto in [nombre.to_owned(), nombre.to_uppercase()] {
                let json = serde_json::to_string(&texto).unwrap();
                assert_eq!(
                    serde_json::from_str::<LoaderKind>(&json).unwrap(),
                    l,
                    "{texto}"
                );
            }
            // Round trip: it is written in lowercase, same as `as_str`.
            let escrito = serde_json::to_string(&l).unwrap();
            assert_eq!(escrito, format!("\"{nombre}\""));
            assert_eq!(serde_json::from_str::<LoaderKind>(&escrito).unwrap(), l);
        }
        let err = serde_json::from_str::<LoaderKind>("\"rift\"").unwrap_err();
        assert!(err.to_string().contains("unknown loader: rift"), "{err}");
    }

    #[test]
    fn loader_parse_or_err_conserva_el_mensaje() {
        assert_eq!(
            LoaderKind::parse_or_err("NeoForge").unwrap(),
            LoaderKind::NeoForge
        );
        let err = LoaderKind::parse_or_err("rift").unwrap_err();
        assert_eq!(err.kind(), "invalid_input");
        assert_eq!(err.to_string(), "unknown loader: rift");
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Fabulously Optimized"), "fabulously-optimized");
        assert_eq!(slugify("  Técnico   ñandú!! "), "tecnico-nandu");
        assert_eq!(slugify("¿?"), "instancia");
        assert_eq!(slugify(&"a".repeat(100)).len(), 48);
    }

    #[test]
    fn slugify_esquiva_los_nombres_reservados_de_windows() {
        assert_eq!(slugify("CON"), "instancia-con");
        assert_eq!(slugify(" Con "), "instancia-con");
        assert_eq!(slugify("LPT1"), "instancia-lpt1");
        assert_eq!(slugify("cóm1"), "instancia-com1");
        assert_eq!(slugify("aux-"), "instancia-aux");
        // Only the whole name counts: the rest is not touched.
        assert_eq!(slugify("Consola"), "consola");
        assert_eq!(slugify("com0"), "com0");
        assert_eq!(slugify("com10"), "com10");
        assert_eq!(slugify("con 2"), "con-2");
        assert_eq!(slugify("instancia-con"), "instancia-con");
    }

    fn fabric() -> GameVersion {
        GameVersion {
            mc: "26.2".into(),
            loader: LoaderKind::Fabric,
            loader_version: Some("0.19.3".into()),
            extra: Default::default(),
        }
    }

    /// Saves an instance with the given name and last game.
    async fn instancia(core: &Core, nombre: &str, jugada: Option<i64>) -> Instance {
        let mut i = core
            .create_instance(NewInstance {
                name: nombre.into(),
                game: fabric(),
            })
            .await
            .unwrap();
        i.last_played = jugada;
        core.save_instance(&i).await.unwrap();
        i
    }

    #[tokio::test]
    async fn la_mas_reciente_de_una_edicion() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let err = core.latest_instance_of(Edition::Java).await.unwrap_err();
        assert_eq!(err.kind(), "instance_not_found");
        assert!(err.to_string().starts_with("No java instances."));

        let vieja = instancia(&core, "Vieja", Some(100)).await;
        let _ = instancia(&core, "Sin jugar", None).await;
        let nueva = instancia(&core, "Nueva", Some(200)).await;
        let id = |e| core.latest_instance_of(e);
        assert_eq!(id(Edition::Java).await.unwrap().id, nueva.id);
        // The played one beats those that were not played; without playing, the one created later.
        let mut v = core.get_instance(&vieja.id).await.unwrap();
        v.last_played = None;
        core.save_instance(&v).await.unwrap();
        let mut n = core.get_instance(&nueva.id).await.unwrap();
        n.last_played = None;
        core.save_instance(&n).await.unwrap();
        let elegida = id(Edition::Java).await.unwrap();
        let mas_nueva = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .max_by_key(|i| i.created_at)
            .unwrap();
        assert_eq!(elegida.created_at, mas_nueva.created_at);
        assert_eq!(
            id(Edition::Horizon).await.unwrap_err().kind(),
            "instance_not_found"
        );
    }

    #[tokio::test]
    async fn lista_sin_carpeta_de_instancias_es_vacia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let _ = std::fs::remove_dir_all(core.paths().instances_dir());
        assert!(core.list_instances().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn lista_ordena_por_ultima_partida_y_luego_por_nombre() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        instancia(&core, "zeta", None).await;
        instancia(&core, "Beta", Some(10)).await;
        instancia(&core, "alfa", Some(10)).await;
        instancia(&core, "Reciente", Some(99)).await;
        instancia(&core, "Árbol", None).await;
        let nombres: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.name)
            .collect();
        // Most recent first; on equal date, by name without uppercase (without folding accents:
        // "Árbol" goes after "zeta").
        assert_eq!(nombres, ["Reciente", "alfa", "Beta", "zeta", "Árbol"]);
    }

    #[tokio::test]
    async fn lista_salta_lo_que_no_es_una_instancia_legible() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let buena = instancia(&core, "Buena", Some(5)).await;
        let raiz = core.paths().instances_dir();
        // Broken JSON, empty folder, loose file and an `instance.json` that is a folder.
        std::fs::create_dir_all(raiz.join("rota")).unwrap();
        std::fs::write(raiz.join("rota/instance.json"), b"{ no es json").unwrap();
        std::fs::create_dir_all(raiz.join("vacia")).unwrap();
        std::fs::write(raiz.join("suelto.txt"), b"hola").unwrap();
        std::fs::create_dir_all(raiz.join("carpeta/instance.json")).unwrap();
        let lista = core.list_instances().await.unwrap();
        assert_eq!(lista.len(), 1);
        assert_eq!(lista[0].id, buena.id);
    }

    #[tokio::test]
    async fn ciclo_de_vida() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Mi mundo".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let b = core
            .create_instance(NewInstance {
                name: "mi MUNDO".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        assert_eq!(a.id, "mi-mundo");
        assert_eq!(b.id, "mi-mundo-2");
        assert!(core.instance_game_dir(&a.id).unwrap().is_dir());
        assert_eq!(core.list_instances().await.unwrap().len(), 2);
        assert_eq!(
            core.find_instance("mi-mundo-2").await.unwrap().id,
            "mi-mundo-2"
        );
        match core.find_instance("mi mundo").await {
            Err(Error::AmbiguousInstance { candidates, .. }) => {
                assert_eq!(candidates.len(), 2);
                assert!(candidates.contains(&"mi-mundo".to_owned()));
                assert!(candidates.contains(&"mi-mundo-2".to_owned()));
            }
            other => panic!("se esperaba ambigua: {other:?}"),
        }
        // Id prefix shared by both: also ambiguous.
        assert!(matches!(
            core.find_instance("mi-mun").await,
            Err(Error::AmbiguousInstance { .. })
        ));
        assert!(matches!(
            core.find_instance("nada").await,
            Err(Error::InstanceNotFound(_))
        ));

        let a = core.record_play_session(&a.id, 120).await.unwrap();
        assert_eq!(a.playtime_seconds, 120);
        assert!(a.last_played.is_some());
        assert_eq!(core.list_instances().await.unwrap()[0].id, "mi-mundo");

        let t = core.delete_instance("mi-mundo").await.unwrap();
        assert_eq!(core.list_instances().await.unwrap().len(), 1);
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
        // Meanwhile, another instance takes the id.
        core.create_instance(NewInstance {
            name: "Mi mundo".into(),
            game: fabric(),
        })
        .await
        .unwrap();
        let restored = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(restored.id, "mi-mundo-3");
        assert_eq!(restored.playtime_seconds, 120);
        assert!(core.list_trash().await.unwrap().is_empty());

        let t = core.delete_instance("mi-mundo-2").await.unwrap();
        assert_eq!(core.purge_expired_trash().await.unwrap(), 0);
        core.purge_instance(&t.trash_id).await.unwrap();
        assert!(core.list_trash().await.unwrap().is_empty());
        assert!(core.get_instance("../x").await.is_err());
    }

    #[tokio::test]
    async fn backups_acompanan_a_la_instancia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("backup-1.zip"), "zip").unwrap();

        let t = core.delete_instance(&a.id).await.unwrap();
        assert!(!backups.exists());
        // A new instance with the same name inherits nothing.
        let b = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        assert_eq!(b.id, "survival");
        assert!(!core.paths().backups_dir().join("survival").exists());

        // On recovery it changes id and its backups follow it.
        let restored = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(restored.id, "survival-2");
        assert!(
            core.paths()
                .backups_dir()
                .join("survival-2/backup-1.zip")
                .exists()
        );

        // An id with orphan backups is not reused.
        std::fs::create_dir_all(core.paths().backups_dir().join("otra")).unwrap();
        let c = core
            .create_instance(NewInstance {
                name: "Otra".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        assert_eq!(c.id, "otra-2");
    }

    /// Duplicating copies `game/`, `content.json` and the settings into a new instance, without
    /// the backups, the game log or the play time, and without touching the original.
    #[tokio::test]
    async fn duplicar_copia_la_instancia_sin_sus_backups() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut a = instancia(&core, "Survival", Some(1_700_000_000)).await;
        a.java.memory_mb = Some(4096);
        a.playtime_seconds = 600;
        core.save_instance(&a).await.unwrap();
        let carpeta = core.instance_dir(&a.id).unwrap();
        std::fs::create_dir_all(carpeta.join("game/saves/Mundo")).unwrap();
        std::fs::write(carpeta.join("game/saves/Mundo/level.dat"), "nivel").unwrap();
        std::fs::write(carpeta.join("content.json"), "{\"schema\":1,\"files\":[]}").unwrap();
        std::fs::write(carpeta.join(crate::sessions::RECORD_FILE), "{}").unwrap();
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("backup-1.zip"), "zip").unwrap();
        let antes = std::fs::read(carpeta.join("instance.json")).unwrap();

        let b = core.duplicate_instance(&a.id, None).await.unwrap();
        assert_eq!(b.id, "survival-copia");
        assert_eq!(b.name, "Survival (copia)");
        assert_eq!(b.game, a.game);
        assert_eq!(b.java.memory_mb, Some(4096));
        assert_eq!((b.playtime_seconds, b.last_played), (0, None));
        assert_eq!(core.get_instance(&b.id).await.unwrap().name, b.name);
        let copia = core.instance_dir(&b.id).unwrap();
        assert_eq!(
            std::fs::read_to_string(copia.join("game/saves/Mundo/level.dat")).unwrap(),
            "nivel"
        );
        assert!(copia.join("content.json").is_file());
        assert!(!copia.join(crate::sessions::RECORD_FILE).exists());
        assert!(!core.paths().backups_dir().join(&b.id).exists());
        // La original, intacta.
        assert_eq!(std::fs::read(carpeta.join("instance.json")).unwrap(), antes);
        assert!(backups.join("backup-1.zip").is_file());
        // Ni carpetas de copia a medias.
        let sueltas: Vec<_> = std::fs::read_dir(core.paths().instances_dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(sueltas.is_empty(), "{sueltas:?}");
    }

    /// Duplicating does not copy symbolic links (writing through the copy would change the
    /// original) nor a half-done bisection of the original.
    #[cfg(unix)]
    #[tokio::test]
    async fn duplicar_no_copia_enlaces_ni_la_biseccion() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let carpeta = core.instance_dir(&a.id).unwrap();
        let fuera = dir.path().join("fuera");
        std::fs::create_dir_all(&fuera).unwrap();
        std::fs::create_dir_all(carpeta.join("game/mods")).unwrap();
        std::fs::write(carpeta.join("game/mods/a.jar"), "jar").unwrap();
        std::os::unix::fs::symlink(&fuera, carpeta.join("game/saves")).unwrap();
        std::os::unix::fs::symlink(fuera.join("x"), carpeta.join("game/mods/enlace.jar")).unwrap();
        std::fs::create_dir_all(carpeta.join(".doctor-bisect")).unwrap();
        std::fs::write(carpeta.join(".doctor-bisect/state.json"), "{}").unwrap();

        let b = core.duplicate_instance(&a.id, None).await.unwrap();
        let copia = core.instance_dir(&b.id).unwrap();
        assert_eq!(
            std::fs::read_to_string(copia.join("game/mods/a.jar")).unwrap(),
            "jar"
        );
        for sin in ["game/saves", "game/mods/enlace.jar", ".doctor-bisect"] {
            assert!(std::fs::symlink_metadata(copia.join(sin)).is_err(), "{sin}");
        }
        assert!(carpeta.join(".doctor-bisect/state.json").is_file());
    }

    /// With a name whose id already exists, the copy takes the next free one: it overwrites
    /// nothing.
    #[tokio::test]
    async fn duplicar_no_pisa_otra_instancia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let otra = nueva(&core, "Otra").await;
        let json_otra =
            std::fs::read(core.instance_dir(&otra.id).unwrap().join("instance.json")).unwrap();

        let b = core.duplicate_instance(&a.id, Some("Otra")).await.unwrap();
        assert_eq!(b.id, "otra-2");
        assert_eq!(b.name, "Otra");
        assert_eq!(
            std::fs::read(core.instance_dir(&otra.id).unwrap().join("instance.json")).unwrap(),
            json_otra
        );
        // Another copy with the default name does not collide with the first one either.
        let c = core.duplicate_instance(&a.id, None).await.unwrap();
        let d = core.duplicate_instance(&a.id, None).await.unwrap();
        assert_eq!(
            (c.id.as_str(), d.id.as_str()),
            ("survival-copia", "survival-copia-2")
        );
        assert!(matches!(
            core.duplicate_instance(&a.id, Some("  ")).await,
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            core.duplicate_instance("nada", None).await,
            Err(Error::InstanceNotFound(_))
        ));
    }

    #[tokio::test]
    async fn creaciones_simultaneas_no_comparten_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let core = core.clone();
            tasks.push(tokio::spawn(async move {
                core.create_instance(NewInstance {
                    name: "Pack".into(),
                    game: fabric(),
                })
                .await
                .unwrap()
                .id
            }));
        }
        let mut ids = Vec::new();
        for t in tasks {
            ids.push(t.await.unwrap());
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 6, "{ids:?}");
    }

    async fn nueva(core: &Core, name: &str) -> Instance {
        core.create_instance(NewInstance {
            name: name.into(),
            game: fabric(),
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn purga_lo_caducado_y_deja_lo_reciente() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let vieja = nueva(&core, "Vieja").await;
        let reciente = nueva(&core, "Reciente").await;
        let t = core.delete_instance(&vieja.id).await.unwrap();
        core.delete_instance(&reciente.id).await.unwrap();
        // It was deleted more than 30 days ago: the date is in the folder name.
        let trash = core.paths().trash_dir();
        let caducada = trash.join(format!(
            "{}__{}",
            vieja.id,
            now_secs() - TRASH_RETENTION_SECS
        ));
        std::fs::rename(trash.join(&t.trash_id), &caducada).unwrap();

        assert_eq!(core.purge_expired_trash().await.unwrap(), 1);
        assert!(!caducada.exists());
        let quedan = core.list_trash().await.unwrap();
        assert_eq!(quedan.len(), 1);
        assert_eq!(quedan[0].instance.id, reciente.id);
        assert_eq!(core.purge_expired_trash().await.unwrap(), 0);
    }

    /// One expired entry with a folder that cannot be emptied does not keep the other ones.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_entry_that_cannot_be_deleted_does_not_stop_the_purge() {
        use std::os::unix::fs::PermissionsExt;
        // root skips permissions.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let trash = core.paths().trash_dir();
        let expired = now_secs() - TRASH_RETENTION_SECS;
        for name in ["Uno", "Dos", "Tres"] {
            let i = nueva(&core, name).await;
            let mods = core.instance_game_dir(&i.id).unwrap().join("mods");
            std::fs::create_dir_all(&mods).unwrap();
            std::fs::write(mods.join("a.jar"), "jar").unwrap();
            let t = core.delete_instance(&i.id).await.unwrap();
            std::fs::rename(
                trash.join(t.trash_id),
                trash.join(format!("{}__{expired}", i.id)),
            )
            .unwrap();
        }
        // The first one that the disk lists, so that the others come after it.
        let first = std::fs::read_dir(&trash).unwrap().next().unwrap().unwrap();
        let mods = first.path().join("game/mods");
        std::fs::set_permissions(&mods, std::fs::Permissions::from_mode(0o555)).unwrap();

        let _ = core.purge_expired_trash().await;
        let left: Vec<_> = std::fs::read_dir(&trash)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
        let mods = left[0].join("game/mods");
        std::fs::set_permissions(&mods, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Deleted with the clock two years behind (no battery, before it is set): once the clock is
    /// right, what was deleted a moment ago still has its days in the trash.
    #[tokio::test]
    async fn a_delete_with_the_clock_behind_keeps_its_days_in_the_trash() {
        const BEHIND: i64 = 2 * 365 * 24 * 3600;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let i = nueva(&core, "Survival").await;
        // Created and played yesterday by the right clock, which today's wrong one has not reached.
        let yesterday = now_secs() + BEHIND - 24 * 3600;
        core.update_instance(&i.id, |i| {
            i.created_at = yesterday;
            i.last_played = Some(yesterday);
        })
        .await
        .unwrap();
        let t = core.delete_instance(&i.id).await.unwrap();

        // The clock is set right: the same as moving back every date that was written.
        let trash = core.paths().trash_dir();
        let right = trash.join(format!("{}__{}", i.id, t.deleted_at - BEHIND));
        std::fs::rename(trash.join(&t.trash_id), &right).unwrap();
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(right.join("instance.json")).unwrap()).unwrap();
        json["created_at"] = (yesterday - BEHIND).into();
        json["last_played"] = (yesterday - BEHIND).into();
        std::fs::write(right.join("instance.json"), json.to_string()).unwrap();

        assert_eq!(core.purge_expired_trash().await.unwrap(), 0);
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn recuperar_devuelve_instancia_y_backups() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Creativo").await;
        let game = core.instance_game_dir(&a.id).unwrap();
        std::fs::write(game.join("options.txt"), "fov:90").unwrap();
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("backup-1.zip"), "zip").unwrap();

        let t = core.delete_instance(&a.id).await.unwrap();
        assert!(
            core.paths()
                .trash_dir()
                .join(&t.trash_id)
                .join(".backups/backup-1.zip")
                .exists()
        );
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, a.id);
        assert_eq!(
            std::fs::read_to_string(game.join("options.txt")).unwrap(),
            "fov:90"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("backup-1.zip")).unwrap(),
            "zip"
        );
        assert!(!core.instance_dir(&a.id).unwrap().join(".backups").exists());
        assert!(core.list_trash().await.unwrap().is_empty());
        assert_eq!(core.get_instance(&a.id).await.unwrap().id, a.id);
    }

    #[tokio::test]
    async fn recuperar_con_id_ocupado_no_toca_los_backups_del_otro() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Hardcore").await;
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(backups.join(&a.id)).unwrap();
        std::fs::write(backups.join(&a.id).join("viejo.zip"), "viejo").unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();

        let b = nueva(&core, "Hardcore").await;
        assert_eq!(b.id, a.id);
        std::fs::create_dir_all(backups.join(&b.id)).unwrap();
        std::fs::write(backups.join(&b.id).join("nuevo.zip"), "nuevo").unwrap();

        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "hardcore-2");
        assert_eq!(
            core.get_instance("hardcore-2").await.unwrap().id,
            "hardcore-2"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("hardcore-2/viejo.zip")).unwrap(),
            "viejo"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("hardcore/nuevo.zip")).unwrap(),
            "nuevo"
        );
        assert!(!backups.join("hardcore/viejo.zip").exists());
    }

    /// With the original id free but `backups/<id>` taken (leftovers of a half-done delete, or
    /// of another instance), recovering neither mixes nor leaves the instance half done: it goes
    /// to another id.
    #[tokio::test]
    async fn recuperar_con_backups_ajenos_en_el_id_libre() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Hardcore").await;
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(backups.join(&a.id)).unwrap();
        std::fs::write(backups.join(&a.id).join("propio.zip"), "propio").unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        // Loose backups remain at the id the instance left free.
        std::fs::create_dir_all(backups.join(&a.id)).unwrap();
        std::fs::write(backups.join(&a.id).join("ajeno.zip"), "ajeno").unwrap();

        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "hardcore-2");
        assert_eq!(
            core.get_instance("hardcore-2").await.unwrap().id,
            "hardcore-2"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("hardcore-2/propio.zip")).unwrap(),
            "propio"
        );
        assert_eq!(
            std::fs::read_to_string(backups.join("hardcore/ajeno.zip")).unwrap(),
            "ajeno"
        );
        assert!(!backups.join("hardcore/propio.zip").exists());
        assert!(!core.instance_dir("hardcore").unwrap().exists());
        assert!(core.list_trash().await.unwrap().is_empty());
    }

    /// What `import_staging_dir` + `place_imported` (an import) leaves with a mark in `game/`
    /// and the name "Importada". Returns the id it got.
    async fn importar(core: &Core, previsto: &str, base: &str) -> String {
        let staged = core.import_staging_dir().await.unwrap();
        std::fs::create_dir(staged.join("game")).unwrap();
        std::fs::write(staged.join("game/marca"), "importada").unwrap();
        let instance = Instance {
            schema: INSTANCE_SCHEMA,
            id: String::new(),
            name: "Importada".into(),
            game: fabric(),
            created_at: now_secs(),
            last_played: None,
            playtime_seconds: 0,
            java: JavaSettings::default(),
            window: WindowSettings::default(),
            backups: BackupSettings::default(),
            dev_console: false,
            imported_from: None,
            extra: Default::default(),
        };
        core.place_imported(&staged, previsto, base, instance)
            .await
            .unwrap()
            .id
    }

    /// Recovering and importing with the same id at once: each one gets a different folder with
    /// its own contents. The `Barrier` brings the two sides together in each round.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn recuperar_e_importar_a_la_vez_no_comparten_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(core(dir.path()).await);
        for ronda in 0..200 {
            let nombre = format!("Ronda {ronda}");
            let a = nueva(&core, &nombre).await;
            let t = core.delete_instance(&a.id).await.unwrap();
            let barrera = Arc::new(tokio::sync::Barrier::new(2));
            let recuperar = {
                let (core, barrera, trash_id) = (core.clone(), barrera.clone(), t.trash_id.clone());
                tokio::spawn(async move {
                    barrera.wait().await;
                    core.restore_instance(&trash_id).await.unwrap()
                })
            };
            let importar = {
                let (core, barrera, id) = (core.clone(), barrera.clone(), a.id.clone());
                tokio::spawn(async move {
                    barrera.wait().await;
                    importar(&core, &id, &id).await
                })
            };
            let recuperada = recuperar.await.unwrap();
            let importada = importar.await.unwrap();
            assert_ne!(
                recuperada.id, importada,
                "ronda {ronda}: se quedaron el mismo id"
            );
            assert_eq!(
                core.get_instance(&recuperada.id).await.unwrap().name,
                nombre
            );
            assert!(
                core.instance_game_dir(&recuperada.id).unwrap().is_dir(),
                "ronda {ronda}: falta la carpeta recuperada"
            );
            assert!(
                !core
                    .instance_game_dir(&recuperada.id)
                    .unwrap()
                    .join("marca")
                    .exists(),
                "ronda {ronda}: la importación escribió en la recuperada"
            );
            assert_eq!(
                core.get_instance(&importada).await.unwrap().name,
                "Importada"
            );
            let marca = core.instance_game_dir(&importada).unwrap().join("marca");
            assert_eq!(std::fs::read_to_string(marca).unwrap(), "importada");
        }
    }

    /// The sweep leaves alone a folder in use, however old: it is a download of a computer that
    /// slept for days. Released to be placed, it counts as just made; if its owner dies, it goes.
    #[tokio::test]
    async fn the_sweep_respects_a_staging_folder_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let day = IMPORT_STAGING_MAX_SECS;
        let staged = core.import_staging_dir().await.unwrap();
        std::fs::create_dir(staged.join("game")).unwrap();
        std::fs::create_dir_all(&staged.backups).unwrap();
        core.purge_stale_imports(now_secs() + 3 * day).await;
        assert!(staged.join("game").is_dir(), "swept while in use");
        assert!(staged.backups.is_dir(), "its backups swept while in use");

        // Its lock file is old by now, as after that sleep.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * day as u64);
        let lock = staged.lock.lock().unwrap().take().unwrap();
        lock.set_modified(old).unwrap();
        *staged.lock.lock().unwrap() = Some(lock);
        staged.release();
        assert!(!is_stale_staging(&staged, now_secs() - 3 * day, now_secs()));

        let (left, backups) = (staged.to_path_buf(), staged.backups.clone());
        drop(staged);
        core.purge_stale_imports(now_secs() + day / 2).await;
        assert!(left.is_dir(), "swept before a day");
        core.purge_stale_imports(now_secs() + 3 * day).await;
        assert!(!left.exists(), "an interrupted one stays for ever");
        assert!(!backups.exists(), "its backups stay for ever");
    }

    /// A process that is being started has a copy of the lock until its own program begins.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_process_being_started_does_not_keep_a_staging_folder() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        for released in [false, true] {
            let staged = core.import_staging_dir().await.unwrap();
            let left = staged.to_path_buf();
            let starting = crate::testutil::Starting::new();
            if released {
                staged.release();
            }
            drop(staged);
            core.purge_stale_imports(now_secs() + 3 * IMPORT_STAGING_MAX_SECS)
                .await;
            let stays = left.exists();
            starting.finish();
            assert!(!stays, "an interrupted one stays (released: {released})");
        }
    }

    /// An antivirus or the indexer has a freshly copied backup open: it is waited for, as with the
    /// files of the instance, instead of throwing away all that was copied.
    #[cfg(windows)]
    #[test]
    fn las_copias_esperan_a_quien_las_tiene_abiertas() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("from"), tmp.path().join("backups/a"));
        std::fs::create_dir(&from).unwrap();
        std::fs::write(from.join("backup-1.zip"), "zip").unwrap();
        let held = std::fs::File::open(from.join("backup-1.zip")).unwrap();
        let holder = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        colocar_backups(&from, &to).unwrap();
        holder.join().unwrap();
        assert!(to.join("backup-1.zip").is_file());
        assert!(!from.exists());
    }

    #[tokio::test]
    async fn a_foreign_name_is_saved_in_one_short_line() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let staged = core.import_staging_dir().await.unwrap();
        let long = format!("Pack\t{}end", "\n".repeat(1000));
        let i = Instance::nueva(&long, fabric());
        core.place_imported(&staged, "pack", "pack", i)
            .await
            .unwrap();
        let name = core.get_instance("pack").await.unwrap().name;
        assert!(name.starts_with("Pack"), "{name:?}");
        assert!(name.chars().count() <= MAX_NAME, "{}", name.len());
        assert!(!name.contains(char::is_control), "{name:?}");

        let new = NewInstance {
            name: format!("Mía{}", "ñ".repeat(5000)),
            game: fabric(),
        };
        let name = core.create_instance(new).await.unwrap().name;
        assert_eq!(name.chars().count(), MAX_NAME);
    }

    /// While it is being placed the hidden folder already has its `instance.json`: it is not
    /// listed, and if the process dies there it takes up no id. Placed, only the instance is left.
    #[tokio::test]
    async fn a_staging_folder_is_not_listed_and_leaves_no_lock_behind() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let staged = core.import_staging_dir().await.unwrap();
        std::fs::create_dir(staged.join("game")).unwrap();
        let i = Instance::nueva("Pack", fabric());
        write_json_std(&staged.join("instance.json"), &i).unwrap();
        assert!(core.list_instances().await.unwrap().is_empty());
        let i = core
            .place_imported(&staged, "pack", "pack", i)
            .await
            .unwrap();
        assert_eq!(i.id, "pack");
        assert_eq!(core.list_instances().await.unwrap().len(), 1);
        let placed = core.instance_dir("pack").unwrap();
        let mut names: Vec<_> = std::fs::read_dir(placed)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["game", "instance.json"]);
    }

    /// On startup the folders of interrupted imports older than a day are deleted; recent ones
    /// (another import may still be running) and everything else are not touched.
    #[tokio::test]
    async fn abrir_borra_solo_importaciones_cortadas_viejas() {
        let dir = tempfile::tempdir().unwrap();
        let instances = dir.path().join("instances");
        let vieja = instances.join(format!(
            "{IMPORT_STAGING}{}-1-0",
            now_secs() - 2 * 24 * 3600
        ));
        let reciente = instances.join(format!("{IMPORT_STAGING}{}-1-0", now_secs()));
        let ajenas = [
            instances.join(".importando"),
            instances.join(".otra-cosa-0"),
            instances.join("importando-0-1-0"),
            instances.join(format!("{IMPORT_STAGING}no-es-fecha")),
        ];
        for d in [&vieja, &reciente].into_iter().chain(&ajenas) {
            std::fs::create_dir_all(d.join("game")).unwrap();
            std::fs::write(d.join("game/mundo.dat"), "datos").unwrap();
        }
        let core = core(dir.path()).await;
        assert!(!vieja.exists());
        assert!(reciente.join("game/mundo.dat").exists());
        for d in &ajenas {
            assert!(d.join("game/mundo.dat").exists(), "{}", d.display());
        }
        assert!(core.list_instances().await.unwrap().is_empty());
    }

    /// Two recoveries of the same entry: one wins and the other fails without leaving a
    /// reserved empty folder.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn recuperar_dos_veces_lo_mismo_no_deja_reservas() {
        for ronda in 0..50 {
            let dir = tempfile::tempdir().unwrap();
            let core = Arc::new(core(dir.path()).await);
            let a = nueva(&core, "Doble").await;
            let t = core.delete_instance(&a.id).await.unwrap();
            let barrera = Arc::new(tokio::sync::Barrier::new(2));
            let lanzar = || {
                let (core, barrera, trash_id) = (core.clone(), barrera.clone(), t.trash_id.clone());
                tokio::spawn(async move {
                    barrera.wait().await;
                    core.restore_instance(&trash_id).await
                })
            };
            let (x, y) = (lanzar(), lanzar());
            let resultados = [x.await.unwrap(), y.await.unwrap()];
            let bien: Vec<_> = resultados.iter().filter_map(|r| r.as_ref().ok()).collect();
            assert_eq!(bien.len(), 1, "ronda {ronda}: {resultados:?}");
            let carpetas = std::fs::read_dir(core.paths().instances_dir())
                .unwrap()
                .count();
            assert_eq!(carpetas, 1, "ronda {ronda}: sobra una carpeta reservada");
            assert!(core.instance_game_dir(&bien[0].id).unwrap().is_dir());
        }
    }

    /// What remains in `instances/` after cutting: each folder is a complete instance whose
    /// `instance.json` carries the id of its folder and has no `.backups` inside. Returns the ids.
    fn instancias_coherentes(datos: &std::path::Path, corte: usize) -> Vec<String> {
        let entradas = match std::fs::read_dir(datos.join("instances")) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => panic!("{e}"),
        };
        let mut ids = Vec::new();
        for e in entradas {
            let d = e.unwrap().path();
            let carpeta = d.file_name().unwrap().to_string_lossy().into_owned();
            let json = std::fs::read(d.join("instance.json"))
                .unwrap_or_else(|_| panic!("corte {corte}: {carpeta} se quedó sin instance.json"));
            let inst: Instance = serde_json::from_slice(&json).unwrap();
            assert_eq!(inst.id, carpeta, "corte {corte}: id cruzado en {carpeta}");
            assert!(
                d.join("game").is_dir(),
                "corte {corte}: {carpeta} sin game/"
            );
            assert!(
                !d.join(TRASH_BACKUPS).exists(),
                "corte {corte}: {carpeta} se quedó con los backups dentro"
            );
            ids.push(carpeta);
        }
        ids.sort();
        ids
    }

    /// Runs `f` on its own runtime and drops it after `cortes` wakeups. `true` if it finished
    /// earlier. Dropping the runtime waits for the disk operations that were left running.
    fn cortar_tras<F, Fut>(datos: &std::path::Path, cortes: usize, f: F) -> bool
    where
        F: FnOnce(Core) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        use std::task::Poll;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let terminada = rt.block_on(async {
            let core = core(datos).await;
            let mut tarea = std::pin::pin!(f(core));
            let mut despertares = 0;
            std::future::poll_fn(|cx| {
                if despertares == cortes {
                    return Poll::Ready(false);
                }
                despertares += 1;
                tarea.as_mut().poll(cx).map(|()| true)
            })
            .await
        });
        drop(rt);
        terminada
    }

    /// Dropping the recovery halfway (the window closes, a timeout) leaves the instance in the
    /// trash or recovered whole: without an empty folder taking up the id, without an
    /// `instance.json` with the id of another folder and with its backups in `backups/<id>`.
    /// With the original id both free and taken. It is cut after `cortes` wakeups, one more each
    /// time.
    #[test]
    fn recuperar_cancelado_no_deja_reservas() {
        for ocupado in [true, false] {
            let mut terminada = false;
            for cortes in 0..400 {
                let dir = tempfile::tempdir().unwrap();
                let trash_id = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        let core = core(dir.path()).await;
                        let a = nueva(&core, "Cortada").await;
                        let propios = core.paths().backups_dir().join(&a.id);
                        std::fs::create_dir_all(&propios).unwrap();
                        std::fs::write(propios.join("propio.zip"), "propio").unwrap();
                        let t = core.delete_instance(&a.id).await.unwrap();
                        if ocupado {
                            nueva(&core, "Cortada").await;
                        }
                        t.trash_id
                    });
                // What came before does not count as a wakeup: only the recovery is cut.
                terminada = cortar_tras(dir.path(), cortes, |core| async move {
                    core.restore_instance(&trash_id).await.unwrap();
                });
                let ids = instancias_coherentes(dir.path(), cortes);
                let en_papelera = std::fs::read_dir(dir.path().join("trash")).unwrap().count();
                let ajenas = usize::from(ocupado);
                assert_eq!(
                    ids.len() + en_papelera,
                    1 + ajenas,
                    "corte {cortes}: {ids:?}, {en_papelera} en la papelera"
                );
                let backups = dir.path().join("backups");
                if en_papelera == 0 {
                    let id = if ocupado { "cortada-2" } else { "cortada" };
                    assert!(ids.contains(&id.to_owned()), "corte {cortes}: {ids:?}");
                    assert_eq!(
                        std::fs::read_to_string(backups.join(id).join("propio.zip")).unwrap(),
                        "propio",
                        "corte {cortes}: los backups no siguieron a la instancia"
                    );
                }
                if ocupado {
                    assert!(
                        !backups.join("cortada/propio.zip").exists(),
                        "corte {cortes}: los backups fueron a la otra instancia"
                    );
                }
                if terminada {
                    break;
                }
            }
            assert!(terminada, "la recuperación no terminó en 400 despertares");
        }
    }

    /// Dropping the creation halfway does not leave a folder without `instance.json` (invisible
    /// in the list) that takes up the id forever: either there is no instance or it is whole.
    #[test]
    fn crear_cancelado_no_deja_reservas() {
        for cortes in 0..400 {
            let dir = tempfile::tempdir().unwrap();
            let terminada = cortar_tras(dir.path(), cortes, |core| async move {
                nueva(&core, "Cortada").await;
            });
            let ids = instancias_coherentes(dir.path(), cortes);
            assert!(ids.len() <= 1, "corte {cortes}: {ids:?}");
            if terminada {
                assert_eq!(ids, ["cortada"], "corte {cortes}");
                return;
            }
        }
        panic!("la creación no terminó en 400 despertares");
    }

    #[tokio::test]
    async fn borrar_recuperar_y_borrar_en_el_mismo_segundo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Rapida").await;
        std::fs::write(
            core.instance_game_dir(&a.id).unwrap().join("mundo.dat"),
            "1",
        )
        .unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        core.restore_instance(&t.trash_id).await.unwrap();
        let t2 = core.delete_instance(&a.id).await.unwrap();
        let papelera = core.list_trash().await.unwrap();
        assert_eq!(papelera.len(), 1);
        assert_eq!(papelera[0].trash_id, t2.trash_id);
        let dat = core
            .paths()
            .trash_dir()
            .join(&t2.trash_id)
            .join("game/mundo.dat");
        assert_eq!(std::fs::read_to_string(dat).unwrap(), "1");
    }

    #[tokio::test]
    async fn borrar_el_mismo_id_dos_veces_en_el_mismo_segundo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Doble").await;
        std::fs::write(
            core.instance_game_dir(&a.id).unwrap().join("mundo.dat"),
            "primera",
        )
        .unwrap();
        core.delete_instance(&a.id).await.unwrap();
        // Takes up in the trash the names of the next few seconds so that the collision is certain
        // even if the clock advances during the test.
        let trash = core.paths().trash_dir();
        let ahora = now_secs();
        for s in ahora..ahora + 5 {
            let d = trash.join(format!("{}__{s}", a.id));
            if !d.exists() {
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("ocupada"), "x").unwrap();
            }
        }
        let b = nueva(&core, "Doble").await;
        assert_eq!(b.id, a.id);
        std::fs::write(
            core.instance_game_dir(&b.id).unwrap().join("mundo.dat"),
            "segunda",
        )
        .unwrap();

        let t = core.delete_instance(&b.id).await.unwrap();
        let dat = trash.join(&t.trash_id).join("game/mundo.dat");
        assert_eq!(std::fs::read_to_string(dat).unwrap(), "segunda");
        let mut datos: Vec<String> = core
            .list_trash()
            .await
            .unwrap()
            .iter()
            .map(|t| {
                std::fs::read_to_string(trash.join(&t.trash_id).join("game/mundo.dat")).unwrap()
            })
            .collect();
        datos.sort();
        assert_eq!(datos, ["primera", "segunda"]);
        // The folders that took up the name remain intact.
        for s in ahora..ahora + 5 {
            let d = trash.join(format!("{}__{s}", a.id));
            assert!(d.exists());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn borrar_con_papelera_inaccesible_falla_sin_colgarse() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Bloqueada").await;
        let trash = core.paths().trash_dir();
        std::fs::create_dir_all(&trash).unwrap();
        // Without traverse permission it cannot be checked whether a name is free.
        std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o600)).unwrap();
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            core.delete_instance(&a.id),
        )
        .await;
        std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.expect("delete_instance se colgó").is_err());
        // The instance is still where it was.
        assert_eq!(core.get_instance(&a.id).await.unwrap().id, a.id);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn id_libre_con_instancias_inaccesibles_falla_sin_colgarse() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let instances = core.paths().instances_dir();
        std::fs::create_dir_all(&instances).unwrap();
        // Without traverse permission it cannot be checked whether an id is free.
        std::fs::set_permissions(&instances, std::fs::Permissions::from_mode(0o600)).unwrap();
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            core.unique_instance_id("Bloqueada"),
        )
        .await;
        std::fs::set_permissions(&instances, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.expect("unique_instance_id se colgó").is_err());
    }

    #[tokio::test]
    async fn papelera_con_instance_json_corrupto() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let trash = core.paths().trash_dir();
        let caducada = trash.join("rota__0");
        let reciente = trash.join(format!("rota-2__{}", now_secs()));
        let sin_fecha = trash.join("algo-del-usuario");
        let viejo_sin_fecha = trash.join("otra__no-es-fecha");
        for d in [&caducada, &reciente, &sin_fecha, &viejo_sin_fecha] {
            std::fs::create_dir_all(d.join("game")).unwrap();
            std::fs::write(d.join("instance.json"), "{ no es json").unwrap();
            std::fs::write(d.join("game/mundo.dat"), "datos").unwrap();
        }
        // Without a readable instance.json it can be neither shown nor recovered.
        assert!(core.list_trash().await.unwrap().is_empty());
        assert!(core.restore_instance("rota__0").await.is_err());
        // But the date in the name is enough to purge it when it expires.
        assert_eq!(core.purge_expired_trash().await.unwrap(), 1);
        assert!(!caducada.exists());
        assert!(reciente.join("game/mundo.dat").exists());
        assert!(sin_fecha.join("game/mundo.dat").exists());
        assert!(viejo_sin_fecha.join("game/mundo.dat").exists());
    }

    // --- Invariant: each instance's id is the name of its folder and is not repeated ---

    fn copiar_carpeta(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let dest = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copiar_carpeta(&e.path(), &dest);
            } else {
                std::fs::copy(e.path(), dest).unwrap();
            }
        }
    }

    /// Names of the `instances/` folders that have `instance.json`.
    fn carpetas(core: &Core) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(core.paths().instances_dir())
            .map(|rd| {
                rd.map(|e| e.unwrap())
                    .filter(|e| e.path().join("instance.json").is_file())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }

    /// The id of each listed instance is that of its folder, without repeats, `get_instance`
    /// returns the same one and it is a valid id. That `survival` and `SURVIVAL` are two
    /// instances is only allowed by case-sensitive disks; on the others the two folders cannot
    /// even exist.
    async fn comprobar_ids(core: &Core) {
        let listadas = core.list_instances().await.unwrap();
        let mut ids: Vec<String> = listadas.iter().map(|i| i.id.clone()).collect();
        ids.sort();
        assert_eq!(
            ids,
            carpetas(core),
            "ids listados distintos de las carpetas"
        );
        let mut unicos = ids.clone();
        unicos.dedup();
        assert_eq!(unicos.len(), ids.len(), "ids repetidos: {ids:?}");
        for i in &listadas {
            assert!(single_segment(&i.id).is_ok());
            assert!(
                slugify(&i.id).eq_ignore_ascii_case(&i.id),
                "id que no es un slug"
            );
            let otra = core.get_instance(&i.id).await.unwrap();
            assert_eq!(otra.id, i.id);
            assert_eq!(otra.name, i.name);
            assert_eq!(core.find_instance(&i.id).await.unwrap().id, i.id);
        }
    }

    #[tokio::test]
    async fn carpeta_copiada_a_mano_tiene_su_propio_id() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));

        comprobar_ids(&core).await;
        let copia = core.get_instance("survival-copia").await.unwrap();
        assert_eq!(copia.id, "survival-copia");
        assert_eq!(copia.name, "Survival");
        // Borrar la copia no toca la original.
        core.delete_instance("survival-copia").await.unwrap();
        assert!(instances.join("survival/instance.json").is_file());
        assert!(!instances.join("survival-copia").exists());
        comprobar_ids(&core).await;
    }

    /// A hand-made copy is restored with the id of its folder, not with the original's that its
    /// `instance.json` carries, and its backups go with it.
    #[tokio::test]
    async fn copia_a_mano_se_restaura_con_su_id() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(backups.join("survival-copia")).unwrap();
        std::fs::write(backups.join("survival-copia/b.zip"), "zip").unwrap();

        let t = core.delete_instance("survival-copia").await.unwrap();
        assert_eq!(t.instance.id, "survival-copia");
        // What is read from the trash already carries the folder id.
        let en_papelera = core.list_trash().await.unwrap();
        assert_eq!(en_papelera[0].instance.id, "survival-copia");

        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "survival-copia");
        assert!(instances.join("survival-copia/instance.json").is_file());
        assert!(backups.join("survival-copia/b.zip").is_file());
        assert!(!backups.join("survival").exists());
        comprobar_ids(&core).await;
    }

    /// A failure when moving the backups leaves everything in the trash, with no half restore.
    #[cfg(unix)]
    #[tokio::test]
    async fn restauracion_que_falla_no_deja_nada_a_medias() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let make = |name: &str| NewInstance {
            name: name.into(),
            game: fabric(),
        };
        let a = core.create_instance(make("Mundo")).await.unwrap();
        let backups = core.paths().backups_dir();
        std::fs::create_dir_all(backups.join(&a.id)).unwrap();
        std::fs::write(backups.join(&a.id).join("b.zip"), "zip").unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        // The original id is taken: on restore it becomes `mundo-2` and the backups have to be
        // moved.
        core.create_instance(make("Mundo")).await.unwrap();
        std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o555)).unwrap();
        let r = core.restore_instance(&t.trash_id).await;
        std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o755)).unwrap();
        if r.is_ok() {
            return; // As root, permissions do not stop the rename.
        }
        // It is still in the trash and there is no `mundo-2` folder.
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
        assert_eq!(carpetas(&core), ["mundo"]);
        comprobar_ids(&core).await;
        // And with the permissions back it is restored whole.
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "mundo-2");
        assert!(backups.join("mundo-2/b.zip").is_file());
        assert!(core.list_trash().await.unwrap().is_empty());
        comprobar_ids(&core).await;
    }

    /// On case-sensitive disks, `survival` and `SURVIVAL` copied by hand are two instances:
    /// each one is its own id and listing (with a warning), searching, backing up and deleting
    /// act on its own.
    #[tokio::test]
    async fn carpetas_con_otras_mayusculas_son_otras_instancias() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Survival".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let instances = core.paths().instances_dir();
        if instances.join("SURVIVAL").exists() {
            return; // Disk that does not distinguish case (Windows, macOS): the two do not fit.
        }
        copiar_carpeta(&instances.join(&a.id), &instances.join("SURVIVAL"));

        assert_eq!(core.get_instance("SURVIVAL").await.unwrap().id, "SURVIVAL");
        assert_eq!(core.get_instance("survival").await.unwrap().id, "survival");
        assert_eq!(core.find_instance("SURVIVAL").await.unwrap().id, "SURVIVAL");
        assert_eq!(core.find_instance("survival").await.unwrap().id, "survival");
        comprobar_ids(&core).await;
        assert_eq!(
            case_conflicts(&core.list_instances().await.unwrap()),
            [["SURVIVAL", "survival"]]
        );

        // The backup of one does not land in the folder of the other.
        core.create_backup("SURVIVAL", Default::default())
            .await
            .unwrap();
        let backups = core.paths().backups_dir();
        assert!(backups.join("SURVIVAL").is_dir());
        assert!(!backups.join("survival").exists());
        assert_eq!(core.list_backups("SURVIVAL").await.unwrap().len(), 1);
        assert!(core.list_backups("survival").await.unwrap().is_empty());

        // Deleting one leaves the other, with its backups.
        let t = core.delete_instance("SURVIVAL").await.unwrap();
        assert_eq!(t.instance.id, "SURVIVAL");
        assert_eq!(carpetas(&core), ["survival"]);
        comprobar_ids(&core).await;
        // Recovering does not leave two ids that differ only in case again: it takes another.
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "SURVIVAL-2");
        assert!(backups.join("SURVIVAL-2").is_dir());
        assert_eq!(carpetas(&core), ["SURVIVAL-2", "survival"]);
    }

    /// On disks that do not distinguish case (Windows, macOS) `update_instance("SURVIVAL")`
    /// opens the folder `survival`: what is saved and what is returned carry the folder id. On
    /// Linux `SURVIVAL` does not exist and the body does not run: that limitation belongs to the
    /// test, not to the fix. The same line (`instance.id = id_carpeta`) does run on any system
    /// with `actualizar_ignora_el_id_que_pone_el_cierre`.
    #[tokio::test]
    async fn actualizar_con_otras_mayusculas_conserva_el_id_de_la_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        if !instances.join("SURVIVAL").exists() {
            return; // Case-sensitive disk: `SURVIVAL` is not that folder.
        }
        let u = core
            .update_instance("SURVIVAL", |i| i.name = "Otro".into())
            .await
            .unwrap();
        assert_eq!(u.id, "survival");
        let p = core.record_play_session("SURVIVAL", 5).await.unwrap();
        assert_eq!(p.id, "survival");
        assert_eq!(p.playtime_seconds, 5);
        assert_eq!(carpetas(&core), ["survival"]);
        assert_eq!(core.get_instance("survival").await.unwrap().name, "Otro");
        comprobar_ids(&core).await;
    }

    /// The `update_instance` closure cannot change the id: it is saved in the folder it was
    /// opened through and no new folder appears. It runs on all systems.
    #[tokio::test]
    async fn actualizar_ignora_el_id_que_pone_el_cierre() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let u = core
            .update_instance("survival", |i| {
                i.id = "otro".into();
                i.name = "Otro".into();
            })
            .await
            .unwrap();
        assert_eq!(u.id, "survival");
        assert_eq!(carpetas(&core), ["survival"]);
        let g = core.get_instance("survival").await.unwrap();
        assert_eq!((g.id.as_str(), g.name.as_str()), ("survival", "Otro"));
        assert!(core.get_instance("otro").await.is_err());
        comprobar_ids(&core).await;
    }

    /// Updating a hand-made copy (its JSON carries the original's id) only touches its folder:
    /// the original stays the same and, since it is saved with the folder id, the copy's JSON
    /// stops carrying the foreign one.
    #[tokio::test]
    async fn actualizar_una_copia_a_mano_solo_toca_su_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));
        let u = core
            .update_instance("survival-copia", |i| i.name = "Copia".into())
            .await
            .unwrap();
        assert_eq!(
            (u.id.as_str(), u.name.as_str()),
            ("survival-copia", "Copia")
        );
        assert_eq!(
            core.get_instance("survival").await.unwrap().name,
            "Survival"
        );
        let json = std::fs::read_to_string(instances.join("survival-copia/instance.json")).unwrap();
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["id"], "survival-copia");
        comprobar_ids(&core).await;
    }

    /// A link to an instance folder counts as another instance, with the id of its name, over
    /// the same data: no id is repeated and each one is opened by its own.
    #[cfg(unix)]
    #[tokio::test]
    async fn un_enlace_a_una_carpeta_es_otra_instancia_con_su_id() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        std::os::unix::fs::symlink("survival", instances.join("alias")).unwrap();
        let mut ids: Vec<String> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["alias", "survival"]);
        assert_eq!(core.get_instance("alias").await.unwrap().id, "alias");
        assert_eq!(core.get_instance("survival").await.unwrap().id, "survival");
        comprobar_ids(&core).await;
    }

    /// An instance that is a link (relative or absolute) is not deleted: in the trash it could
    /// not be recovered. Clear error and nothing changes: neither the link, nor the trash, nor
    /// the JSON nor the original's folder.
    #[cfg(unix)]
    #[tokio::test]
    async fn borrar_un_enlace_se_rechaza_y_no_cambia_nada() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        let json = instances.join("survival/instance.json");
        let antes = std::fs::read_to_string(&json).unwrap();
        let absoluto = instances.join("survival");
        std::os::unix::fs::symlink("survival", instances.join("relativo")).unwrap();
        std::os::unix::fs::symlink(&absoluto, instances.join("absoluto")).unwrap();
        for alias in ["relativo", "absoluto"] {
            let e = core.delete_instance(alias).await.unwrap_err();
            assert_eq!(e.kind(), "invalid_input", "{e}");
            assert!(e.to_string().contains("symbolic link"), "{e}");
            assert!(std::fs::symlink_metadata(instances.join(alias)).is_ok());
        }
        assert_eq!(std::fs::read_to_string(&json).unwrap(), antes);
        assert!(core.list_trash().await.unwrap().is_empty());
        assert_eq!(
            std::fs::read_dir(core.paths().trash_dir()).map_or(0, |d| d.count()),
            0
        );
        assert_eq!(core.get_instance("survival").await.unwrap().id, "survival");
        // A normal folder is deleted as always.
        core.delete_instance("survival").await.unwrap();
        assert_eq!(core.list_trash().await.unwrap().len(), 1);
    }

    /// Updating through a link changes the data (it is the same) but does not write the link's
    /// id into the original's JSON: it stays with `"id": "survival"`.
    #[cfg(unix)]
    #[tokio::test]
    async fn actualizar_por_un_enlace_no_cambia_el_id_de_la_original() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        std::os::unix::fs::symlink("survival", instances.join("alias")).unwrap();
        let r = core
            .update_instance("alias", |i| i.name = "Otro nombre".into())
            .await
            .unwrap();
        assert_eq!(r.id, "alias");
        let json: serde_json::Value = serde_json::from_slice(
            &std::fs::read(instances.join("survival/instance.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(json["id"], "survival");
        assert_eq!(json["name"], "Otro nombre");
        comprobar_ids(&core).await;
    }

    /// If it cannot be deleted (read-only folder: its JSON can be neither written nor moved),
    /// everything stays where it was: nothing in the trash, no half folder.
    #[cfg(unix)]
    #[tokio::test]
    async fn borrar_una_carpeta_de_solo_lectura_no_deja_nada_a_medias() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));
        let copia = instances.join("survival-copia");
        std::fs::set_permissions(&copia, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(copia.join("sonda"), "x").is_ok() {
            std::fs::set_permissions(&copia, std::fs::Permissions::from_mode(0o755)).unwrap();
            return; // As root, permissions do not stop the write.
        }
        let r = core.delete_instance("survival-copia").await;
        std::fs::set_permissions(&copia, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.is_err(), "borró una carpeta que no se podía tocar");
        assert!(core.list_trash().await.unwrap().is_empty());
        assert_eq!(carpetas(&core), ["survival", "survival-copia"]);
        comprobar_ids(&core).await;
        // With the permissions back it is deleted and restored with its id.
        let t = core.delete_instance("survival-copia").await.unwrap();
        let r = core.restore_instance(&t.trash_id).await.unwrap();
        assert_eq!(r.id, "survival-copia");
    }

    /// A normal delete does not touch `instance.json`: in the trash it stays byte by byte as it
    /// was, with the fields that this version does not know (from a newer version).
    #[tokio::test]
    async fn borrar_deja_el_json_de_la_papelera_intacto() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let json = core
            .paths()
            .instances_dir()
            .join(&a.id)
            .join("instance.json");
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        v["campo_futuro"] = serde_json::json!({ "x": [1, 2] });
        // Own format (no indentation or final newline) to notice any rewrite.
        let original = serde_json::to_vec(&v).unwrap();
        std::fs::write(&json, &original).unwrap();

        let t = core.delete_instance(&a.id).await.unwrap();
        let en_papelera = core
            .paths()
            .trash_dir()
            .join(&t.trash_id)
            .join("instance.json");
        assert_eq!(std::fs::read(en_papelera).unwrap(), original);
    }

    /// In a hand-made copy only the `id` of the trash JSON changes: the rest, unknown fields
    /// included, is kept.
    #[tokio::test]
    async fn borrar_una_copia_solo_corrige_el_id_del_json() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        copiar_carpeta(&instances.join(&a.id), &instances.join("survival-copia"));
        let json = instances.join("survival-copia/instance.json");
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        v["campo_futuro"] = serde_json::json!("sigue");
        std::fs::write(&json, serde_json::to_vec(&v).unwrap()).unwrap();

        let t = core.delete_instance("survival-copia").await.unwrap();
        let en_papelera = core
            .paths()
            .trash_dir()
            .join(&t.trash_id)
            .join("instance.json");
        let guardado: serde_json::Value =
            serde_json::from_slice(&std::fs::read(en_papelera).unwrap()).unwrap();
        v["id"] = "survival-copia".into();
        assert_eq!(guardado, v);
    }

    /// With the same deletion second, the trash always comes out in the same order (by
    /// `trash_id`), not in that of `read_dir`.
    #[tokio::test]
    async fn papelera_con_la_misma_fecha_sale_ordenada() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Mundo").await;
        let json = std::fs::read(
            core.paths()
                .instances_dir()
                .join(&a.id)
                .join("instance.json"),
        )
        .unwrap();
        let trash = core.paths().trash_dir();
        for nombre in ["c__100", "a__100", "b__100", "z__200"] {
            std::fs::create_dir_all(trash.join(nombre)).unwrap();
            std::fs::write(trash.join(nombre).join("instance.json"), &json).unwrap();
        }
        let ids: Vec<_> = core
            .list_trash()
            .await
            .unwrap()
            .into_iter()
            .map(|t| t.trash_id)
            .collect();
        assert_eq!(ids, ["z__200", "a__100", "b__100", "c__100"]);
    }

    /// A folder with a non-UTF-8 name cannot be an id: it is not listed.
    #[cfg(unix)]
    #[tokio::test]
    async fn carpeta_con_nombre_no_utf8_no_se_lista() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Normal".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let instances = core.paths().instances_dir();
        let rara = instances.join(std::ffi::OsStr::from_bytes(b"rara-\xff"));
        if std::fs::create_dir(&rara).is_err() {
            return; // The file system does not allow names that are not UTF-8.
        }
        std::fs::copy(
            instances.join(&a.id).join("instance.json"),
            rara.join("instance.json"),
        )
        .unwrap();
        let ids: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, ["normal"]);
    }

    /// The trash lists only what it can give back: a folder with a non-UTF-8 name (which
    /// `to_string_lossy` turned into another id) or one that is not a valid segment is left out,
    /// and each entry listed restores.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_trash_lists_only_folders_it_can_restore() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core
            .create_instance(NewInstance {
                name: "Normal".into(),
                game: fabric(),
            })
            .await
            .unwrap();
        let t = core.delete_instance(&a.id).await.unwrap();
        let trash = core.paths().trash_dir();
        let rara = trash.join(std::ffi::OsStr::from_bytes(b"rara-\xff__100"));
        if std::fs::create_dir(&rara).is_err() {
            return; // The file system does not allow names that are not UTF-8.
        }
        std::fs::copy(
            trash.join(&t.trash_id).join("instance.json"),
            rara.join("instance.json"),
        )
        .unwrap();

        let listed: Vec<_> = core
            .list_trash()
            .await
            .unwrap()
            .into_iter()
            .map(|t| t.trash_id)
            .collect();
        assert_eq!(listed, std::slice::from_ref(&t.trash_id));
        for id in listed {
            core.restore_instance(&id).await.unwrap();
        }
    }

    /// A hand-made folder with `\` in the name is not a usable id: it is not listed.
    #[cfg(unix)]
    #[tokio::test]
    async fn carpeta_con_barra_invertida_no_se_lista() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = instancia(&core, "Normal", None).await;
        let instances = core.paths().instances_dir();
        let rara = instances.join("a\\b");
        std::fs::create_dir(&rara).unwrap();
        std::fs::copy(
            instances.join(&a.id).join("instance.json"),
            rara.join("instance.json"),
        )
        .unwrap();
        let ids: Vec<_> = core
            .list_instances()
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, ["normal"]);
        assert!(core.get_instance("a\\b").await.is_err());
    }

    #[derive(Debug, Clone)]
    enum Op {
        Crear(String),
        /// Copies the n-th folder to a free name; with `true`, in uppercase.
        CopiarCarpeta(usize, bool),
        Borrar(usize),
        Restaurar(usize),
    }

    fn op() -> impl proptest::strategy::Strategy<Value = Op> {
        use proptest::prelude::*;
        prop_oneof![
            3 => crate::proptest_util::weird_string().prop_map(Op::Crear),
            2 => (any::<usize>(), any::<bool>()).prop_map(|(n, m)| Op::CopiarCarpeta(n, m)),
            2 => any::<usize>().prop_map(Op::Borrar),
            2 => any::<usize>().prop_map(Op::Restaurar),
        ]
    }

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(24))]

        /// With any sequence of create, copy the folder by hand, delete and restore, the id of each
        /// instance is the name of its folder and is not repeated.
        #[test]
        fn ids_siguen_a_las_carpetas(ops in proptest::collection::vec(op(), 1..10)) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let instances = core.paths().instances_dir();
                let mut copias = 0;
                for op in ops {
                    match op {
                        Op::Crear(nombre) => {
                            if let Ok(i) = core.create_instance(NewInstance { name: nombre, game: fabric() }).await {
                                assert_eq!(i.id, i.id.to_lowercase());
                            }
                        }
                        Op::CopiarCarpeta(n, mayusculas) => {
                            let todas = carpetas(&core);
                            if todas.is_empty() { continue; }
                            let origen = &todas[n % todas.len()];
                            // Free destination: copying onto an existing folder would merge them.
                            // On disks that do not distinguish case the uppercase version is the
                            // folder itself and is skipped.
                            let destino = if mayusculas {
                                origen.to_uppercase()
                            } else {
                                copias += 1;
                                while instances.join(format!("copia-{copias}")).exists() { copias += 1; }
                                format!("copia-{copias}")
                            };
                            if instances.join(&destino).exists() { continue; }
                            copiar_carpeta(&instances.join(origen), &instances.join(destino));
                        }
                        Op::Borrar(n) => {
                            let todas = core.list_instances().await.unwrap();
                            if todas.is_empty() { continue; }
                            let id = todas[n % todas.len()].id.clone();
                            let antes = carpetas(&core);
                            core.delete_instance(&id).await.unwrap();
                            // Only the folder of that id disappears.
                            let esperadas: Vec<_> = antes.into_iter().filter(|c| *c != id).collect();
                            assert_eq!(carpetas(&core), esperadas);
                        }
                        Op::Restaurar(n) => {
                            let papelera = core.list_trash().await.unwrap();
                            if papelera.is_empty() { continue; }
                            let t = &papelera[n % papelera.len()];
                            let i = core.restore_instance(&t.trash_id).await.unwrap();
                            assert!(carpetas(&core).contains(&i.id));
                        }
                    }
                    comprobar_ids(&core).await;
                }
            });
        }

        /// Every id that `list_instances` returns opens with `get_instance`, even if there are
        /// hand-made folders with odd names, and the valid instance stays in the list.
        #[cfg(unix)]
        #[test]
        fn ids_listados_se_abren(
            nombres in proptest::collection::vec(
                proptest::prop_oneof![
                    3 => "[ab. \\\\-]{1,6}",
                    1 => r"a\\b|\\|\.\.\.| |con|nul|a\.|\.a|a b\\c",
                ],
                1..8,
            )
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                let valida = instancia(&core, "Valida", None).await;
                let instances = core.paths().instances_dir();
                let json = instances.join(&valida.id).join("instance.json");
                for nombre in nombres {
                    let carpeta = instances.join(&nombre);
                    // "." and ".." cannot be created; those that already exist are skipped.
                    if std::fs::create_dir(&carpeta).is_err() { continue; }
                    std::fs::copy(&json, carpeta.join("instance.json")).unwrap();
                }
                let listadas = core.list_instances().await.unwrap();
                proptest::prop_assert!(listadas.iter().any(|i| i.id == valida.id));
                for i in &listadas {
                    proptest::prop_assert!(
                        core.get_instance(&i.id).await.is_ok(),
                        "id listado que no abre: {:?}", i.id
                    );
                }
                Ok(())
            })?;
        }

        /// `slugify` always gives a valid, stable and short id.
        #[test]
        fn slugify_da_ids_validos(nombre in crate::proptest_util::weird_string()) {
            let s = slugify(&nombre);
            proptest::prop_assert!(single_segment(&s).is_ok());
            proptest::prop_assert_eq!(slugify(&s), s.clone());
            proptest::prop_assert!(s.len() <= 48);
            proptest::prop_assert!(s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
            proptest::prop_assert!(!s.starts_with('-') && !s.ends_with('-'));
        }

        /// The id is never a Windows device name (`CON`, `AUX`, `COM1`…), however it is written:
        /// with uppercase, accents or separators around it.
        #[test]
        fn slugify_no_da_nombres_reservados_de_windows(nombre in nombre_reservado()) {
            let s = slugify(&nombre);
            proptest::prop_assert!(!RESERVADOS_WINDOWS.contains(&s.as_str()), "{nombre:?} dio {s:?}");
            proptest::prop_assert_eq!(slugify(&s), s.clone());
            proptest::prop_assert!(s.len() <= 48);
            proptest::prop_assert!(single_segment(&s).is_ok());
        }
    }

    /// Hand-written list, separate from the one in the code.
    const RESERVADOS_WINDOWS: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];

    /// A Windows reserved name with uppercase, accents and separators around it, or any name.
    fn nombre_reservado() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        let base = prop::sample::select(vec![
            "con", "prn", "aux", "nul", "com1", "com5", "com9", "lpt1", "lpt9", "cóm1", "Cón",
            "ÁUX", "nüL", "LPT1", "Con", "NUL", "com0", "com10", "lpt0", "consola", "auxiliar",
        ]);
        let borde = prop::sample::select(vec!["", " ", "-", "  ", "--", "_", "!", ".", " - "]);
        (base, borde.clone(), borde, any::<bool>()).prop_map(|(b, a, d, mayus)| {
            let b = if mayus {
                b.to_uppercase()
            } else {
                b.to_owned()
            };
            format!("{a}{b}{d}")
        })
    }

    /// A suffix at the `u32` limit does not overflow (before: panic in debug, wrap to 0 in
    /// release).
    #[tokio::test]
    async fn reservar_con_sufijo_en_el_tope_de_u32_no_desborda() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let previsto = "pack-4294967295";
        std::fs::create_dir_all(core.instance_dir(previsto).unwrap()).unwrap();
        // Planned as `pack-N` of the base `pack`.
        assert_eq!(importar(&core, previsto, "pack").await, "pack-2");
        // Planned as a whole base.
        assert_eq!(
            importar(&core, previsto, previsto).await,
            "pack-4294967295-2"
        );
    }

    /// Properties of id resolution, trash and purge (B027, B059, B090-B092).
    mod props {
        use std::collections::{BTreeMap, BTreeSet};

        use proptest::prelude::*;

        use super::*;
        use crate::proptest_util::config;

        fn run<F: std::future::Future>(f: F) -> F::Output {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(f)
        }

        /// Names that collide when turned into an id: case, signs and numbers. Three that are the
        /// same name often come out (`mismo`, `MISMO`, `Mismo`).
        fn nombre() -> impl Strategy<Value = String> {
            let variado = (
                prop::sample::select(vec!["mismo", "mi pack", "otro", "ñandú", "mi"]),
                0usize..6,
            )
                .prop_map(|(base, forma)| match forma {
                    0 => base.to_owned(),
                    1 => base.to_uppercase(),
                    2 => base.replace(' ', "-"),
                    3 => format!("{base} 2"),
                    4 => format!("{base}!"),
                    _ => {
                        let mut c = base.chars();
                        let primera = c.next().unwrap();
                        format!("{}{}", primera.to_uppercase(), c.as_str())
                    }
                });
            let triple =
                prop::sample::select(vec!["mismo", "MISMO", "Mismo"]).prop_map(String::from);
            prop_oneof![3 => variado, 2 => triple]
        }

        /// New names to rename to: some are exactly the beginning of another instance's id (`mi`
        /// against `mi-pack`), so that the name and the prefix collide.
        fn renombres() -> impl Strategy<Value = Vec<(usize, &'static str)>> {
            prop::collection::vec(
                (
                    0usize..8,
                    prop::sample::select(vec!["mi", "mis", "ot", "mi-pa", "nan", "Otro", "pack"]),
                ),
                0..3,
            )
        }

        /// Alternates case according to the mask (repeated if it is short).
        fn con_mascara(s: &str, mascara: &[bool]) -> String {
            s.chars()
                .enumerate()
                .map(|(i, c)| {
                    if mascara[i % mascara.len()] {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                })
                .collect()
        }

        async fn crear_todas(core: &Core, nombres: &[String]) -> Vec<(String, String)> {
            let mut out = Vec::new();
            for n in nombres {
                let i = nueva(core, n).await;
                out.push((i.id, i.name));
            }
            out
        }

        #[derive(Debug, PartialEq)]
        enum Salida {
            Una(String),
            Ambigua(BTreeSet<String>),
            Nada,
        }

        fn observada(r: Result<Instance>) -> Salida {
            match r {
                Ok(i) => Salida::Una(i.id),
                Err(Error::AmbiguousInstance { candidates, .. }) => {
                    Salida::Ambigua(candidates.into_iter().collect())
                }
                Err(Error::InstanceNotFound(_)) => Salida::Nada,
                Err(e) => panic!("error inesperado: {e:?}"),
            }
        }

        fn por_nombre(todas: &[(String, String)], q: &str) -> Vec<String> {
            todas
                .iter()
                .filter(|(_, n)| n.eq_ignore_ascii_case(q))
                .map(|(id, _)| id.clone())
                .collect()
        }

        fn de_lista(mut c: Vec<String>) -> Salida {
            match c.len() {
                0 => Salida::Nada,
                1 => Salida::Una(c.remove(0)),
                _ => Salida::Ambigua(c.into_iter().collect()),
            }
        }

        /// What `find_instance` must return: the exact id wins; otherwise the name
        /// (case-insensitive); if no name fits, the id prefix.
        fn esperada(todas: &[(String, String)], q: &str) -> Salida {
            if todas.iter().any(|(id, _)| id == q) {
                return Salida::Una(q.to_owned());
            }
            let nombres = por_nombre(todas, q);
            if !nombres.is_empty() {
                return de_lista(nombres);
            }
            de_lista(
                todas
                    .iter()
                    .filter(|(id, _)| id.starts_with(q))
                    .map(|(id, _)| id.clone())
                    .collect(),
            )
        }

        #[derive(Debug, Clone)]
        enum Consulta {
            Id(usize),
            Nombre(usize, Vec<bool>),
            Prefijo(usize, usize),
            /// A piece from the middle of the id (it does not start at the beginning).
            Medio(usize, usize, usize),
            Texto(&'static str),
        }

        fn consulta() -> impl Strategy<Value = Consulta> {
            prop_oneof![
                (0usize..8).prop_map(Consulta::Id),
                ((0usize..8), prop::collection::vec(any::<bool>(), 1..8))
                    .prop_map(|(i, m)| Consulta::Nombre(i, m)),
                ((0usize..8), 1usize..8).prop_map(|(i, n)| Consulta::Prefijo(i, n)),
                ((0usize..8), 1usize..6, 1usize..5).prop_map(|(i, a, n)| Consulta::Medio(i, a, n)),
                prop::sample::select(vec![
                    "nada", "zzz", "mi", "m", "mismo", "Mismo", "MISMO", "otro", "../x", "a/b",
                    "mi pack", "Mi-Pack", "pack", "ro-2", "ismo", "mis", "ot", "mi-pa", "nan",
                    "Otro",
                ])
                .prop_map(Consulta::Texto),
            ]
        }

        fn texto(c: &Consulta, todas: &[(String, String)]) -> String {
            let elige = |i: &usize| (!todas.is_empty()).then(|| &todas[i % todas.len()]);
            match c {
                Consulta::Id(i) => elige(i).map_or("nada".into(), |(id, _)| id.clone()),
                Consulta::Nombre(i, m) => {
                    elige(i).map_or("nada".into(), |(_, n)| con_mascara(n, m))
                }
                Consulta::Prefijo(i, n) => {
                    elige(i).map_or("nada".into(), |(id, _)| id.chars().take(*n).collect())
                }
                Consulta::Medio(i, a, n) => elige(i).map_or("nada".into(), |(id, _)| {
                    let trozo: String = id.chars().skip(*a).take(*n).collect();
                    if trozo.is_empty() {
                        "nada".into()
                    } else {
                        trozo
                    }
                }),
                Consulta::Texto(t) => (*t).to_owned(),
            }
        }

        #[derive(Debug, Clone)]
        enum ConsultaVacia {
            Texto(&'static str),
            Id(usize),
            /// The first `n` characters of the id (`n = 0` is the empty query).
            Prefijo(usize, usize),
            OtraCaja(usize),
            Cualquiera(String),
        }

        fn consulta_vacia_o_parecida() -> impl Strategy<Value = ConsultaVacia> {
            prop_oneof![
                prop::sample::select(vec!["", " ", "  ", "\t", " \n ", "\u{a0}"])
                    .prop_map(ConsultaVacia::Texto),
                (0usize..6).prop_map(ConsultaVacia::Id),
                ((0usize..6), 0usize..8).prop_map(|(i, n)| ConsultaVacia::Prefijo(i, n)),
                (0usize..6).prop_map(ConsultaVacia::OtraCaja),
                "\\PC{0,12}".prop_map(ConsultaVacia::Cualquiera),
            ]
        }

        fn texto_vacio(c: &ConsultaVacia, todas: &[(String, String)]) -> String {
            let elige = |i: &usize| (!todas.is_empty()).then(|| &todas[i % todas.len()]);
            match c {
                ConsultaVacia::Texto(t) => (*t).to_owned(),
                ConsultaVacia::Id(i) => elige(i).map_or(String::new(), |(id, _)| id.clone()),
                ConsultaVacia::Prefijo(i, n) => {
                    elige(i).map_or(String::new(), |(id, _)| id.chars().take(*n).collect())
                }
                ConsultaVacia::OtraCaja(i) => {
                    elige(i).map_or(String::new(), |(_, n)| n.to_uppercase())
                }
                ConsultaVacia::Cualquiera(t) => t.clone(),
            }
        }

        proptest! {
            #![proptest_config(config(48))]

            /// B027: with any mix of repeated names (and renamed instances), `find_instance` never
            /// says "does not exist" if something fits, and if more than one fits it lists all of
            /// them. The name wins over the id prefix.
            #[test]
            fn resolver_instancias_ambiguas(
                nombres in prop::collection::vec(nombre(), 0..8),
                renombrar in renombres(),
                q in consulta(),
            ) {
                let (todas, q, real) = run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let mut todas = crear_todas(&core, &nombres).await;
                    if !todas.is_empty() {
                        for (k, nuevo) in &renombrar {
                            let k = k % todas.len();
                            core.update_instance(&todas[k].0, |i| i.name = (*nuevo).to_owned())
                                .await
                                .unwrap();
                            todas[k].1 = (*nuevo).to_owned();
                        }
                    }
                    let q = texto(&q, &todas);
                    let real = observada(core.find_instance(&q).await);
                    (todas, q, real)
                });
                prop_assert_eq!(real, esperada(&todas, &q), "consulta {:?} entre {:?}", q, todas);
            }

            /// An empty or whitespace-only query never resolves anything (every id starts with "").
            /// When it resolves, it is by exact id, by case-insensitive name or by a non-empty
            /// prefix that fits only one.
            #[test]
            fn consulta_vacia_no_resuelve_nada(
                nombres in prop::collection::vec(nombre(), 0..5),
                q in consulta_vacia_o_parecida(),
            ) {
                let (todas, q, real) = run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let todas = crear_todas(&core, &nombres).await;
                    let q = texto_vacio(&q, &todas);
                    let real = core.find_instance(&q).await;
                    (todas, q, real)
                });
                if q.trim().is_empty() {
                    prop_assert!(
                        matches!(real, Err(Error::InstanceNotFound(_))),
                        "consulta {:?} entre {:?}: {:?}", q, todas, real
                    );
                } else if let Ok(x) = real {
                    let prefijos = todas.iter().filter(|(id, _)| id.starts_with(&q)).count();
                    prop_assert!(
                        q == x.id
                            || x.name.eq_ignore_ascii_case(&q)
                            || (x.id.starts_with(&q) && prefijos == 1),
                        "consulta {:?} resolvió {:?} entre {:?}", q, x.id, todas
                    );
                }
            }

            /// B059: on a disk that does not distinguish case, `Mismo` opens the folder of `mismo`,
            /// but an id only counts if it matches as is. On Windows and macOS it is the real disk.
            /// On Linux there is no alias: a link `instances/Mismo -> mismo` is another folder, and
            /// therefore another instance with that id (the id is the folder name).
            #[test]
            fn id_con_otras_mayusculas_no_es_el_id(
                nombres in prop::collection::vec(nombre(), 1..6),
                k in 0usize..6,
                mascara in prop::collection::vec(any::<bool>(), 1..8),
            ) {
                let (todas, q, real) = run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let mut todas = crear_todas(&core, &nombres).await;
                    let (id_x, nombre_x) = todas[k % todas.len()].clone();
                    // Capital in the first letter: it is never an id (always lowercase).
                    let mut q = con_mascara(&id_x, &mascara);
                    let primera = q.find(|c: char| c.is_ascii_alphabetic()).unwrap();
                    q[primera..=primera].make_ascii_uppercase();
                    // If only X's name fits, opening its folder gives the same: it proves nothing.
                    if por_nombre(&todas, &q) != [id_x.clone()] {
                        #[cfg(unix)]
                        if std::os::unix::fs::symlink(&id_x, core.paths().instances_dir().join(&q)).is_ok() {
                            todas.push((q.clone(), nombre_x));
                        }
                    }
                    let real = observada(core.find_instance(&q).await);
                    (todas, q, real)
                });
                prop_assert_eq!(real, esperada(&todas, &q), "consulta {:?} entre {:?}", q, todas);
            }

            /// B090: deleting and recreating the same id many times (with trash names already
            /// taken) never fails, overwrites nothing and each entry keeps its data.
            #[test]
            fn borrar_el_mismo_id_varias_veces(
                ciclos in 1usize..7,
                ocupadas in prop::collection::btree_set((1u32..4, 0i64..4), 0..8),
                nombre in prop::sample::select(vec!["Doble", "Pack raro 2"]),
                cual in 0usize..7,
            ) {
                run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let trash = core.paths().trash_dir();
                    let id = slugify(nombre);
                    // Names that `delete_instance` might want to use in the next few seconds.
                    let ahora = now_secs();
                    let mut ocupadas_ids = BTreeSet::new();
                    for (n, s) in &ocupadas {
                        let base = if *n == 1 { id.clone() } else { format!("{id}-{n}") };
                        let d = format!("{base}__{}", ahora + s);
                        std::fs::create_dir_all(trash.join(&d)).unwrap();
                        std::fs::write(trash.join(&d).join("ocupada"), "x").unwrap();
                        ocupadas_ids.insert(d);
                    }
                    let mut por_marca = BTreeMap::new();
                    for c in 0..ciclos {
                        let i = nueva(&core, nombre).await;
                        prop_assert_eq!(&i.id, &id);
                        let marca = format!("ciclo-{c}");
                        std::fs::write(core.instance_game_dir(&id).unwrap().join("marca"), &marca).unwrap();
                        let t = core
                            .delete_instance(&id)
                            .await
                            .map_err(|e| TestCaseError::fail(format!("borrar falló: {e}")))?;
                        prop_assert!(!ocupadas_ids.contains(&t.trash_id), "pisó {}", t.trash_id);
                        prop_assert_eq!(trash_deleted_at(&t.trash_id), Some(t.deleted_at));
                        prop_assert!(por_marca.insert(t.trash_id.clone(), marca).is_none(), "id repetido");
                    }
                    for (t, marca) in &por_marca {
                        let dato = std::fs::read_to_string(trash.join(t).join("game/marca")).unwrap();
                        prop_assert_eq!(&dato, marca);
                    }
                    for d in &ocupadas_ids {
                        prop_assert!(trash.join(d).join("ocupada").exists(), "se perdió {}", d);
                    }
                    let listadas = core.list_trash().await.unwrap();
                    prop_assert_eq!(listadas.len(), ciclos);
                    // Recovering any one returns the real id (the original is free).
                    let (t, marca) = por_marca.iter().nth(cual % ciclos).unwrap();
                    let r = core.restore_instance(t).await.unwrap();
                    prop_assert_eq!(&r.id, &id);
                    let dato = std::fs::read_to_string(core.instance_game_dir(&id).unwrap().join("marca")).unwrap();
                    prop_assert_eq!(&dato, marca);
                    Ok::<(), TestCaseError>(())
                })?;
            }
        }

        #[derive(Debug, Clone)]
        enum Forma {
            /// `<id>__<epoch>`
            Id,
            /// `<id>-N__<epoch>`
            Numerada(u32),
            /// No date in the name.
            Sin(&'static str),
        }

        #[derive(Debug, Clone, Copy)]
        enum Json {
            Valido,
            Ausente,
            Roto,
            Vacio,
        }

        fn forma() -> impl Strategy<Value = Forma> {
            prop_oneof![
                3 => Just(Forma::Id),
                2 => (2u32..5).prop_map(Forma::Numerada),
                2 => prop::sample::select(vec![
                    "algo-del-usuario", "otra__no-es-fecha", "x__", "x_1_2", "sin-fecha",
                ])
                .prop_map(Forma::Sin),
            ]
        }

        /// Age in seconds: recent, near the 30-day limit (up to 1 day before, with 60 s of slack
        /// for the clock), expired or with a future date (up to 90 days).
        fn edad() -> impl Strategy<Value = i64> {
            const R: i64 = TRASH_RETENTION_SECS;
            prop_oneof![
                2 => 0..R - 86_400,
                3 => R - 86_400..R - 60,
                1 => prop::sample::select(vec![R - 86_400, R - 3_600, R - 60]),
                1 => Just(R),
                2 => R..3 * R,
                2 => -3 * R..0,
            ]
        }

        proptest! {
            #![proptest_config(config(48))]

            /// B091: the purge looks at the name, not at `instance.json`: it deletes exactly the
            /// folders dated 30 days or more (readable or not) and touches nothing else.
            #[test]
            fn purgar_solo_lo_caducado(
                entradas in prop::collection::vec(
                    (forma(), edad(), prop::sample::select(vec![Json::Valido, Json::Ausente, Json::Roto, Json::Vacio]), 0u8..8),
                    0..10,
                ),
            ) {
                run(async {
                    let dir = tempfile::tempdir().unwrap();
                    let core = core(dir.path()).await;
                    let trash = core.paths().trash_dir();
                    std::fs::create_dir_all(&trash).unwrap();
                    let ahora = now_secs();
                    // (path, must it be purged?)
                    let mut modelo = Vec::new();
                    for (i, (forma, edad, json, suelto)) in entradas.iter().enumerate() {
                        let epoch = ahora - edad;
                        let nombre = match forma {
                            Forma::Id => format!("e{i}__{epoch}"),
                            Forma::Numerada(n) => format!("e{i}-{n}__{epoch}"),
                            Forma::Sin(s) => format!("e{i}-{s}"),
                        };
                        let con_fecha = !matches!(forma, Forma::Sin(_));
                        let ruta = trash.join(&nombre);
                        // One in eight is a loose file with that name, not a folder.
                        let es_dir = *suelto != 0;
                        if es_dir {
                            std::fs::create_dir_all(ruta.join("game")).unwrap();
                            std::fs::write(ruta.join("game/mundo.dat"), "datos").unwrap();
                            let contenido = match json {
                                Json::Valido => Some(serde_json::to_string(&instancia(&format!("e{i}"), "E")).unwrap()),
                                Json::Roto => Some("{ no es json".to_owned()),
                                Json::Vacio => Some(String::new()),
                                Json::Ausente => None,
                            };
                            if let Some(c) = contenido {
                                std::fs::write(ruta.join("instance.json"), c).unwrap();
                            }
                        } else {
                            std::fs::write(&ruta, "suelto").unwrap();
                        }
                        let caduca = es_dir && con_fecha && *edad >= TRASH_RETENTION_SECS;
                        modelo.push((ruta, es_dir, caduca));
                    }
                    let esperadas = modelo.iter().filter(|m| m.2).count();
                    prop_assert_eq!(core.purge_expired_trash().await.unwrap(), esperadas);
                    for (ruta, es_dir, caduca) in &modelo {
                        prop_assert_eq!(!ruta.exists(), *caduca, "{}", ruta.display());
                        if !caduca {
                            let dato = if *es_dir { ruta.join("game/mundo.dat") } else { ruta.clone() };
                            prop_assert!(dato.exists(), "se tocó {}", ruta.display());
                        }
                    }
                    prop_assert_eq!(core.purge_expired_trash().await.unwrap(), 0);
                    Ok::<(), TestCaseError>(())
                })?;
            }
        }

        fn instancia(id: &str, name: &str) -> Instance {
            Instance {
                schema: INSTANCE_SCHEMA,
                id: id.into(),
                name: name.into(),
                game: fabric(),
                created_at: 0,
                last_played: None,
                playtime_seconds: 0,
                java: JavaSettings::default(),
                window: WindowSettings::default(),
                backups: BackupSettings::default(),
                dev_console: false,
                imported_from: None,
                extra: Default::default(),
            }
        }

        #[cfg(unix)]
        mod sin_permiso {
            use std::os::unix::fs::PermissionsExt;
            use std::path::Path;
            use std::time::Duration;

            use super::*;

            /// Gives the permissions back to the folder on exit, even if the test fails.
            struct Restaura<'a>(&'a Path);
            impl Drop for Restaura<'_> {
                fn drop(&mut self) {
                    let _ =
                        std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
                }
            }

            proptest! {
                #![proptest_config(config(12))]

                /// B092: if `trash/`, `instances/` or `backups/` cannot be looked at, finding a
                /// free name or deleting ends (with an error) instead of trying `-2`, `-3`…
                /// endlessly.
                #[test]
                fn carpeta_sin_permiso_no_cuelga(
                    cual in 0usize..3,
                    modo in prop::sample::select(vec![0o000u32, 0o400, 0o600]),
                    nombre in prop::sample::select(vec!["Bloqueada", "Pack raro 2"]),
                ) {
                    run(async {
                        let dir = tempfile::tempdir().unwrap();
                        let core = core(dir.path()).await;
                        let i = nueva(&core, nombre).await;
                        let paths = core.paths();
                        let tocada = [paths.trash_dir(), paths.instances_dir(), paths.backups_dir()][cual].clone();
                        std::fs::create_dir_all(&tocada).unwrap();
                        let _restaura = Restaura(&tocada);
                        std::fs::set_permissions(&tocada, std::fs::Permissions::from_mode(modo)).unwrap();
                        // As root (or if the system does not enforce it) there is nothing to test.
                        let efecto = std::fs::metadata(tocada.join("x"))
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
                        if !efecto {
                            return Ok(());
                        }
                        let limite = Duration::from_secs(5);
                        let libre = tokio::time::timeout(limite, core.unique_instance_id(nombre)).await;
                        let libre = libre.map_err(|_| TestCaseError::fail("unique_instance_id se colgó"))?;
                        // `trash/` does not take part when looking for an id; the other two do.
                        prop_assert_eq!(libre.is_err(), cual != 0, "{:?}", libre);
                        let borrado = tokio::time::timeout(limite, core.delete_instance(&i.id)).await;
                        let borrado = borrado.map_err(|_| TestCaseError::fail("delete_instance se colgó"))?;
                        // With `backups/` closed it is only left without moving its backups: it may
                        // go well.
                        prop_assert!(cual == 2 || borrado.is_err(), "borró con la carpeta cerrada");
                        if borrado.is_err() {
                            std::fs::set_permissions(&tocada, std::fs::Permissions::from_mode(0o755)).unwrap();
                            prop_assert_eq!(core.get_instance(&i.id).await.unwrap().id, i.id);
                        }
                        Ok::<(), TestCaseError>(())
                    })?;
                }
            }
        }
    }

    /// Marks `instance_id` as a game watched by this process.
    fn partida_en_marcha(core: &Core, instance_id: &str) {
        core.inner.games.try_lock().unwrap().insert(
            1,
            crate::launch::GameInfo {
                game_id: 1,
                instance_id: instance_id.to_owned(),
                pid: None,
                started_at: 0,
            },
        );
    }

    /// On disks that do not distinguish case (Windows, macOS) `delete_instance("SURVIVAL")` with
    /// `survival` running must refuse and leave the folder in place: the check uses the real
    /// folder id, not the one the caller typed. On Linux `SURVIVAL` does not exist and there is
    /// nothing to check.
    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test]
    async fn borrar_con_otras_mayusculas_respeta_la_partida_en_marcha() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        assert_eq!(a.id, "survival");
        let instances = core.paths().instances_dir();
        if !instances.join("SURVIVAL").exists() {
            return; // Case-sensitive disk: `SURVIVAL` is not that folder.
        }
        partida_en_marcha(&core, "survival");

        let err = core.delete_instance("SURVIVAL").await.unwrap_err();
        assert!(matches!(err, Error::InstanceRunning(_)), "{err:?}");
        assert_eq!(carpetas(&core), ["survival"]);
        assert!(core.list_trash().await.unwrap().is_empty());
    }

    /// With other case (Windows, macOS) the delete, once the game has stopped, leaves the real
    /// folder id in the trash and takes its backups with it.
    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test]
    async fn borrar_con_otras_mayusculas_usa_el_id_de_la_carpeta() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        nueva(&core, "Survival").await;
        let instances = core.paths().instances_dir();
        if !instances.join("SURVIVAL").exists() {
            return; // Case-sensitive disk: `SURVIVAL` is not that folder.
        }
        let backups = core.paths().backups_dir().join("survival");
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("b.zip"), b"zip").unwrap();

        let t = core.delete_instance("SURVIVAL").await.unwrap();
        assert_eq!(t.instance.id, "survival");
        assert!(t.trash_id.starts_with("survival"), "{}", t.trash_id);
        assert!(carpetas(&core).is_empty());
        assert!(
            core.paths()
                .trash_dir()
                .join(&t.trash_id)
                .join(TRASH_BACKUPS)
                .join("b.zip")
                .is_file()
        );
    }

    /// On any system: deleting with the exact id still works, the trash carries that id and a
    /// game of another instance does not prevent it, but its own does.
    #[tokio::test]
    async fn borrar_con_el_id_exacto_usa_ese_id_y_respeta_la_partida() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = nueva(&core, "Survival").await;
        let b = nueva(&core, "Otra").await;
        let backups = core.paths().backups_dir().join(&a.id);
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("b.zip"), b"zip").unwrap();

        partida_en_marcha(&core, &b.id);
        let err = core.delete_instance(&b.id).await.unwrap_err();
        assert!(matches!(err, Error::InstanceRunning(_)), "{err:?}");
        assert_eq!(carpetas(&core), ["otra", "survival"]);

        let t = core.delete_instance(&a.id).await.unwrap();
        assert_eq!(t.instance.id, a.id);
        assert!(t.trash_id.starts_with(&a.id), "{}", t.trash_id);
        assert_eq!(carpetas(&core), ["otra"]);
        assert!(
            core.paths()
                .trash_dir()
                .join(&t.trash_id)
                .join(TRASH_BACKUPS)
                .join("b.zip")
                .is_file()
        );
    }

    /// If the game opens while its instance is being copied, the copy is not given as good: its
    /// worlds could be half saved. Not even if the game has already ended.
    #[tokio::test]
    async fn duplicating_fails_if_the_game_opens_meanwhile() {
        for still_open in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let core = core(dir.path()).await;
            let id = nueva(&core, "Survival").await.id;
            let (copied, go_on) =
                crate::sessions::tests::pause_at(&core.instance_dir(&id).unwrap());
            let copying = tokio::spawn({
                let (core, id) = (core.clone(), id.clone());
                async move { core.duplicate_instance(&id, None).await }
            });
            copied.await.unwrap();
            if still_open {
                partida_en_marcha(&core, &id);
            } else {
                let record = crate::sessions::LaunchRecord {
                    started_at: now_secs(),
                    pid: None,
                    running: false,
                    ended_at: Some(now_secs()),
                    stop_requested: false,
                    game: None,
                    ending: None,
                };
                core.write_launch_record(&id, &record).await.unwrap();
            }
            go_on.send(()).unwrap();
            let copy = copying.await.unwrap().map(|i| i.id);
            assert!(
                matches!(copy, Err(Error::InstanceRunning(_))),
                "still_open={still_open}: {copy:?}"
            );
            // Nothing is left of the copy.
            let left = std::fs::read_dir(core.paths().instances_dir()).unwrap();
            assert_eq!(left.count(), 1);
        }
    }

    /// The worlds of an instance are not copied while another one plays them, by a link: neither if
    /// its game was open before nor if it opens meanwhile, even if it has already ended. The one
    /// that only has the link has no worlds to copy, and it is duplicated.
    #[cfg(unix)]
    #[tokio::test]
    async fn duplicating_the_owner_of_shared_worlds_looks_at_the_other_game() {
        let mut wrong = Vec::new();
        // All the worlds, or only one.
        for (duplicated, linked) in [("owner", ""), ("other", ""), ("owner", "m"), ("other", "m")] {
            for game in ["open before", "opens meanwhile", "opens and closes"] {
                let dir = tempfile::tempdir().unwrap();
                let core = core(dir.path()).await;
                nueva(&core, "Owner").await;
                nueva(&core, "Other").await;
                let saves = core.instance_game_dir("owner").unwrap().join("saves");
                let link = core.instance_game_dir("other").unwrap().join("saves");
                let link: PathBuf = link.join(linked).components().collect();
                std::fs::create_dir_all(saves.join("m")).unwrap();
                std::fs::create_dir_all(link.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(saves.join(linked), &link).unwrap();
                let playing = if duplicated == "owner" {
                    "other"
                } else {
                    "owner"
                };

                if game == "open before" {
                    partida_en_marcha(&core, playing);
                }
                let (copied, go_on) =
                    crate::sessions::tests::pause_at(&core.instance_dir(duplicated).unwrap());
                let copying = tokio::spawn({
                    let core = core.clone();
                    async move { core.duplicate_instance(duplicated, None).await }
                });
                // It does not get there if it is refused at the start.
                let copied = tokio::time::timeout(std::time::Duration::from_millis(500), copied);
                if copied.await.is_ok() {
                    if game == "opens meanwhile" {
                        partida_en_marcha(&core, playing);
                    } else if game == "opens and closes" {
                        let record = crate::sessions::LaunchRecord {
                            started_at: now_secs(),
                            pid: None,
                            running: false,
                            ended_at: Some(now_secs()),
                            stop_requested: false,
                            game: None,
                            ending: None,
                        };
                        core.write_launch_record(playing, &record).await.unwrap();
                    }
                    go_on.send(()).unwrap();
                }
                let copy = copying.await.unwrap().map(|i| i.id);
                let refused = matches!(&copy, Err(Error::InstanceRunning(id)) if id == playing);
                // Nothing is left of a copy that is refused.
                let folders = std::fs::read_dir(core.paths().instances_dir()).unwrap();
                let right = if duplicated == "owner" {
                    refused && folders.count() == 2
                } else {
                    copy.is_ok()
                };
                if !right {
                    wrong.push(format!("{duplicated}, {linked:?}, {game}: {copy:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// While a backup of the instance is being restored, duplicating it waits: the copy has the
    /// files and the version of after, not half of each.
    #[tokio::test]
    async fn duplicating_waits_for_a_restore_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = nueva(&core, "Survival").await.id;
        let mods = core.instance_game_dir(&id).unwrap().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("m.jar"), "before").unwrap();
        // The turn that a restore keeps from its start to its end.
        let restoring = crate::file_lock::take_turn(dir.path(), &format!("backup-{id}"), None)
            .await
            .unwrap();
        let copying = tokio::spawn({
            let (core, id) = (core.clone(), id.clone());
            async move { core.duplicate_instance(&id, None).await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        std::fs::write(mods.join("m.jar"), "after").unwrap();
        core.update_instance(&id, |i| i.game.mc = "1.20.1".into())
            .await
            .unwrap();
        drop(restoring);
        let copy = copying.await.unwrap().unwrap();
        let copied = core.instance_game_dir(&copy.id).unwrap().join("mods/m.jar");
        assert_eq!(
            (
                copy.game.mc.as_str(),
                std::fs::read_to_string(copied).unwrap().as_str()
            ),
            ("1.20.1", "after")
        );
    }

    /// Two processes that change different fields of the same instance at once (the app and a
    /// game that ends in the CLI): both changes stay.
    #[tokio::test]
    async fn two_processes_changing_one_instance_keep_both_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (app, cli) = (core(dir.path()).await, core(dir.path()).await);
        let id = nueva(&app, "Survival").await.id;
        for n in 1..=10 {
            let (a, b) = tokio::join!(
                app.update_instance(&id, |i| i.java.memory_mb = Some(n)),
                cli.record_play_session(&id, 60),
            );
            a.unwrap();
            b.unwrap();
            let i = app.get_instance(&id).await.unwrap();
            assert_eq!(
                (i.java.memory_mb, i.playtime_seconds),
                (Some(n), 60 * u64::from(n)),
                "round {n}"
            );
        }
    }

    /// A delete that starts while a setting is being saved, here or in another process, does not
    /// leave in its place an instance with the `instance.json` and nothing else.
    #[tokio::test]
    async fn deleting_during_a_save_leaves_no_ghost() {
        for here in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let core = core(dir.path()).await;
            let id = nueva(&core, "Survival").await.id;
            let (lock, turn) = if here {
                (Some(core.inner.instances_lock.lock().await), None)
            } else {
                (None, core.save_turn("instances").await)
            };
            let read = core.get_instance(&id).await.unwrap();
            let save = async {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                core.save_instance(&read).await.unwrap();
                drop((lock, turn));
            };
            let (deleted, ()) = tokio::join!(core.delete_instance(&id), save);
            deleted.unwrap();
            assert!(carpetas(&core).is_empty(), "saving here: {here}");
        }
    }
}
