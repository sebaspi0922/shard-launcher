//! Bedrock content from a file: add-ons, textures, skins, worlds and templates
//! (docs/bedrock.md, «Contenido»). Shard downloads nothing here: it installs what is already
//! on disk (a user's file or one just downloaded) into the engine's `com.mojang` folders.
//!
//! - A file (`.mcpack`, `.mcaddon`, `.mcworld`, `.mctemplate`, `.zip`) is a zip. A folder with
//!   `level.dat` and `db/` is a world (or a template); outside of them, each `manifest.json` is
//!   a pack.
//! - It is extracted to a temporary folder next to the destination, with caps, and renamed
//!   at the end: if something fails, nothing is left half done.
//! - Marketplace packs (encrypted) are neither installed nor deleted.
//! - A pack is activated in a world with `world_behavior_packs.json` /
//!   `world_resource_packs.json`.
//! - Deleting worlds is not here: it is destructive and the game already has its button.

use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use super::host::{self, Host};
use super::{EngineId, OTHER_SYSTEM, engine_of};
use crate::backup::remove_any;
use crate::doctor::version::Version as SemVer;
use crate::file_lock::take_turn;
use crate::fsutil::{blocking, mtime_secs, now_secs, write_json_std};
use crate::install::{ZipBudget, extract_zip_capped};
use crate::instance::{IMPORT_STAGING_LOCK, Instance, is_stale_staging};
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

/// Maximum entries extracted from a file (with its nested files).
pub const MAX_ENTRIES: usize = 50_000;
/// Maximum uncompressed bytes of a file (with its nested files). A big world weighs hundreds
/// of MB; going over 4 GiB is almost surely a zip bomb.
pub const MAX_BYTES: u64 = 4 << 30;
/// Files inside files that are opened (`.mcaddon` → `.mcpack` → `.mcpack`).
const MAX_NESTING: usize = 2;
/// Maximum folder depth when looking for manifests.
const MAX_WALK_DEPTH: usize = 8;
/// Extensions that are imported.
const ARCHIVE_EXTS: [&str; 5] = ["mcpack", "mcaddon", "mcworld", "mctemplate", "zip"];

/// Pack folders inside `com.mojang`, in the order they are listed.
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
    /// `com.mojang` folder where it lives.
    fn folder(self) -> &'static str {
        match self {
            ContentType::BehaviorPack => "behavior_packs",
            ContentType::ResourcePack => "resource_packs",
            ContentType::SkinPack => "skin_packs",
            ContentType::World => WORLDS,
            ContentType::WorldTemplate => TEMPLATES,
        }
    }

    /// It is activated in a world (skins and the rest are not).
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

/// A content item, as it comes out in `shard content list` (docs/cli-json.md).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BedrockContent {
    #[serde(rename = "type")]
    pub kind: ContentType,
    /// Stable id to remove or activate: `<behavior_packs|resource_packs|skin_packs>/<carpeta>`,
    /// `minecraftWorlds/<carpeta>` or `world_templates/<carpeta>`.
    pub file: String,
    pub name: String,
    pub version: Option<String>,
    pub uuid: Option<String>,
    /// It is from Marketplace (or cannot be read): Shard does not touch it.
    pub marketplace: bool,
    /// Packs: ids of the worlds where it is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worlds: Option<Vec<String>>,
    /// Worlds: uuids of the packs it has active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packs: Option<Vec<String>>,
}

/// What was installed.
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

/// What was not installed and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Skipped {
    pub name: String,
    pub reason: String,
    /// It was already installed: it is not a failure.
    #[serde(skip)]
    pub already: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct ImportReport {
    pub installed: Vec<Installed>,
    pub skipped: Vec<Skipped>,
    /// Ids of the packs that ended up active in the world (with `world`).
    pub activated: Vec<String>,
    /// Id of the world where they were activated.
    pub world: Option<String>,
}

// --------------------------------------------------------------------------------
// Engine folders
// --------------------------------------------------------------------------------

/// Why there is nowhere to put a world yet; the UI says it in the user's language.
pub const NO_ACCOUNT: &str = "has never been opened with an account";

/// The two `com.mojang` folders of an engine (see `host::content_dirs`).
#[derive(Debug, Clone)]
pub(crate) struct ContentDirs {
    engine: EngineId,
    layout: Layout,
}

#[derive(Debug, Clone)]
enum Layout {
    /// Windows game (GDK), also on Wine: packs in `Users/Shared`, worlds in the account's folder
    /// (`Users/<id>`).
    Gdk(PathBuf),
    /// Android: a single `com.mojang` for everything.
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

    /// `com.mojang` with `behavior_packs/`, `resource_packs/` and `skin_packs/`.
    fn packs(&self) -> PathBuf {
        match &self.layout {
            Layout::Gdk(root) => root.join("Users/Shared/games/com.mojang"),
            Layout::Flat(dir) => dir.clone(),
        }
    }

    /// The `com.mojang` of every account: they all share the packs.
    fn accounts(&self) -> Result<Vec<PathBuf>> {
        let root = match &self.layout {
            Layout::Flat(dir) => return Ok(vec![dir.clone()]),
            Layout::Gdk(root) => root,
        };
        Ok(read_dir_sorted(&root.join("Users"))?
            .into_iter()
            .filter(|e| !e.file_name().eq_ignore_ascii_case("shared"))
            .map(|e| e.path().join("games/com.mojang"))
            .filter(|dir| dir.is_dir())
            .collect())
    }

    /// The account's `com.mojang` with the newest `options.txt`, if the game was already opened
    /// with any.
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

    /// `com.mojang` with `minecraftWorlds/` and `world_templates/`.
    fn worlds(&self) -> Result<PathBuf> {
        self.account()?.ok_or_else(|| {
            Error::InvalidInput(format!(
                "{} {NO_ACCOUNT}. Open it once, sign in and try again.",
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
    /// `None` if the manifest carries a language key (`pack.name`) instead of a name.
    name: Option<String>,
    version: Version,
    /// The same version with its pre-release, to know which one is higher.
    order: SemVer,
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

/// `pack.name`, `resourcePack.name`…: a key of the language file, not a name.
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

/// Strict JSON from what some real manifests have: `//` and `/* */` comments, a comma after the last
/// item and line breaks inside a text.
fn strict_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', _) if in_string => {
                out.push(c);
                out.extend(chars.next());
            }
            ('/', Some('/')) if !in_string => {
                chars.by_ref().find(|c| *c == '\n');
                out.push('\n');
            }
            ('/', Some('*')) if !in_string => {
                chars.next();
                let mut last = ' ';
                chars
                    .by_ref()
                    .find(|c| std::mem::replace(&mut last, *c) == '*' && *c == '/');
                out.push(' ');
            }
            ('}' | ']', _) if !in_string => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
                out.push(c);
            }
            _ if in_string && c.is_ascii_control() => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            _ => {
                in_string ^= c == '"';
                out.push(c);
            }
        }
    }
    out
}

fn parse_manifest(bytes: &[u8]) -> std::result::Result<Manifest, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8".to_owned())?;
    let v: Value = serde_json::from_str(&strict_json(text.trim_start_matches('\u{feff}')))
        .map_err(|e| format!("not JSON ({e})"))?;
    let header = v.get("header").ok_or("missing header")?;
    let uuid = header
        .get("uuid")
        .and_then(Value::as_str)
        .filter(|u| is_uuid(u))
        .ok_or("missing header.uuid, or it is not a uuid")?;
    let version = parse_version(header.get("version")).ok_or("missing header.version")?;
    let order = header
        .get("version")
        .and_then(Value::as_str)
        .and_then(SemVer::parse)
        .or_else(|| SemVer::parse(&fmt_version(version)))
        .ok_or("missing header.version")?;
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
        order,
        kind,
        deps,
    })
}

/// Name for a folder: no separators or odd signs, and short.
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

// --------------------------------------------------------------------------------
// What is on disk
// --------------------------------------------------------------------------------

/// A folder of `behavior_packs/`, `resource_packs/`, `skin_packs/` or `world_templates/`.
struct PackEntry {
    kind: ContentType,
    folder: String,
    path: PathBuf,
    /// `None` if there is no readable manifest.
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

/// Header of Marketplace's encrypted `contents.json`.
const MARKETPLACE_HEADER: [u8; 8] = [0, 0, 0, 0, 0xFC, 0xB9, 0xCF, 0x9B];

/// There is a `contents.json` and it cannot be read: it is Marketplace's encrypted one. One
/// in plain JSON (like that of the Mojang packs or bedrock-samples) does not count.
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

/// First line of `levelname.txt`.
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

/// The array of `world_*_packs.json`; empty if it does not exist. If it exists and is not an
/// array, error.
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

/// uuids (lowercase) of the active packs of a world. What cannot be read counts as empty: it
/// is for listing.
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

/// The world by its folder (`minecraftWorlds/<carpeta>` or just `<carpeta>`) or by its name.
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

/// Adds or removes a pack from the world's list. It keeps everything else. A file that is
/// not a list gives an error and is not touched.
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

/// Activates the packs with those uuids in the world, and their dependencies if they are
/// installed. Returns the ids of what was activated.
fn activate(packs: &Path, world: &Path, uuids: &[String]) -> Result<Vec<String>> {
    // Before writing anything, both lists must be readable.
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

const STAGING: &str = ".shard-import-";

/// Temporary folder next to the destination; it deletes itself. The folder that holds it has a
/// locked file, which tells the sweep that it is in use.
pub(super) struct Staging(pub(super) PathBuf, Option<std::fs::File>);

impl Staging {
    pub(super) fn new(root: &Path) -> Result<Self> {
        sweep_imports(root);
        let outer = root.join(format!("{STAGING}{:08x}", fastrand::u32(..)));
        // Apart from the locked file: Windows does not move a folder with an open file inside.
        let path = outer.join("in");
        std::fs::create_dir_all(&path).map_err(|e| Error::io(&path, e))?;
        let lock = outer.join(IMPORT_STAGING_LOCK);
        let file = std::fs::File::create(&lock).map_err(|e| Error::io(&lock, e))?;
        // On a disk without locks the sweep cannot take it either, and leaves the folder.
        if let Err(e) = file.try_lock() {
            tracing::warn!(error = %e, "could not lock the staging folder");
        }
        Ok(Self(path, Some(file)))
    }
}

/// Deletes from `root` what an import that was killed more than a day ago left.
pub(crate) fn sweep_imports(root: &Path) {
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let created = e.metadata().ok().and_then(|m| mtime_secs(&m));
        if e.file_name().to_string_lossy().starts_with(STAGING)
            && created.is_some_and(|t| is_stale_staging(&e.path(), t, now_secs()))
        {
            let _ = remove_any(&e.path());
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(file) = self.1.take() {
            let _ = file.unlock();
        }
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap_or(&self.0));
    }
}

struct Ctx<'a> {
    dirs: &'a ContentDirs,
    budget: ZipBudget,
    report: ImportReport,
    /// uuids of the packs that stay installed (new or already there), to activate them.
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

    /// This pack stays installed: it will be activated if a world was requested.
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

/// Names of the entries, with `/` also where the zip has `\` (Windows PowerShell writes it), which
/// is how they are extracted.
fn zip_names(path: &Path) -> Result<Vec<String>> {
    let file = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    let zip = zip::ZipArchive::new(file)
        .map_err(|e| Error::InvalidInput(format!("{} is not a valid zip: {e}", path.display())))?;
    zip.file_names()
        .map(|n| n.map(|n| n.replace('\\', "/")))
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| Error::InvalidInput(format!("{} is not a valid zip: {e}", path.display())))
}

/// The zip has a world: a folder, at any depth, with `level.dat` and `db/`.
fn has_world(names: &[String]) -> bool {
    let with_db: HashSet<&str> = names
        .iter()
        .flat_map(|n| n.match_indices("db/").map(|(i, _)| &n[..i]))
        .collect();
    names
        .iter()
        .filter_map(|n| n.strip_suffix("level.dat"))
        .any(|folder| with_db.contains(folder))
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "content".into())
}

fn import_archive(ctx: &mut Ctx, path: &Path, depth: usize) -> Result<()> {
    let root = if has_world(&zip_names(path)?) {
        ctx.dirs.worlds()?
    } else {
        ctx.dirs.packs()
    };
    let stem = file_stem(path);
    std::fs::create_dir_all(&root).map_err(|e| Error::io(&root, e))?;
    let staging = Staging::new(&root)?;
    extract_zip_capped(path, &staging.0, &mut ctx.budget)?;
    // The packs inside a world stay in it; the others are for the whole game.
    let mut worlds = Vec::new();
    find_worlds(&staging.0, 0, &mut worlds)?;
    for (i, world) in worlds.iter_mut().enumerate() {
        let apart = staging.0.with_file_name(format!("world{i}"));
        std::fs::rename(&*world, &apart).map_err(|e| Error::io(&*world, e))?;
        *world = apart;
    }
    import_extracted(ctx, &staging.0, &stem, depth)?;
    for world in worlds {
        let name = level_name(&world).unwrap_or_else(|| stem.clone());
        let installed = install_world(ctx, path, &world, &stem);
        skip_failed(ctx, &name, installed)?;
    }
    Ok(())
}

/// What cannot be installed is told with the rest of the file, which goes on: with only an error,
/// the person imports the file again and has twice the worlds that were installed.
fn skip_failed(ctx: &mut Ctx, name: &str, result: Result<()>) -> Result<()> {
    match result {
        Err(Error::InvalidInput(why)) => ctx.skip(name, why, false),
        Err(e) if !ctx.report.installed.is_empty() => ctx.skip(name, e.to_string(), false),
        other => return other,
    }
    Ok(())
}

/// A new world id, like the game's: 12 characters `[A-Za-z0-9]`.
fn new_world_id(dir: &Path) -> String {
    loop {
        let id: String = (0..12).map(|_| fastrand::alphanumeric()).collect();
        if !dir.join(&id).exists() {
            return id;
        }
    }
}

/// Installs the world, or the template, of the extracted folder `world`.
fn install_world(ctx: &mut Ctx, path: &Path, world: &Path, stem: &str) -> Result<()> {
    let root = ctx.dirs.worlds()?;
    let manifest = std::fs::read(world.join("manifest.json"))
        .ok()
        .and_then(|b| parse_manifest(&b).ok());
    let template = has_ext(path, "mctemplate")
        || manifest
            .as_ref()
            .is_some_and(|m| m.kind == ContentType::WorldTemplate);
    let level = level_name(world);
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
        return place(ctx, &sub, ContentType::WorldTemplate, &m, &name, world);
    }
    let sub = root.join(WORLDS);
    std::fs::create_dir_all(&sub).map_err(|e| Error::io(&sub, e))?;
    let id = new_world_id(&sub);
    std::fs::rename(world, sub.join(&id)).map_err(|e| Error::io(world, e))?;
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

/// Folders with a world.
fn find_worlds(dir: &Path, depth: usize, worlds: &mut Vec<PathBuf>) -> Result<()> {
    if dir.join("level.dat").is_file() && dir.join("db").is_dir() {
        worlds.push(dir.to_owned());
        return Ok(());
    }
    if depth >= MAX_WALK_DEPTH {
        return Ok(());
    }
    for entry in read_dir_sorted(dir)? {
        let kind = entry.file_type().map_err(|e| Error::io(entry.path(), e))?;
        if kind.is_dir() && entry.file_name() != "__MACOSX" {
            find_worlds(&entry.path(), depth + 1, worlds)?;
        }
    }
    Ok(())
}

/// Folders with `manifest.json` (or with Marketplace's encrypted `contents.json`) and nested
/// files.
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

/// Installs the packs in the extracted folder `root`, also those in nested files.
fn import_extracted(ctx: &mut Ctx, root: &Path, stem: &str, depth: usize) -> Result<()> {
    let (mut packs, mut archives) = (Vec::new(), Vec::new());
    find_candidates(root, 0, &mut packs, &mut archives)?;
    for dir in packs {
        let fallback = if dir == root {
            stem.to_owned()
        } else {
            dir.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| stem.to_owned())
        };
        let installed = install_pack(ctx, &dir, &fallback);
        skip_failed(ctx, &fallback, installed)?;
    }
    import_nested(ctx, archives, depth)
}

fn import_nested(ctx: &mut Ctx, archives: Vec<PathBuf>, depth: usize) -> Result<()> {
    for archive in archives {
        let name = archive
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if depth + 1 > MAX_NESTING {
            ctx.skip(&name, "It is nested inside too many archives.", false);
            continue;
        }
        let imported = import_archive(ctx, &archive, depth + 1);
        skip_failed(ctx, &name, imported)?;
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

/// Moves `staged` to `<sub>/<nombre>_<uuid8>`. If one with the same uuid already exists, it
/// replaces it with a higher version; with the same or a lower one it touches nothing.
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
        && m.order <= old.order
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

/// After replacing a pack, the worlds where it was already active, of any account, move to the new
/// version (the previous one is no longer on disk). What cannot be read or written is left as it is.
fn bump_in_worlds(dirs: &ContentDirs, kind: ContentType, m: &Manifest) {
    if !kind.activable() {
        return;
    }
    let accounts = dirs.accounts().unwrap_or_default();
    for w in accounts.iter().flat_map(|a| scan_worlds(a)).flatten() {
        let listed = read_world_json(&world_json_path(&w.path, kind)).is_ok_and(|list| {
            list.iter()
                .any(|e| pack_id_of(e).is_some_and(|p| p.eq_ignore_ascii_case(&m.uuid)))
        });
        if listed {
            let _ = set_pack_active(&w.path, kind, &m.uuid, m.version, true);
        }
    }
}

/// Moves a pack's folder out of the way with a hidden name next to it, where it is not listed: all
/// of it or nothing (Windows does not move a folder with an open file inside).
fn park(dir: &Path) -> Result<PathBuf> {
    let parked = dir.with_file_name(format!(".shard-old-{:08x}", fastrand::u32(..)));
    std::fs::rename(dir, &parked).map_err(|e| Error::io(dir, e))?;
    Ok(parked)
}

/// Swaps `old` for `staged` (which ends up in `dest`); if it cannot be done, `old` stays as
/// it was.
fn replace_dir(staged: &Path, dest: &Path, old: &Path) -> Result<()> {
    let parked = park(old)?;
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
    // The world is resolved before installing: if it does not exist, nothing is touched.
    let target = match world {
        Some(q) => {
            let w = resolve_world(&dirs.worlds()?, q)?;
            // And its pack lists must be readable, so as not to install and then fail on
            // activation.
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
    // Deleted in place, a failure halfway would leave a pack without its manifest, which counts as
    // Marketplace and can be neither removed nor installed again. If it cannot be moved, or the
    // list of a world cannot be written, the pack stays.
    let parked = park(&path)?;
    if let Some(uuid) = &item.uuid
        && item.kind.activable()
        && let Err(e) = turn_off_everywhere(dirs, uuid)
    {
        let _ = std::fs::rename(&parked, &path);
        return Err(e);
    }
    if let Err(e) = std::fs::remove_dir_all(&parked) {
        tracing::warn!(error = %e, path = %parked.display(), "could not delete all of a removed pack");
    }
    Ok(item)
}

/// Removes the pack from the worlds of every account, or from none if one cannot be written. What
/// cannot be read is left as it is.
fn turn_off_everywhere(dirs: &ContentDirs, uuid: &str) -> Result<()> {
    let mut worlds = Vec::new();
    for account in dirs.accounts()? {
        worlds.extend(scan_worlds(&account)?);
    }
    let mut before: Vec<(PathBuf, Vec<Value>)> = Vec::new();
    for w in worlds {
        for kind in [ContentType::BehaviorPack, ContentType::ResourcePack] {
            let json = world_json_path(&w.path, kind);
            if let Ok(list) = read_world_json(&json)
                && list
                    .iter()
                    .any(|e| pack_id_of(e).is_some_and(|p| p.eq_ignore_ascii_case(uuid)))
            {
                let keep: Vec<&Value> = list
                    .iter()
                    .filter(|e| !pack_id_of(e).is_some_and(|p| p.eq_ignore_ascii_case(uuid)))
                    .collect();
                if let Err(e) = write_json_std(&json, &keep) {
                    for (json, list) in &before {
                        if let Err(e) = write_json_std(json, list) {
                            tracing::warn!(error = %e, path = %json.display(), "could not turn a pack on again");
                        }
                    }
                    return Err(e);
                }
                before.push((json, list));
            }
        }
    }
    Ok(())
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
        // When the entry is removed the version is not used.
        set_pack_active(&target.path, item.kind, &uuid, [0; 3], false)?;
    }
    find_item(dirs, file)
}

// ---------------------------------------------------------------------------------------------
// Fachada
// ---------------------------------------------------------------------------------------------

impl Core {
    /// The instance's engine folders, or why that is not possible.
    pub(super) async fn bedrock_content_dirs(
        &self,
        host: &Host,
        instance: &Instance,
    ) -> Result<ContentDirs> {
        let engine = engine_of(&instance.game)?;
        if !engine.available_on(host.os) {
            return Err(Error::InvalidInput(format!("{engine} {OTHER_SYSTEM}")));
        }
        let detected = host::detect(engine, host).await;
        host::content_dirs(engine, host, detected.as_ref(), instance).await
    }

    /// Fails with `instance_running` if a game that a Shard opened is on the instance's packs and
    /// worlds: its own or, in BedrockOnLinux, one of any of its instances. They all share a prefix,
    /// and one with `latest` may have opened either channel (the build the engine had selected).
    pub(super) async fn ensure_bedrock_stopped(&self, instance: &Instance) -> Result<()> {
        self.ensure_instance_stopped(&instance.id).await?;
        let on_linux =
            |i: &Instance| engine_of(&i.game).is_ok_and(|e| e == EngineId::BedrockOnLinux);
        if !on_linux(instance) {
            return Ok(());
        }
        let mut open = self.ids_vigilados().await;
        open.extend(self.external_running_instances().await?);
        for id in open {
            let other = self.get_instance(&id).await;
            if other.is_ok_and(|i| on_linux(&i)) {
                return Err(Error::InstanceRunning(id));
            }
        }
        Ok(())
    }

    /// The turn to change the engines' packs and worlds, in this process and between processes: the
    /// lists of a world are read, changed and written whole. It waits for as long as the other
    /// change takes: a big world has no known limit.
    async fn bedrock_content_turn(&self) -> Option<File> {
        take_turn(self.paths().root(), "bedrock-content", None)
            .await
            .unwrap_or(None)
    }

    /// Is the engine's data folder missing? In a new instance it is not there until the game is
    /// opened once, and meanwhile listing, importing and installing fail with `invalid_input`.
    /// `false` if the engine does not work on this system or does not allow installing (its
    /// error is a different one).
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
        let folder = host::data_folder(engine, host, detected.as_ref(), instance).await;
        Ok(folder.is_none())
    }

    /// Installs a `.mcpack`, `.mcaddon`, `.mcworld`, `.mctemplate` or `.zip` (also one just
    /// downloaded). With `world`, it leaves the packs active in that world (its folder or its
    /// name). With the game open it fails (`instance_running`) if Shard can tell.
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
        let turn = self.bedrock_content_turn().await;
        self.ensure_bedrock_stopped(instance).await?;
        let (path, world) = (path.to_owned(), world.map(str::to_owned));
        blocking(move || {
            let _turn = turn;
            import_sync(&dirs, &path, world.as_deref())
        })
        .await
    }

    /// Packs, worlds and templates of the instance's engine.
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

    /// Deletes a pack (or a template) by its id from `bedrock_list_content` and removes it from
    /// the worlds where it was active. Worlds and Marketplace items are not deleted.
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
        let turn = self.bedrock_content_turn().await;
        self.ensure_bedrock_stopped(instance).await?;
        let file = file.to_owned();
        blocking(move || {
            let _turn = turn;
            remove_sync(&dirs, &file)
        })
        .await
    }

    /// Activates or deactivates a pack in a world (its folder or its name). On activating, it
    /// also activates its installed dependencies.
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
        let turn = self.bedrock_content_turn().await;
        self.ensure_bedrock_stopped(instance).await?;
        let (file, world) = (file.to_owned(), world.to_owned());
        blocking(move || {
            let _turn = turn;
            set_active_sync(&dirs, &file, &world, enabled)
        })
        .await
    }
}

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
