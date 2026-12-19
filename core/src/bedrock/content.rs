//! Contenido de Bedrock desde archivo: add-ons, texturas, skins, mundos y plantillas
//! (docs/bedrock.md, «Contenido»). Shard no baja nada aquí: instala lo que ya está en disco
//! (un archivo del usuario o uno recién descargado) en las carpetas `com.mojang` del motor.
//!
//! - Un archivo (`.mcpack`, `.mcaddon`, `.mcworld`, `.mctemplate`, `.zip`) es un zip. Con
//!   `level.dat` y `db/` es un mundo (o una plantilla); si no, cada `manifest.json` es un pack.
//! - Se extrae a una carpeta temporal junto al destino, con topes, y se renombra al final: si
//!   algo falla no queda nada a medias.
//! - Los packs de Marketplace (cifrados) no se instalan ni se borran.
//! - Un pack se activa en un mundo con `world_behavior_packs.json` / `world_resource_packs.json`.
//! - Borrar mundos no está aquí: es destructivo y el juego ya tiene su botón.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use super::host::{self, Host};
use super::{EngineId, engine_of};
use crate::fsutil::{blocking, write_json_std};
use crate::install::{ZipBudget, extract_zip_capped};
use crate::instance::Instance;
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

/// Entradas máximas que se extraen de un archivo (con sus archivos anidados).
pub const MAX_ENTRIES: usize = 50_000;
/// Bytes descomprimidos máximos de un archivo (con sus archivos anidados). Un mundo grande
/// pesa cientos de MB; pasar de 4 GiB es casi seguro un zip bomba.
pub const MAX_BYTES: u64 = 4 << 30;
/// Archivos dentro de archivos que se abren (`.mcaddon` → `.mcpack` → `.mcpack`).
const MAX_NESTING: usize = 2;
/// Profundidad máxima de carpetas al buscar manifiestos.
const MAX_WALK_DEPTH: usize = 8;
/// Extensiones que se importan.
const ARCHIVE_EXTS: [&str; 5] = ["mcpack", "mcaddon", "mcworld", "mctemplate", "zip"];

/// Carpetas de packs dentro de `com.mojang`, en el orden en que se listan.
const PACK_FOLDERS: [(&str, ContentType); 3] = [
    ("behavior_packs", ContentType::BehaviorPack),
    ("resource_packs", ContentType::ResourcePack),
    ("skin_packs", ContentType::SkinPack),
];
const WORLDS: &str = "minecraftWorlds";
const TEMPLATES: &str = "world_templates";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentType {
    BehaviorPack,
    ResourcePack,
    SkinPack,
    World,
    WorldTemplate,
}

impl ContentType {
    /// Carpeta de `com.mojang` donde vive.
    fn folder(self) -> &'static str {
        match self {
            ContentType::BehaviorPack => "behavior_packs",
            ContentType::ResourcePack => "resource_packs",
            ContentType::SkinPack => "skin_packs",
            ContentType::World => WORLDS,
            ContentType::WorldTemplate => TEMPLATES,
        }
    }

    /// Se activa en un mundo (los skins y lo demás no).
    fn activable(self) -> bool {
        matches!(self, ContentType::BehaviorPack | ContentType::ResourcePack)
    }

    fn world_json(self) -> &'static str {
        match self {
            ContentType::BehaviorPack => "world_behavior_packs.json",
            _ => "world_resource_packs.json",
        }
    }
}

/// Un elemento de contenido, como sale en `shard content list` (docs/cli-json.md).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BedrockContent {
    #[serde(rename = "type")]
    pub kind: ContentType,
    /// Id estable para quitar o activar: `<behavior_packs|resource_packs|skin_packs>/<carpeta>`,
    /// `minecraftWorlds/<carpeta>` o `world_templates/<carpeta>`.
    pub file: String,
    pub name: String,
    pub version: Option<String>,
    pub uuid: Option<String>,
    /// Es de Marketplace (o no se puede leer): Shard no lo toca.
    pub marketplace: bool,
    /// Packs: ids de los mundos donde está activo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worlds: Option<Vec<String>>,
    /// Mundos: uuids de los packs que tiene activos.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packs: Option<Vec<String>>,
}

/// Lo que se instaló.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Installed {
    pub kind: ContentType,
    pub uuid: Option<String>,
    pub name: String,
    pub version: Option<String>,
    pub folder: String,
    /// Id estable (`<carpeta de tipo>/<folder>`).
    pub file: String,
}

/// Lo que no se instaló y por qué.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Skipped {
    pub name: String,
    pub reason: String,
    /// Ya estaba instalado: no es un fallo.
    #[serde(skip)]
    already: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct ImportReport {
    pub installed: Vec<Installed>,
    pub skipped: Vec<Skipped>,
    /// Ids de los packs que quedaron activos en el mundo (con `world`).
    pub activated: Vec<String>,
    /// Id del mundo donde se activaron.
    pub world: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Carpetas del motor
// ---------------------------------------------------------------------------------------------

/// Las dos carpetas `com.mojang` de un motor (ver `host::content_dirs`).
#[derive(Debug, Clone)]
pub(crate) struct ContentDirs {
    engine: EngineId,
    layout: Layout,
}

#[derive(Debug, Clone)]
enum Layout {
    /// Juego de Windows (GDK), también en Wine: packs en `Users/Shared`, mundos en la carpeta
    /// de la cuenta (`Users/<id>`).
    Gdk(PathBuf),
    /// Android: una sola `com.mojang` para todo.
    Flat(PathBuf),
}

impl ContentDirs {
    pub(crate) fn gdk(engine: EngineId, root: PathBuf) -> Self {
        Self {
            engine,
            layout: Layout::Gdk(root),
        }
    }

    pub(crate) fn flat(engine: EngineId, com_mojang: PathBuf) -> Self {
        Self {
            engine,
            layout: Layout::Flat(com_mojang),
        }
    }

    /// `com.mojang` con `behavior_packs/`, `resource_packs/` y `skin_packs/`.
    fn packs(&self) -> PathBuf {
        match &self.layout {
            Layout::Gdk(root) => root.join("Users/Shared/games/com.mojang"),
            Layout::Flat(dir) => dir.clone(),
        }
    }

    /// `com.mojang` de la cuenta con `options.txt` más reciente, si el juego ya se abrió con
    /// alguna.
    fn account(&self) -> Result<Option<PathBuf>> {
        let root = match &self.layout {
            Layout::Flat(dir) => return Ok(Some(dir.clone())),
            Layout::Gdk(root) => root,
        };
        let users = root.join("Users");
        let entries = match std::fs::read_dir(&users) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::io(&users, e)),
        };
        let mut best: Option<(std::time::SystemTime, String, PathBuf)> = None;
        for entry in entries {
            let entry = entry.map_err(|e| Error::io(&users, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("shared") {
                continue;
            }
            let com_mojang = entry.path().join("games/com.mojang");
            let Ok(modified) = std::fs::metadata(com_mojang.join("minecraftpe/options.txt"))
                .and_then(|m| m.modified())
            else {
                continue;
            };
            if best
                .as_ref()
                .is_none_or(|(t, n, _)| (modified, &name) > (*t, n))
            {
                best = Some((modified, name, com_mojang));
            }
        }
        Ok(best.map(|(_, _, dir)| dir))
    }

    /// `com.mojang` con `minecraftWorlds/` y `world_templates/`.
    fn worlds(&self) -> Result<PathBuf> {
        self.account()?.ok_or_else(|| {
            Error::InvalidInput(format!(
                "{} has never been opened with an account. Open it once, sign in and try again.",
                self.engine
            ))
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Manifiestos
// ---------------------------------------------------------------------------------------------

type Version = [u32; 3];

fn fmt_version(v: Version) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

#[derive(Debug, Clone)]
struct Manifest {
    uuid: String,
    /// `None` si el manifiesto trae una clave de idioma (`pack.name`) en vez de un nombre.
    name: Option<String>,
    version: Version,
    kind: ContentType,
    /// uuids de `dependencies[]`.
    deps: Vec<String>,
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// `pack.name`, `resourcePack.name`…: una clave del archivo de idioma, no un nombre.
fn is_lang_key(n: &str) -> bool {
    let Some((head, last)) = n.rsplit_once('.') else {
        return false;
    };
    !head.is_empty()
        && !last.is_empty()
        && last.chars().all(|c| c.is_ascii_alphabetic())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn parse_version(v: Option<&Value>) -> Option<Version> {
    let nums: Vec<u32> = match v? {
        Value::Array(a) if !a.is_empty() => a
            .iter()
            .map(|n| n.as_u64().and_then(|n| u32::try_from(n).ok()))
            .collect::<Option<_>>()?,
        // format_version 3: `"1.2.3"` o `"1.2.3-beta.1"`.
        Value::String(s) => s
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .next()?
            .split('.')
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?,
        _ => return None,
    };
    let mut out = [0; 3];
    for (slot, n) in out.iter_mut().zip(nums) {
        *slot = n;
    }
    Some(out)
}

fn parse_manifest(bytes: &[u8]) -> std::result::Result<Manifest, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8".to_owned())?;
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("not JSON ({e})"))?;
    let header = v.get("header").ok_or("missing header")?;
    let uuid = header
        .get("uuid")
        .and_then(Value::as_str)
        .filter(|u| is_uuid(u))
        .ok_or("missing header.uuid, or it is not a uuid")?;
    let version = parse_version(header.get("version")).ok_or("missing header.version")?;
    let name = header
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty() && !is_lang_key(n))
        .map(str::to_owned);
    let kind = v
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|m| {
            match m
                .get("type")
                .and_then(Value::as_str)?
                .to_ascii_lowercase()
                .as_str()
            {
                "resources" => Some(ContentType::ResourcePack),
                "data" | "script" | "client_data" => Some(ContentType::BehaviorPack),
                "skin_pack" => Some(ContentType::SkinPack),
                "world_template" => Some(ContentType::WorldTemplate),
                _ => None,
            }
        })
        .ok_or("has no module Shard recognises (resources, data, script, skin_pack)")?;
    let deps = v
        .get("dependencies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| d.get("uuid").and_then(Value::as_str))
        .filter(|u| is_uuid(u))
        .map(str::to_owned)
        .collect();
    Ok(Manifest {
        uuid: uuid.to_owned(),
        name,
        version,
        kind,
        deps,
    })
}

/// Nombre para una carpeta: sin separadores ni signos raros y corto.
fn safe_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let cleaned = cleaned.trim_matches([' ', '_']);
    if cleaned.is_empty() {
        "pack".into()
    } else {
        cleaned.to_owned()
    }
}

fn uuid8(uuid: &str) -> String {
    uuid.chars()
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase()
}

// ---------------------------------------------------------------------------------------------
// Lo que hay en disco
// ---------------------------------------------------------------------------------------------

/// Una carpeta de `behavior_packs/`, `resource_packs/`, `skin_packs/` o `world_templates/`.
struct PackEntry {
    kind: ContentType,
    folder: String,
    path: PathBuf,
    /// `None` si no hay manifiesto legible.
    manifest: Option<Manifest>,
    marketplace: bool,
}

impl PackEntry {
    fn id(&self) -> String {
        format!("{}/{}", self.kind.folder(), self.folder)
    }

    fn name(&self) -> String {
        self.manifest
            .as_ref()
            .and_then(|m| m.name.clone())
            .unwrap_or_else(|| self.folder.clone())
    }
}

fn read_dir_sorted(dir: &Path) -> Result<Vec<std::fs::DirEntry>> {
    let mut entries = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|e| Error::io(dir, e))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    entries.sort_by_key(|e| e.file_name());
    Ok(entries)
}

/// Cabecera de los `contents.json` cifrados de Marketplace.
const MARKETPLACE_HEADER: [u8; 8] = [0, 0, 0, 0, 0xFC, 0xB9, 0xCF, 0x9B];

/// Hay un `contents.json` y no se puede leer: es el cifrado de Marketplace. Uno en JSON normal
/// (como el de los packs de Mojang o de bedrock-samples) no cuenta.
fn is_encrypted_contents(dir: &Path) -> bool {
    let Ok(bytes) = std::fs::read(dir.join("contents.json")) else {
        return false;
    };
    bytes.starts_with(&MARKETPLACE_HEADER) || serde_json::from_slice::<Value>(&bytes).is_err()
}

fn scan_kind(dir: &Path, kind: ContentType) -> Result<Vec<PackEntry>> {
    let mut out = Vec::new();
    for entry in read_dir_sorted(dir)? {
        let folder = entry.file_name().to_string_lossy().into_owned();
        if folder.starts_with('.') || !entry.path().is_dir() {
            continue;
        }
        let path = entry.path();
        let manifest = std::fs::read(path.join("manifest.json"))
            .ok()
            .and_then(|b| parse_manifest(&b).ok());
        let marketplace = manifest.is_none() || is_encrypted_contents(&path);
        out.push(PackEntry {
            kind,
            folder,
            path,
            manifest,
            marketplace,
        });
    }
    Ok(out)
}

fn scan_packs(packs: &Path) -> Result<Vec<PackEntry>> {
    let mut out = Vec::new();
    for (folder, kind) in PACK_FOLDERS {
        out.extend(scan_kind(&packs.join(folder), kind)?);
    }
    Ok(out)
}

struct WorldEntry {
    folder: String,
    path: PathBuf,
    name: String,
}

impl WorldEntry {
    fn id(&self) -> String {
        format!("{WORLDS}/{}", self.folder)
    }
}

/// Primera línea de `levelname.txt`.
fn level_name(world: &Path) -> Option<String> {
    let text = std::fs::read_to_string(world.join("levelname.txt")).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

fn scan_worlds(worlds: &Path) -> Result<Vec<WorldEntry>> {
    let mut out = Vec::new();
    for entry in read_dir_sorted(&worlds.join(WORLDS))? {
        let folder = entry.file_name().to_string_lossy().into_owned();
        if folder.starts_with('.') || !entry.path().is_dir() {
            continue;
        }
        let path = entry.path();
        let name = level_name(&path).unwrap_or_else(|| folder.clone());
        out.push(WorldEntry { folder, path, name });
    }
    Ok(out)
}

fn world_json_path(world: &Path, kind: ContentType) -> PathBuf {
    world.join(kind.world_json())
}

/// El array de `world_*_packs.json`; vacío si no existe. Si existe y no es un array, error.
fn read_world_json(path: &Path) -> Result<Vec<Value>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(path, e)),
    };
    let text = String::from_utf8_lossy(&bytes);
    match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
        Ok(Value::Array(a)) => Ok(a),
        _ => Err(Error::InvalidInput(format!(
            "{} is not a list of packs, so Shard leaves it alone. Fix or delete it and try again.",
            path.display()
        ))),
    }
}

fn pack_id_of(entry: &Value) -> Option<&str> {
    entry.get("pack_id").and_then(Value::as_str)
}

/// uuids (en minúsculas) de los packs activos de un mundo. Lo que no se pueda leer cuenta
/// como vacío: es para listar.
fn active_uuids(world: &Path) -> Vec<String> {
    [ContentType::BehaviorPack, ContentType::ResourcePack]
        .into_iter()
        .filter_map(|k| read_world_json(&world_json_path(world, k)).ok())
        .flatten()
        .filter_map(|e| pack_id_of(&e).map(str::to_ascii_lowercase))
        .collect()
}

fn list_sync(dirs: &ContentDirs) -> Result<Vec<BedrockContent>> {
    let worlds_root = dirs.account()?;
    let worlds = match &worlds_root {
        Some(root) => scan_worlds(root)?,
        None => Vec::new(),
    };
    let active: Vec<(String, Vec<String>)> = worlds
        .iter()
        .map(|w| (w.id(), active_uuids(&w.path)))
        .collect();
    let mut out = Vec::new();
    for e in scan_packs(&dirs.packs())? {
        let uuid = e.manifest.as_ref().map(|m| m.uuid.clone());
        let in_worlds: Option<Vec<String>> = uuid.as_deref().map(|u| {
            active
                .iter()
                .filter(|(_, uuids)| uuids.iter().any(|a| a.eq_ignore_ascii_case(u)))
                .map(|(id, _)| id.clone())
                .collect()
        });
        out.push(BedrockContent {
            kind: e.kind,
            file: e.id(),
            name: e.name(),
            version: e.manifest.as_ref().map(|m| fmt_version(m.version)),
            uuid,
            marketplace: e.marketplace,
            worlds: Some(in_worlds.unwrap_or_default()),
            packs: None,
        });
    }
    for (w, (_, uuids)) in worlds.iter().zip(active) {
        out.push(BedrockContent {
            kind: ContentType::World,
            file: w.id(),
            name: w.name.clone(),
            version: None,
            uuid: None,
            marketplace: false,
            worlds: None,
            packs: Some(uuids),
        });
    }
    if let Some(root) = &worlds_root {
        for e in scan_kind(&root.join(TEMPLATES), ContentType::WorldTemplate)? {
            out.push(BedrockContent {
                kind: ContentType::WorldTemplate,
                file: e.id(),
                name: e.name(),
                version: e.manifest.as_ref().map(|m| fmt_version(m.version)),
                uuid: e.manifest.as_ref().map(|m| m.uuid.clone()),
                marketplace: e.marketplace,
                worlds: None,
                packs: None,
            });
        }
    }
    Ok(out)
}

/// El mundo por su carpeta (`minecraftWorlds/<carpeta>` o solo `<carpeta>`) o por su nombre.
fn resolve_world(worlds_root: &Path, query: &str) -> Result<WorldEntry> {
    let q = query.trim();
    let folder = q.strip_prefix("minecraftWorlds/").unwrap_or(q);
    let mut all = scan_worlds(worlds_root)?;
    if let Some(i) = all.iter().position(|w| w.folder == folder) {
        return Ok(all.swap_remove(i));
    }
    let mut named: Vec<WorldEntry> = all.into_iter().filter(|w| w.name == q).collect();
    match named.len() {
        0 => Err(Error::InvalidInput(format!(
            "No world '{q}'. List the instance content to see the existing ones."
        ))),
        1 => Ok(named.remove(0)),
        n => Err(Error::InvalidInput(format!(
            "There are {n} worlds named '{q}'. Use their folder: {}.",
            named
                .iter()
                .map(WorldEntry::id)
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

// ---------------------------------------------------------------------------------------------
// Activar por mundo
// ---------------------------------------------------------------------------------------------

/// Pone o quita un pack de la lista del mundo. Conserva todo lo demás. Un archivo que no es
/// una lista da error y no se toca.
fn set_pack_active(
    world: &Path,
    kind: ContentType,
    uuid: &str,
    version: Version,
    on: bool,
) -> Result<()> {
    let path = world_json_path(world, kind);
    let mut list = read_world_json(&path)?;
    let at = list
        .iter()
        .position(|e| pack_id_of(e).is_some_and(|p| p.eq_ignore_ascii_case(uuid)));
    let wanted = json!(version);
    let changed = match (on, at) {
        (true, Some(i)) => {
            if list[i].get("version") == Some(&wanted) {
                false
            } else if let Some(o) = list[i].as_object_mut() {
                o.insert("version".into(), wanted);
                true
            } else {
                list[i] = json!({"pack_id": uuid, "version": version});
                true
            }
        }
        (true, None) => {
            list.push(json!({"pack_id": uuid, "version": version}));
            true
        }
        (false, Some(i)) => {
            list.remove(i);
            true
        }
        (false, None) => false,
    };
    if changed {
        write_json_std(&path, &list)?;
    }
    Ok(())
}

/// Activa los packs con esos uuids en el mundo, y sus dependencias si están instaladas.
/// Devuelve los ids de lo activado.
fn activate(packs: &Path, world: &Path, uuids: &[String]) -> Result<Vec<String>> {
    // Antes de escribir nada, que las dos listas se puedan leer.
    for kind in [ContentType::BehaviorPack, ContentType::ResourcePack] {
        read_world_json(&world_json_path(world, kind))?;
    }
    let all = scan_packs(packs)?;
    let find = |uuid: &str| {
        all.iter().find(|e| {
            e.kind.activable()
                && e.manifest
                    .as_ref()
                    .is_some_and(|m| m.uuid.eq_ignore_ascii_case(uuid))
        })
    };
    let mut done: Vec<String> = Vec::new();
    let mut pending: Vec<String> = uuids.iter().rev().cloned().collect();
    let mut seen: Vec<String> = Vec::new();
    while let Some(uuid) = pending.pop() {
        let key = uuid.to_ascii_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let Some(entry) = find(&uuid) else {
            continue;
        };
        let m = entry.manifest.as_ref().expect("find requires a manifest");
        set_pack_active(world, entry.kind, &m.uuid, m.version, true)?;
        done.push(entry.id());
        pending.extend(m.deps.iter().rev().cloned());
    }
    Ok(done)
}

// ---------------------------------------------------------------------------------------------
// Importar
// ---------------------------------------------------------------------------------------------

/// Carpeta temporal junto al destino; se borra sola.
pub(super) struct Staging(pub(super) PathBuf);

impl Staging {
    pub(super) fn new(root: &Path) -> Result<Self> {
        let path = root.join(format!(".shard-import-{:08x}", fastrand::u32(..)));
        std::fs::create_dir_all(&path).map_err(|e| Error::io(&path, e))?;
        Ok(Self(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Ctx<'a> {
    dirs: &'a ContentDirs,
    budget: ZipBudget,
    report: ImportReport,
    /// uuids de los packs que quedan instalados (nuevos o que ya estaban), para activarlos.
    packs: Vec<String>,
}

impl Ctx<'_> {
    fn skip(&mut self, name: &str, reason: impl Into<String>, already: bool) {
        self.report.skipped.push(Skipped {
            name: name.to_owned(),
            reason: reason.into(),
            already,
        });
    }

    /// Este pack queda instalado: se activará si se pidió un mundo.
    fn keep(&mut self, kind: ContentType, m: &Manifest) {
        if kind.activable() {
            self.packs.push(m.uuid.clone());
        }
    }

    fn found(&self) -> usize {
        self.report.installed.len() + self.report.skipped.len()
    }
}

pub(super) fn is_archive(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ARCHIVE_EXTS.iter().any(|a| e.eq_ignore_ascii_case(a)))
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn zip_names(path: &Path) -> Result<Vec<String>> {
    let file = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    let zip = zip::ZipArchive::new(file)
        .map_err(|e| Error::InvalidInput(format!("{} is not a valid zip: {e}", path.display())))?;
    zip.file_names()
        .map(|n| n.map(|n| n.into_owned()))
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| Error::InvalidInput(format!("{} is not a valid zip: {e}", path.display())))
}

/// Si el zip es un mundo: `Some("")` con `level.dat` y `db/` en la raíz, o `Some("<carpeta>/")`
/// si están dentro de una única carpeta contenedora.
fn world_prefix(names: &[String]) -> Option<String> {
    let names: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| !n.starts_with("__MACOSX/") && !n.ends_with(".DS_Store"))
        .collect();
    let is_world = |prefix: &str| {
        names.contains(&format!("{prefix}level.dat").as_str())
            && names.iter().any(|n| n.starts_with(&format!("{prefix}db/")))
    };
    if is_world("") {
        return Some(String::new());
    }
    let mut tops = names
        .iter()
        .filter_map(|n| n.split_once('/').map(|(d, _)| d));
    let first = tops.next()?;
    let prefix = format!("{first}/");
    (names.iter().all(|n| n.starts_with(&prefix)) && is_world(&prefix)).then_some(prefix)
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "content".into())
}

fn import_archive(ctx: &mut Ctx, path: &Path, depth: usize) -> Result<()> {
    let names = zip_names(path)?;
    let stem = file_stem(path);
    match world_prefix(&names) {
        Some(prefix) => import_world(ctx, path, &prefix, &stem),
        None => import_packs(ctx, path, &stem, depth),
    }
}

/// Un nuevo id de mundo, como los del juego: 12 caracteres `[A-Za-z0-9]`.
fn new_world_id(dir: &Path) -> String {
    loop {
        let id: String = (0..12).map(|_| fastrand::alphanumeric()).collect();
        if !dir.join(&id).exists() {
            return id;
        }
    }
}

fn import_world(ctx: &mut Ctx, path: &Path, prefix: &str, stem: &str) -> Result<()> {
    let root = ctx.dirs.worlds()?;
    std::fs::create_dir_all(&root).map_err(|e| Error::io(&root, e))?;
    let staging = Staging::new(&root)?;
    extract_zip_capped(path, &staging.0, &mut ctx.budget)?;
    let world = if prefix.is_empty() {
        staging.0.clone()
    } else {
        staging.0.join(prefix.trim_end_matches('/'))
    };
    let manifest = std::fs::read(world.join("manifest.json"))
        .ok()
        .and_then(|b| parse_manifest(&b).ok());
    let template = has_ext(path, "mctemplate")
        || manifest
            .as_ref()
            .is_some_and(|m| m.kind == ContentType::WorldTemplate);
    let level = level_name(&world);
    if template {
        let name = manifest
            .as_ref()
            .and_then(|m| m.name.clone())
            .or(level)
            .unwrap_or_else(|| stem.to_owned());
        let Some(m) = manifest else {
            return Err(Error::InvalidInput(
                "A world template needs its manifest.json and this one has none.".into(),
            ));
        };
        let sub = root.join(TEMPLATES);
        return place(ctx, &sub, ContentType::WorldTemplate, &m, &name, &world);
    }
    let sub = root.join(WORLDS);
    std::fs::create_dir_all(&sub).map_err(|e| Error::io(&sub, e))?;
    let id = new_world_id(&sub);
    std::fs::rename(&world, sub.join(&id)).map_err(|e| Error::io(&world, e))?;
    ctx.report.installed.push(Installed {
        kind: ContentType::World,
        uuid: None,
        name: level.unwrap_or_else(|| stem.to_owned()),
        version: None,
        file: format!("{WORLDS}/{id}"),
        folder: id,
    });
    Ok(())
}

/// Carpetas con `manifest.json` (o con el `contents.json` cifrado de Marketplace) y archivos
/// anidados.
fn find_candidates(
    dir: &Path,
    depth: usize,
    packs: &mut Vec<PathBuf>,
    archives: &mut Vec<PathBuf>,
) -> Result<()> {
    if dir.join("manifest.json").is_file() || is_encrypted_contents(dir) {
        packs.push(dir.to_owned());
        return Ok(());
    }
    if depth >= MAX_WALK_DEPTH {
        return Ok(());
    }
    for entry in read_dir_sorted(dir)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().map_err(|e| Error::io(entry.path(), e))?;
        if kind.is_dir() && name != "__MACOSX" {
            find_candidates(&entry.path(), depth + 1, packs, archives)?;
        } else if kind.is_file() && is_archive(&name) {
            archives.push(entry.path());
        }
    }
    Ok(())
}

fn import_packs(ctx: &mut Ctx, path: &Path, stem: &str, depth: usize) -> Result<()> {
    let root = ctx.dirs.packs();
    std::fs::create_dir_all(&root).map_err(|e| Error::io(&root, e))?;
    let staging = Staging::new(&root)?;
    extract_zip_capped(path, &staging.0, &mut ctx.budget)?;
    let (mut packs, mut archives) = (Vec::new(), Vec::new());
    find_candidates(&staging.0, 0, &mut packs, &mut archives)?;
    for dir in packs {
        let fallback = if dir == staging.0 {
            stem.to_owned()
        } else {
            dir.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| stem.to_owned())
        };
        install_pack(ctx, &dir, &fallback)?;
    }
    for archive in archives {
        let name = archive
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if depth + 1 > MAX_NESTING {
            ctx.skip(&name, "It is nested inside too many archives.", false);
            continue;
        }
        match import_archive(ctx, &archive, depth + 1) {
            Ok(()) => {}
            Err(Error::InvalidInput(why)) => ctx.skip(&name, why, false),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn install_pack(ctx: &mut Ctx, dir: &Path, fallback: &str) -> Result<()> {
    if is_encrypted_contents(dir) {
        ctx.skip(
            fallback,
            "It is from Marketplace: it is encrypted and cannot be installed from a file.",
            false,
        );
        return Ok(());
    }
    let Ok(bytes) = std::fs::read(dir.join("manifest.json")) else {
        ctx.skip(fallback, "It has no manifest.json.", false);
        return Ok(());
    };
    let m = match parse_manifest(&bytes) {
        Ok(m) => m,
        Err(why) => {
            ctx.skip(
                fallback,
                format!("manifest.json is unusable: {why}."),
                false,
            );
            return Ok(());
        }
    };
    let name = m.name.clone().unwrap_or_else(|| fallback.to_owned());
    if m.kind == ContentType::WorldTemplate {
        ctx.skip(&name, "It is a world template with no world inside.", false);
        return Ok(());
    }
    let sub = ctx.dirs.packs().join(m.kind.folder());
    place(ctx, &sub, m.kind, &m, &name, dir)
}

/// Mueve `staged` a `<sub>/<nombre>_<uuid8>`. Si ya hay uno con el mismo uuid, lo reemplaza
/// con una versión mayor; con la misma o menor no toca nada.
fn place(
    ctx: &mut Ctx,
    sub: &Path,
    kind: ContentType,
    m: &Manifest,
    name: &str,
    staged: &Path,
) -> Result<()> {
    let existing = scan_kind(sub, kind)?.into_iter().find(|e| {
        e.manifest
            .as_ref()
            .is_some_and(|x| x.uuid.eq_ignore_ascii_case(&m.uuid))
    });
    if existing.as_ref().is_some_and(|e| e.marketplace) {
        ctx.skip(
            name,
            "A Marketplace pack with that uuid already exists: change it from the game.",
            false,
        );
        return Ok(());
    }
    if let Some(old) = existing.as_ref().and_then(|e| e.manifest.as_ref())
        && m.version <= old.version
    {
        let reason = format!("Already installed (version {}).", fmt_version(old.version));
        ctx.skip(name, reason, true);
        ctx.keep(kind, m);
        return Ok(());
    }
    std::fs::create_dir_all(sub).map_err(|e| Error::io(sub, e))?;
    let folder = format!("{}_{}", safe_name(name), uuid8(&m.uuid));
    let dest = sub.join(&folder);
    match existing {
        None if dest.exists() => {
            ctx.skip(name, format!("A folder {folder} already exists."), false);
            return Ok(());
        }
        None => std::fs::rename(staged, &dest).map_err(|e| Error::io(staged, e))?,
        Some(old) => {
            replace_dir(staged, &dest, &old.path)?;
            bump_in_worlds(ctx.dirs, kind, m);
        }
    }
    ctx.keep(kind, m);
    ctx.report.installed.push(Installed {
        kind,
        uuid: Some(m.uuid.clone()),
        name: name.to_owned(),
        version: Some(fmt_version(m.version)),
        file: format!("{}/{folder}", kind.folder()),
        folder,
    });
    Ok(())
}

/// Tras reemplazar un pack, los mundos donde ya estaba activo pasan a la versión nueva (la
/// anterior ya no está en disco). Lo que no se pueda leer o escribir se deja como está.
fn bump_in_worlds(dirs: &ContentDirs, kind: ContentType, m: &Manifest) {
    if !kind.activable() {
        return;
    }
    let Ok(Some(account)) = dirs.account() else {
        return;
    };
    let Ok(worlds) = scan_worlds(&account) else {
        return;
    };
    for w in worlds {
        let listed = read_world_json(&world_json_path(&w.path, kind)).is_ok_and(|list| {
            list.iter()
                .any(|e| pack_id_of(e).is_some_and(|p| p.eq_ignore_ascii_case(&m.uuid)))
        });
        if listed {
            let _ = set_pack_active(&w.path, kind, &m.uuid, m.version, true);
        }
    }
}

/// Cambia `old` por `staged` (que acaba en `dest`); si no se puede, `old` se queda como estaba.
fn replace_dir(staged: &Path, dest: &Path, old: &Path) -> Result<()> {
    let parked = old.with_file_name(format!(".shard-old-{:08x}", fastrand::u32(..)));
    std::fs::rename(old, &parked).map_err(|e| Error::io(old, e))?;
    let moved = if dest.exists() {
        Err(Error::InvalidInput(format!(
            "A folder {} already exists.",
            dest.display()
        )))
    } else {
        std::fs::rename(staged, dest).map_err(|e| Error::io(staged, e))
    };
    match moved {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&parked);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::rename(&parked, old);
            Err(e)
        }
    }
}

fn import_sync(dirs: &ContentDirs, path: &Path, world: Option<&str>) -> Result<ImportReport> {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !is_archive(&file) {
        return Err(Error::InvalidInput(format!(
            "{file} is not a Bedrock file (.mcpack, .mcaddon, .mcworld, .mctemplate or .zip)."
        )));
    }
    // El mundo se resuelve antes de instalar: si no existe, no se toca nada.
    let target = match world {
        Some(q) => {
            let w = resolve_world(&dirs.worlds()?, q)?;
            // Y sus listas de packs tienen que poder leerse, para no instalar y fallar al activar.
            for kind in [ContentType::BehaviorPack, ContentType::ResourcePack] {
                read_world_json(&world_json_path(&w.path, kind))?;
            }
            Some(w)
        }
        None => None,
    };
    let mut ctx = Ctx {
        dirs,
        budget: ZipBudget {
            entries: MAX_ENTRIES,
            bytes: MAX_BYTES,
        },
        report: ImportReport::default(),
        packs: Vec::new(),
    };
    import_archive(&mut ctx, path, 0)?;
    if ctx.found() == 0 {
        return Err(Error::InvalidInput(format!(
            "No pack or world found in {file}."
        )));
    }
    if ctx.report.installed.is_empty() && ctx.report.skipped.iter().all(|s| !s.already) {
        let why: Vec<String> = ctx
            .report
            .skipped
            .iter()
            .map(|s| format!("{}: {}", s.name, s.reason))
            .collect();
        return Err(Error::InvalidInput(format!(
            "Nothing was installed from {file}. {}",
            why.join(" ")
        )));
    }
    if let Some(w) = target {
        ctx.report.activated = activate(&dirs.packs(), &w.path, &ctx.packs)?;
        ctx.report.world = Some(w.id());
    }
    Ok(ctx.report)
}

// ---------------------------------------------------------------------------------------------
// Quitar y activar
// ---------------------------------------------------------------------------------------------

fn find_item(dirs: &ContentDirs, file: &str) -> Result<BedrockContent> {
    list_sync(dirs)?
        .into_iter()
        .find(|c| c.file == file)
        .ok_or_else(|| {
            Error::InvalidInput(format!(
                "No '{file}'. List the instance content to see the ids."
            ))
        })
}

fn remove_sync(dirs: &ContentDirs, file: &str) -> Result<BedrockContent> {
    let (folder, name) = file.split_once('/').unwrap_or((file, ""));
    if folder == WORLDS {
        return Err(Error::InvalidInput(
            "Worlds are deleted from the game.".into(),
        ));
    }
    let base = match folder {
        TEMPLATES => dirs.worlds()?,
        "behavior_packs" | "resource_packs" | "skin_packs" => dirs.packs(),
        _ => {
            return Err(Error::InvalidInput(format!(
                "'{file}' is not a content id. List the instance content to see the ids."
            )));
        }
    };
    let path = base.join(folder).join(single_segment(name)?);
    let item = find_item(dirs, file)?;
    if item.marketplace {
        return Err(Error::InvalidInput(format!(
            "{} is from Marketplace: remove it from the game.",
            item.name
        )));
    }
    // Primero se limpian los mundos (lo que no se pueda leer se deja como está) y al final la
    // carpeta: si algo falla antes, el pack sigue instalado.
    if let (Some(uuid), Some(account)) = (&item.uuid, dirs.account()?)
        && item.kind.activable()
    {
        for w in scan_worlds(&account)? {
            for kind in [ContentType::BehaviorPack, ContentType::ResourcePack] {
                let json = world_json_path(&w.path, kind);
                if let Ok(list) = read_world_json(&json)
                    && list
                        .iter()
                        .any(|e| pack_id_of(e).is_some_and(|p| p.eq_ignore_ascii_case(uuid)))
                {
                    let keep: Vec<Value> = list
                        .into_iter()
                        .filter(|e| !pack_id_of(e).is_some_and(|p| p.eq_ignore_ascii_case(uuid)))
                        .collect();
                    write_json_std(&json, &keep)?;
                }
            }
        }
    }
    std::fs::remove_dir_all(&path).map_err(|e| Error::io(&path, e))?;
    Ok(item)
}

fn set_active_sync(
    dirs: &ContentDirs,
    file: &str,
    world: &str,
    on: bool,
) -> Result<BedrockContent> {
    let item = find_item(dirs, file)?;
    if !item.kind.activable() {
        return Err(Error::InvalidInput(match item.kind {
            ContentType::SkinPack => "Skin packs are not activated per world.".to_owned(),
            _ => format!("{} is not a pack: only packs can be activated.", item.name),
        }));
    }
    let uuid = match (&item.uuid, item.marketplace) {
        (Some(u), false) => u.clone(),
        _ => {
            return Err(Error::InvalidInput(format!(
                "{} is from Marketplace: activate it from the game.",
                item.name
            )));
        }
    };
    let target = resolve_world(&dirs.worlds()?, world)?;
    if on {
        activate(&dirs.packs(), &target.path, &[uuid])?;
    } else {
        // Al quitar la entrada la versión no se usa.
        set_pack_active(&target.path, item.kind, &uuid, [0; 3], false)?;
    }
    find_item(dirs, file)
}

// ---------------------------------------------------------------------------------------------
// Fachada
// ---------------------------------------------------------------------------------------------

impl Core {
    /// Las carpetas del motor de la instancia, o por qué no se puede.
    pub(super) async fn bedrock_content_dirs(
        &self,
        host: &Host,
        instance: &Instance,
    ) -> Result<ContentDirs> {
        let engine = engine_of(&instance.game)?;
        if !engine.available_on(host.os) {
            return Err(Error::InvalidInput(format!(
                "{engine} does not work on this system"
            )));
        }
        let detected = host::detect(engine, host).await;
        host::content_dirs(engine, host, detected.as_ref(), instance)
    }

    /// ¿Falta la carpeta de datos del motor? En una instancia nueva no está hasta que se abre el
    /// juego una vez, y mientras tanto listar, importar e instalar fallan con `invalid_input`.
    /// `false` si el motor no funciona en este sistema o no deja instalar (su error es otro).
    pub async fn bedrock_data_folder_missing(&self, instance: &Instance) -> Result<bool> {
        self.bedrock_data_folder_missing_with(&self.bedrock_host(), instance)
            .await
    }

    pub(crate) async fn bedrock_data_folder_missing_with(
        &self,
        host: &Host,
        instance: &Instance,
    ) -> Result<bool> {
        let engine = engine_of(&instance.game)?;
        if !engine.available_on(host.os) || !engine.installs_content(host.os) {
            return Ok(false);
        }
        let detected = host::detect(engine, host).await;
        Ok(host::data_folder(engine, host, detected.as_ref(), instance).is_none())
    }

    /// Instala un `.mcpack`, `.mcaddon`, `.mcworld`, `.mctemplate` o `.zip` (también uno recién
    /// descargado). Con `world`, deja activos los packs en ese mundo (su carpeta o su nombre).
    /// Con el juego abierto falla (`instance_running`) si Shard puede saberlo.
    pub async fn bedrock_import_content(
        &self,
        instance: &Instance,
        path: &Path,
        world: Option<&str>,
    ) -> Result<ImportReport> {
        self.bedrock_import_content_with(&self.bedrock_host(), instance, path, world)
            .await
    }

    pub(crate) async fn bedrock_import_content_with(
        &self,
        host: &Host,
        instance: &Instance,
        path: &Path,
        world: Option<&str>,
    ) -> Result<ImportReport> {
        let dirs = self.bedrock_content_dirs(host, instance).await?;
        self.ensure_instance_stopped(&instance.id).await?;
        let (path, world) = (path.to_owned(), world.map(str::to_owned));
        blocking(move || import_sync(&dirs, &path, world.as_deref())).await
    }

    /// Packs, mundos y plantillas del motor de la instancia.
    pub async fn bedrock_list_content(&self, instance: &Instance) -> Result<Vec<BedrockContent>> {
        self.bedrock_list_content_with(&self.bedrock_host(), instance)
            .await
    }

    pub(crate) async fn bedrock_list_content_with(
        &self,
        host: &Host,
        instance: &Instance,
    ) -> Result<Vec<BedrockContent>> {
        let dirs = self.bedrock_content_dirs(host, instance).await?;
        blocking(move || list_sync(&dirs)).await
    }

    /// Borra un pack (o una plantilla) por su id de `bedrock_list_content` y lo quita de los
    /// mundos donde estaba activo. Los mundos y lo de Marketplace no se borran.
    pub async fn bedrock_remove_content(
        &self,
        instance: &Instance,
        file: &str,
    ) -> Result<BedrockContent> {
        self.bedrock_remove_content_with(&self.bedrock_host(), instance, file)
            .await
    }

    pub(crate) async fn bedrock_remove_content_with(
        &self,
        host: &Host,
        instance: &Instance,
        file: &str,
    ) -> Result<BedrockContent> {
        let dirs = self.bedrock_content_dirs(host, instance).await?;
        self.ensure_instance_stopped(&instance.id).await?;
        let file = file.to_owned();
        blocking(move || remove_sync(&dirs, &file)).await
    }

    /// Activa o desactiva un pack en un mundo (su carpeta o su nombre). Al activar, también
    /// activa sus dependencias instaladas.
    pub async fn bedrock_set_content_enabled(
        &self,
        instance: &Instance,
        file: &str,
        world: &str,
        enabled: bool,
    ) -> Result<BedrockContent> {
        self.bedrock_set_content_enabled_with(&self.bedrock_host(), instance, file, world, enabled)
            .await
    }

    pub(crate) async fn bedrock_set_content_enabled_with(
        &self,
        host: &Host,
        instance: &Instance,
        file: &str,
        world: &str,
        enabled: bool,
    ) -> Result<BedrockContent> {
        let dirs = self.bedrock_content_dirs(host, instance).await?;
        self.ensure_instance_stopped(&instance.id).await?;
        let (file, world) = (file.to_owned(), world.to_owned());
        blocking(move || set_active_sync(&dirs, &file, &world, enabled)).await
    }
}

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
