//! Already installed content: list, enable/disable and remove.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::types::ContentKind;
use super::{Content, SOURCE_UNKNOWN, horizon, load_index, update_index};
use crate::doctor::{SHADER_SETTINGS, shader_line, shader_of_line};
use crate::fsutil::{blocking, copy_whole};
use crate::instance::LoaderKind;
use crate::paths::{safe_join, single_segment};
use crate::world::{
    DISABLED_DIR as DATAPACK_DISABLED_DIR, datapack_disabled_paths, datapack_off, lower_zip,
    move_datapack,
};
use crate::{Error, Result};

pub(super) const DISABLED_SUFFIX: &str = ".disabled";

/// Un archivo de contenido de la instancia, mezcla de disco y `content.json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledContent {
    pub kind: ContentKind,
    /// Name without `.disabled`; for datapacks, `<mundo>/<archivo>` (a folder `x.disabled` or
    /// what is in `.disabled/` goes as it is).
    pub file: String,
    /// Estado real en disco (manda sobre `content.json`).
    pub enabled: bool,
    /// `modrinth`, `curseforge`, `horizon` o `unknown`.
    pub source: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub version_id: Option<String>,
    pub version_number: Option<String>,
    pub sha1: Option<String>,
    pub url: Option<String>,
    pub size: u64,
    pub is_dir: bool,
    /// It is in `content.json`.
    pub tracked: bool,
    pub world: Option<String>,
}

/// Path of an entry's active file (without `.disabled`). A `.hmod` mod belongs to Horizon
/// and lives in `horizon-mods/`, not in `mods/`.
pub(crate) fn content_path(game_dir: &Path, kind: ContentKind, file: &str) -> Result<PathBuf> {
    match kind {
        ContentKind::Mod if is_hmod(file) => safe_join(&game_dir.join(horizon::MODS_DIR), file),
        ContentKind::Datapack => {
            let (world, name) = file
                .split_once('/')
                .ok_or_else(|| Error::InvalidPath(format!("datapack without a world: {file:?}")))?;
            Ok(game_dir
                .join("saves")
                .join(single_segment(world)?)
                .join("datapacks")
                .join(single_segment(name)?))
        }
        ContentKind::Modpack => Err(Error::InvalidInput(
            "a modpack is not a content file".into(),
        )),
        other => {
            let folder = other.folder().expect("has a folder");
            safe_join(&game_dir.join(folder), file)
        }
    }
}

/// Is it a Horizon mod (`.hmod`)? It is activated in `horizon-mods.txt`, not by renaming
/// it. Like Horizon, the extension is case-sensitive: an `X.HMOD` is not loaded and is not a
/// `.hmod`.
pub(crate) fn is_hmod(file: &str) -> bool {
    file.ends_with(".hmod")
}

pub(crate) fn disabled_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(DISABLED_SUFFIX);
    path.with_file_name(name)
}

/// Where `active` may be disabled; the first is where it gets disabled. Datapacks go to
/// `datapacks/.disabled/`, as in Worlds: Minecraft loads a folder `<nombre>.disabled`, so
/// that form is not written.
pub(crate) fn disabled_paths(kind: ContentKind, active: &Path) -> Vec<PathBuf> {
    match (kind, active.parent(), active.file_name()) {
        (ContentKind::Datapack, Some(packs), Some(name)) => {
            datapack_disabled_paths(packs, name).to_vec()
        }
        _ => vec![disabled_path(active)],
    }
}

/// Where the disabled copy `off` goes back to: the inverse of [`disabled_paths`].
fn enabled_path(kind: ContentKind, off: &Path) -> PathBuf {
    match (off.parent(), off.file_name()) {
        (Some(dir), Some(name))
            if kind == ContentKind::Datapack && dir.ends_with(DATAPACK_DISABLED_DIR) =>
        {
            dir.with_file_name(name)
        }
        _ => off.with_extension(""),
    }
}

/// The disabled copy of `active` that is on disk, if there is one.
pub(crate) fn existing_off(kind: ContentKind, active: &Path) -> Option<PathBuf> {
    match (kind, active.parent(), active.file_name()) {
        (ContentKind::Datapack, Some(packs), Some(name)) => datapack_off(packs, name),
        _ => Some(disabled_path(active)).filter(|p| p.symlink_metadata().is_ok()),
    }
}

/// Finds in `game_dir` the file that the list shows as `path`: a name that is not UTF-8 is shown
/// with a `�` for what cannot be read, so it is not the one on disk. If two are shown the same,
/// there is no telling which one it is. What is not found stays as it is.
fn real_path(game_dir: &Path, path: PathBuf) -> Result<PathBuf> {
    let Ok(shown) = path.strip_prefix(game_dir) else {
        return Ok(path);
    };
    let mut real = game_dir.to_path_buf();
    for part in shown {
        let name = part.to_string_lossy();
        if !name.contains(char::REPLACEMENT_CHARACTER) {
            real.push(part);
            continue;
        }
        let mut same = std::fs::read_dir(&real)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| n.to_string_lossy() == name);
        match (same.next(), same.next()) {
            (Some(found), None) => real.push(found),
            (None, _) => return Ok(path),
            _ => {
                return Err(Error::InvalidInput(format!(
                    "several files show up as {}: rename one of them first",
                    real.join(part).display()
                )));
            }
        }
    }
    Ok(real)
}

/// Real path on disk depending on whether it is active or not. A disabled datapack may be in
/// two places: whichever exists is used.
pub(crate) fn disk_path(
    game_dir: &Path,
    kind: ContentKind,
    file: &str,
    enabled: bool,
) -> Result<PathBuf> {
    let p = content_path(game_dir, kind, file)?;
    if enabled {
        return real_path(game_dir, p);
    }
    let mut off = disabled_paths(kind, &p);
    for shown in &off {
        let real = real_path(game_dir, shown.clone())?;
        if real != *shown && real.symlink_metadata().is_ok() {
            return Ok(real);
        }
    }
    Ok(existing_off(kind, &p).unwrap_or_else(|| off.swap_remove(0)))
}

/// Folder entry: is it content? Returns the base name and whether it is active.
/// `off`: the folder is `datapacks/.disabled/` and everything in it is disabled.
pub(super) fn classify(
    kind: ContentKind,
    name: &str,
    is_dir: bool,
    off: bool,
) -> Option<(String, bool)> {
    if name.starts_with('.') || name.ends_with(".part") {
        return None;
    }
    // Datapacks: Minecraft loads a folder `x.disabled`, and in `.disabled/` everything goes
    // with the name it has on disk.
    let literal = kind == ContentKind::Datapack && (is_dir || off);
    let (base, enabled) = match name.strip_suffix(DISABLED_SUFFIX) {
        Some(b) if !literal => (b, false),
        _ => (name, !off),
    };
    let ext = Path::new(base)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let ok = match kind {
        ContentKind::Mod => !is_dir && matches!(ext.as_deref(), Some("jar" | "zip" | "litemod")),
        ContentKind::ResourcePack | ContentKind::Datapack => {
            is_dir || ext.as_deref() == Some("zip")
        }
        // `.hshader`: shader packs de Horizon.
        ContentKind::Shader => is_dir || matches!(ext.as_deref(), Some("zip" | "hshader")),
        ContentKind::Modpack => false,
    };
    ok.then(|| (base.to_owned(), enabled))
}

struct DiskEntry {
    kind: ContentKind,
    file: String,
    enabled: bool,
    size: u64,
    is_dir: bool,
    world: Option<String>,
}

/// What has been scanned so far, with an index by (type, file) for duplicates.
#[derive(Default)]
struct Scan {
    out: Vec<DiskEntry>,
    pos: HashMap<(&'static str, String), usize>,
}

/// `off`: as in [`classify`].
fn scan_dir(
    dir: &Path,
    kind: ContentKind,
    world: Option<&str>,
    off: bool,
    scan: &mut Scan,
) -> Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        // A `datapacks/.disabled` that cannot be read (a file, no permission) does not bring down
        // the whole instance's list: it counts as empty.
        Err(_) if off => return Ok(()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // It follows symbolic links, as before (`metadata` and not `symlink_metadata`).
        let meta = match entry.file_type() {
            Ok(t) if !t.is_symlink() => entry.metadata(),
            _ => std::fs::metadata(entry.path()),
        };
        let Ok(meta) = meta else {
            continue;
        };
        let Some((base, enabled)) = classify(kind, &name, meta.is_dir(), off) else {
            continue;
        };
        let file = match world {
            Some(w) => format!("{w}/{base}"),
            None => base,
        };
        let size = if meta.is_dir() { 0 } else { meta.len() };
        // `a.jar` and `a.jar.disabled` at the same time: the active one stays.
        match scan.pos.entry((kind.as_str(), file)) {
            Entry::Occupied(o) => {
                let prev = &mut scan.out[*o.get()];
                if enabled && !prev.enabled {
                    prev.enabled = true;
                    prev.size = size;
                    prev.is_dir = meta.is_dir();
                }
            }
            Entry::Vacant(v) => {
                let file = v.key().1.clone();
                v.insert(scan.out.len());
                scan.out.push(DiskEntry {
                    kind,
                    file,
                    enabled,
                    size,
                    is_dir: meta.is_dir(),
                    world: world.map(str::to_owned),
                });
            }
        }
    }
    Ok(())
}

/// A single jump to the blocking pool for the whole scan (before, one per file).
/// `horizon`: the instance is a Horizon one and its `.hmod` files are looked at too.
async fn scan_disk(game_dir: &Path, horizon: bool) -> Result<Vec<DiskEntry>> {
    let game_dir = game_dir.to_path_buf();
    blocking(move || scan_disk_sync(&game_dir, horizon)).await
}

/// The `<id>.hmod` files of `horizon-mods/`, as mods. On disk they are always "active": what
/// turns them on is `horizon-mods.txt` (see `Content::list`). Folders (Java mods ported by
/// the Horizon launcher) and hidden ones (`.horizon-mod-data/`, half-done downloads) do not
/// count.
fn scan_hmods(dir: &Path, scan: &mut Scan) -> Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !is_hmod(&name) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        scan.pos
            .insert((ContentKind::Mod.as_str(), name.clone()), scan.out.len());
        scan.out.push(DiskEntry {
            kind: ContentKind::Mod,
            file: name,
            enabled: true,
            size: meta.len(),
            is_dir: false,
            world: None,
        });
    }
    Ok(())
}

fn scan_disk_sync(game_dir: &Path, horizon: bool) -> Result<Vec<DiskEntry>> {
    let mut scan = Scan::default();
    if horizon {
        scan_hmods(&game_dir.join(horizon::MODS_DIR), &mut scan)?;
    }
    for kind in [
        ContentKind::Mod,
        ContentKind::ResourcePack,
        ContentKind::Shader,
    ] {
        let dir = game_dir.join(kind.folder().expect("has a folder"));
        scan_dir(&dir, kind, None, false, &mut scan)?;
    }
    let saves = game_dir.join("saves");
    if let Ok(worlds) = std::fs::read_dir(&saves) {
        for w in worlds {
            let Ok(w) = w else { break };
            let name = w.file_name().to_string_lossy().into_owned();
            if single_segment(&name).is_err() || !w.path().is_dir() {
                continue;
            }
            let dir = w.path().join("datapacks");
            // `.disabled/` first: between two disabled copies that one wins, as in `disk_path`.
            let off = dir.join(DATAPACK_DISABLED_DIR);
            scan_dir(&off, ContentKind::Datapack, Some(&name), true, &mut scan)?;
            scan_dir(&dir, ContentKind::Datapack, Some(&name), false, &mut scan)?;
        }
    }
    Ok(scan.out)
}

/// Looks for `query` (with or without `.disabled`, with or without a `tipo/` prefix) in the
/// list. First as it is: a datapack may be called `x.disabled`.
pub(crate) fn resolve_one<'a>(
    list: &'a [InstalledContent],
    query: &str,
) -> Result<&'a InstalledContent> {
    let find = |q: &str| -> Vec<_> {
        list.iter()
            .filter(|c| c.file == q || format!("{}/{}", c.kind.as_str(), c.file) == q)
            .collect()
    };
    let mut found = find(query);
    if let (true, Some(base)) = (found.is_empty(), query.strip_suffix(DISABLED_SUFFIX)) {
        found = find(base);
    }
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(Error::InvalidInput(format!(
            "no content named '{query}' in the instance"
        ))),
        several => {
            let names: Vec<_> = several
                .iter()
                .map(|c| format!("{}/{}", c.kind.as_str(), c.file))
                .collect();
            Err(Error::InvalidInput(format!(
                "'{query}' is ambiguous: it could be {}",
                names.join(", ")
            )))
        }
    }
}

/// If the game's settings choose the shader or resource pack `old`, they choose `new` instead,
/// in the same place. The rest of each file stays as it was.
pub(super) async fn follow_pack_choice(
    game_dir: &Path,
    kind: ContentKind,
    old: &str,
    new: &str,
) -> Result<()> {
    let files: &[&str] = match kind {
        ContentKind::Shader => &SHADER_SETTINGS,
        ContentKind::ResourcePack => &["options.txt"],
        _ => return Ok(()),
    };
    for file in files {
        let path = game_dir.join(file);
        let Ok(text) = tokio::fs::read_to_string(&path).await else {
            continue;
        };
        let mut changed = false;
        let mut out = String::with_capacity(text.len());
        for full in text.split_inclusive('\n') {
            let line = full.trim_end_matches(['\r', '\n']);
            let followed = match kind {
                ContentKind::Shader => {
                    (shader_of_line(line).as_deref() == Some(old)).then(|| shader_line(new))
                }
                _ => follow_in_pack_list(line, old, new),
            };
            changed |= followed.is_some();
            out.push_str(followed.as_deref().unwrap_or(line));
            out.push_str(&full[line.len()..]);
        }
        if changed {
            // If it is a link (settings shared by several instances), the file it leads to is
            // written.
            let path = tokio::fs::canonicalize(&path).await.unwrap_or(path);
            crate::fsutil::write_atomic(&path, out.as_bytes()).await?;
        }
    }
    Ok(())
}

/// Iris, Oculus and OptiFine keep the options of a shader in `<its file>.txt`: those of `old` are
/// now of `new`, unless it already has its own. If they cannot be renamed, returns what to say.
pub(super) async fn follow_shader_options(game_dir: &Path, old: &str, new: &str) -> Option<String> {
    let path = |pack: &str| game_dir.join("shaderpacks").join(format!("{pack}.txt"));
    let (from, to) = (path(old), path(new));
    if tokio::fs::symlink_metadata(&to).await.is_ok() {
        return None;
    }
    let e = tokio::fs::rename(&from, &to).await.err()?;
    (e.kind() != std::io::ErrorKind::NotFound).then(|| {
        format!("{new}: its options could not follow it, they are still in {old}.txt ({e})")
    })
}

/// The line of `options.txt` with `new` instead of `old`, if it is a list of packs that has it.
/// The game writes `file/<name>`, and only `<name>` up to 1.12.
fn follow_in_pack_list(line: &str, old: &str, new: &str) -> Option<String> {
    let (key, list) = line.split_once(':')?;
    if !matches!(key, "resourcePacks" | "incompatibleResourcePacks") {
        return None;
    }
    let mut packs: Vec<String> = serde_json::from_str(list).ok()?;
    let mut changed = false;
    for pack in &mut packs {
        let prefix = if pack.starts_with("file/") {
            "file/"
        } else {
            ""
        };
        if pack[prefix.len()..] == *old {
            *pack = format!("{prefix}{new}");
            changed = true;
        }
    }
    changed.then(|| format!("{key}:{}", serde_json::json!(packs)))
}

impl Content {
    /// Files of `mods/`, `resourcepacks/`, `shaderpacks/` and the datapacks of each world, with
    /// the provenance from `content.json` when there is one.
    ///
    /// In Horizon also the `.hmod` files of `horizon-mods/`. There "active" is, for shaders,
    /// only the chosen one and, for mods, whatever `horizon-mods.txt` turns on: it is for
    /// display. Whoever looks for the file on disk uses [`Content::list_disk`].
    pub async fn list(&self, instance: &str) -> Result<Vec<InstalledContent>> {
        let inst = self.core.find_instance(instance).await?;
        let mut out = self.list_disk(&inst.id).await?;
        if inst.game.loader == LoaderKind::Horizon {
            // Horizon loads a single shader: the one chosen in horizon-graphics.txt.
            let picked = self.core.horizon_shader(&inst).await?;
            for c in out.iter_mut().filter(|c| c.kind == ContentKind::Shader) {
                c.enabled = c.enabled && picked.as_deref() == Some(c.file.as_str());
            }
            let game_dir = self.core.instance_game_dir(&inst.id)?;
            let mods = horizon::read_mod_list(&game_dir).await?;
            for c in out
                .iter_mut()
                .filter(|c| c.kind == ContentKind::Mod && is_hmod(&c.file))
            {
                // Without a valid id, Horizon does not know how to turn it on.
                c.enabled = horizon::hmod_mod_id(&game_dir, &c.file)
                    .await
                    .is_some_and(|id| horizon::mod_on(&mods, &id));
            }
        }
        Ok(out)
    }

    /// Like [`Content::list`], but `enabled` is the file's real state on disk (with `x.zip`
    /// active or `x.zip.disabled`), also in Horizon. It is what to use to reach the file with
    /// `disk_path`.
    pub(crate) async fn list_disk(&self, instance: &str) -> Result<Vec<InstalledContent>> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let index = load_index(&self.index_path(&inst.id)?).await?;
        let disk = scan_disk(&game_dir, inst.game.loader == LoaderKind::Horizon).await?;
        // First entry by (type, file), like `ContentIndex::find`, without walking the list for each
        // file.
        let mut by_file: HashMap<(&str, &str), &super::ContentFile> =
            HashMap::with_capacity(index.files.len());
        for f in &index.files {
            by_file
                .entry((f.kind.as_str(), f.file.as_str()))
                .or_insert(f);
        }
        let mut out: Vec<InstalledContent> = disk
            .into_iter()
            .map(|d| {
                let entry = by_file.get(&(d.kind.as_str(), d.file.as_str())).copied();
                InstalledContent {
                    kind: d.kind,
                    enabled: d.enabled,
                    source: entry
                        .map(|e| e.source.clone())
                        .unwrap_or_else(|| SOURCE_UNKNOWN.into()),
                    project_id: entry.and_then(|e| e.project_id.clone()),
                    project_name: entry.and_then(|e| e.project_name.clone()),
                    version_id: entry.and_then(|e| e.version_id.clone()),
                    version_number: entry.and_then(|e| e.version_number.clone()),
                    sha1: entry.and_then(|e| e.sha1.clone()),
                    url: entry.and_then(|e| e.url.clone()),
                    size: d.size,
                    is_dir: d.is_dir,
                    tracked: entry.is_some(),
                    world: d.world,
                    file: d.file,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            (a.kind.as_str(), a.file.to_lowercase()).cmp(&(b.kind.as_str(), b.file.to_lowercase()))
        });
        Ok(out)
    }

    /// The content file with that name (or `tipo/nombre`).
    pub async fn find(&self, instance: &str, file: &str) -> Result<InstalledContent> {
        let list = self.list(instance).await?;
        resolve_one(&list, file).cloned()
    }

    /// Copies a local file (`.zip`, `.hshader`) to the folder of its type.
    /// Without `kind`, `.hshader` is a shader and `.zip` a resource pack.
    pub async fn add_file(
        &self,
        instance: &str,
        source: &Path,
        kind: Option<ContentKind>,
    ) -> Result<InstalledContent> {
        let inst = self.core.find_instance(instance).await?;
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::InvalidPath(format!("invalid name: {}", source.display())))?;
        let name = lower_zip(single_segment(name)?);
        let kind = match kind {
            Some(k) => k,
            None if name.to_ascii_lowercase().ends_with(".hshader") => ContentKind::Shader,
            None => ContentKind::ResourcePack,
        };
        if !matches!(
            kind,
            ContentKind::ResourcePack | ContentKind::Shader | ContentKind::Mod
        ) || classify(kind, &name, false, false).is_none_or(|(_, enabled)| !enabled)
        {
            return Err(Error::InvalidInput(format!(
                "{name} is not a {} file",
                kind.as_str()
            )));
        }
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let dest = content_path(&game_dir, kind, &name)?;
        for p in [&dest, &disabled_path(&dest)] {
            if tokio::fs::try_exists(p).await.unwrap_or(false) {
                return Err(Error::AlreadyExists(format!("{name} already exists")));
            }
        }
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| Error::io(dir, e))?;
        }
        let from = source.to_path_buf();
        blocking(move || copy_whole(&from, &dest).map_err(|e| Error::io(&from, e))).await?;
        self.forget(&inst.id, kind, &name).await?;
        let list = self.list(&inst.id).await?;
        Ok(resolve_one(&list, &format!("{}/{name}", kind.as_str()))?.clone())
    }

    /// Removes the `content.json` entry that a deleted file left behind: another file added by
    /// hand with its name is not that project.
    pub(crate) async fn forget(&self, instance: &str, kind: ContentKind, file: &str) -> Result<()> {
        update_index(self, instance, |idx| {
            idx.remove(kind.as_str(), file);
            Ok(())
        })
        .await
    }

    /// Enables or disables a file (`<f>` ↔ `<f>.disabled`). In Horizon, a shader is chosen in
    /// `horizon-graphics.txt` and a `.hmod` is turned on in `horizon-mods.txt`, without moving
    /// the file.
    ///
    /// A deliberate exception to the invariant «backup before touching `mods/`»: it makes no
    /// backup and does not require the game to be closed. It is a reversible rename with no data
    /// loss, and it is the most frequent action: a full backup (with worlds, several GB) per
    /// click would fill the disk. Updating, installing and the doctor's fixes, which can lose
    /// data, still do it.
    pub async fn set_enabled(
        &self,
        instance: &str,
        file: &str,
        enabled: bool,
    ) -> Result<InstalledContent> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let list = self.list(&inst.id).await?;
        let mut item = resolve_one(&list, file)?.clone();
        if item.enabled == enabled {
            return Ok(item);
        }
        if inst.game.loader == LoaderKind::Horizon && item.kind == ContentKind::Shader {
            return self
                .set_horizon_shader_enabled(&inst, &game_dir, item, enabled)
                .await;
        }
        // A `.hmod` is not renamed: it is turned on in `horizon-mods.txt`, with the id from its
        // `horizon-mod.toml`.
        if item.kind == ContentKind::Mod && is_hmod(&item.file) {
            let id = horizon::hmod_mod_id(&game_dir, &item.file)
                .await
                .ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "{}: can't tell its mod id (its horizon-mod.toml can't be read and its name is not a valid id), so Horizon can't turn it on or off",
                        item.file
                    ))
                })?;
            horizon::set_mod(&self.core, &game_dir, &id, enabled).await?;
            item.enabled = enabled;
            let name = item.file.clone();
            update_index(self, &inst.id, |idx| {
                if let Some(e) = idx
                    .files
                    .iter_mut()
                    .find(|f| f.kind == "mod" && f.file == name)
                {
                    e.enabled = enabled;
                }
                Ok(())
            })
            .await?;
            return Ok(item);
        }
        // The other path comes from the one on disk, whose name may not be the one shown.
        let from = disk_path(&game_dir, item.kind, &item.file, !enabled)?;
        let (to, taken) = if enabled {
            let to = enabled_path(item.kind, &from);
            let taken = Some(to.clone()).filter(|p| p.symlink_metadata().is_ok());
            (to, taken)
        } else {
            // No other disabled copy: it is neither overwritten nor duplicated.
            let to = disabled_paths(item.kind, &from).swap_remove(0);
            (to, existing_off(item.kind, &from))
        };
        if let Some(p) = taken {
            return Err(Error::AlreadyExists(format!(
                "cannot rename: {} already exists",
                p.display()
            )));
        }
        if let Some(dir) = to.parent() {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| Error::io(dir, e))?;
        }
        if item.kind == ContentKind::Datapack {
            blocking(move || move_datapack(&from, &to).map_err(|e| Error::io(&from, e))).await?;
        } else {
            tokio::fs::rename(&from, &to)
                .await
                .map_err(|e| Error::io(&from, e))?;
        }
        item.enabled = enabled;
        let (kind, name) = (item.kind.as_str(), item.file.clone());
        update_index(self, &inst.id, |idx| {
            if let Some(e) = idx
                .files
                .iter_mut()
                .find(|f| f.kind == kind && f.file == name)
            {
                e.enabled = enabled;
            }
            Ok(())
        })
        .await?;
        Ok(item)
    }

    /// Horizon: activating a shader is choosing it (and taking it out of `.disabled` if
    /// needed); disabling it leaves the instance without a shader.
    async fn set_horizon_shader_enabled(
        &self,
        inst: &crate::instance::Instance,
        game_dir: &Path,
        mut item: InstalledContent,
        enabled: bool,
    ) -> Result<InstalledContent> {
        if enabled {
            let active = content_path(game_dir, item.kind, &item.file)?;
            let disabled = disabled_path(&active);
            if !tokio::fs::try_exists(&active).await.unwrap_or(false)
                && tokio::fs::try_exists(&disabled).await.unwrap_or(false)
            {
                tokio::fs::rename(&disabled, &active)
                    .await
                    .map_err(|e| Error::io(&disabled, e))?;
            }
            self.core.set_horizon_shader(inst, Some(&item.file)).await?;
        } else {
            self.core.set_horizon_shader(inst, None).await?;
        }
        item.enabled = enabled;
        Ok(item)
    }

    /// Horizon: if the shader chosen in `horizon-graphics.txt` is `viejo` and that file stops
    /// existing under that name, the choice becomes `nuevo` (`None`: none). It is the only thing
    /// that keeps the choice consistent when removing or updating a shader; it does nothing with
    /// other types, other loaders or if `viejo` is not the chosen one.
    pub(crate) async fn follow_horizon_shader(
        &self,
        inst: &crate::instance::Instance,
        kind: ContentKind,
        viejo: &str,
        nuevo: Option<&str>,
    ) -> Result<()> {
        if inst.game.loader != LoaderKind::Horizon || kind != ContentKind::Shader {
            return Ok(());
        }
        if self.core.horizon_shader(inst).await?.as_deref() == Some(viejo) {
            self.core.set_horizon_shader(inst, nuevo).await?;
        }
        Ok(())
    }

    /// What `remove` deletes for `file`, and whether it is the disabled copy of an active one:
    /// `x.jar.disabled` with `x.jar` active too. The list only shows the active one, but the one
    /// asked for is the other.
    pub(crate) async fn find_to_remove(
        &self,
        id: &str,
        file: &str,
    ) -> Result<(InstalledContent, bool)> {
        let item = resolve_one(&self.list_disk(id).await?, file)?.clone();
        if !item.enabled || file.ends_with(&item.file) {
            return Ok((item, false));
        }
        let path = disk_path(
            &self.core.instance_game_dir(id)?,
            item.kind,
            &item.file,
            false,
        )?;
        let Ok(meta) = tokio::fs::metadata(&path).await else {
            return Err(Error::InvalidInput(format!(
                "no content named '{file}' in the instance"
            )));
        };
        // What `content.json` says is about the active one.
        let copy = InstalledContent {
            kind: item.kind,
            file: item.file,
            enabled: false,
            source: SOURCE_UNKNOWN.into(),
            project_id: None,
            project_name: None,
            version_id: None,
            version_number: None,
            sha1: None,
            url: None,
            size: meta.len(),
            is_dir: meta.is_dir(),
            tracked: false,
            world: item.world,
        };
        Ok((copy, true))
    }

    /// Deletes the file and its `content.json` entry (and, for the only `.hmod` of a mod, its line
    /// in `horizon-mods.txt`).
    pub async fn remove(&self, instance: &str, file: &str) -> Result<InstalledContent> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let (item, beside_active) = self.find_to_remove(&inst.id, file).await?;
        // A datapack is in a world: as `Core::remove_datapack`, not while the game has it open.
        if let Some(world) = &item.world {
            let world = game_dir.join("saves").join(world);
            self.core.ensure_worlds_free(&inst.id, &[world]).await?;
        }
        if beside_active {
            let path = disk_path(&game_dir, item.kind, &item.file, false)?;
            let removed = if item.is_dir {
                tokio::fs::remove_dir_all(&path).await
            } else {
                tokio::fs::remove_file(&path).await
            };
            removed.map_err(|e| Error::io(&path, e))?;
            return Ok(item);
        }
        let path = disk_path(&game_dir, item.kind, &item.file, item.enabled)?;
        // A `.hmod`'s id is read from its manifest: before deleting it.
        let mod_id = if item.kind == ContentKind::Mod && is_hmod(&item.file) {
            horizon::hmod_mod_id(&game_dir, &item.file).await
        } else {
            None
        };
        let result = if item.is_dir {
            tokio::fs::remove_dir_all(&path).await
        } else {
            tokio::fs::remove_file(&path).await
        };
        result.map_err(|e| Error::io(&path, e))?;
        let (kind, name) = (item.kind.as_str(), item.file.clone());
        update_index(self, &inst.id, |idx| {
            idx.remove(kind, &name);
            Ok(())
        })
        .await?;
        self.follow_horizon_shader(&inst, item.kind, &item.file, None)
            .await?;
        // Last: if it fails, only a line for a mod that is no longer there is left, which Horizon
        // ignores. Another copy of the mod, with another file name, still needs the line.
        if let Some(id) = mod_id {
            let left = self.list_disk(&inst.id).await?;
            for other in left
                .iter()
                .filter(|c| c.kind == ContentKind::Mod && is_hmod(&c.file))
            {
                if horizon::hmod_mod_id(&game_dir, &other.file).await.as_ref() == Some(&id) {
                    return Ok(item);
                }
            }
            horizon::set_mod(&self.core, &game_dir, &id, false).await?;
        }
        Ok(item)
    }
}
