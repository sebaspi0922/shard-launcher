//! Worlds, datapacks and screenshots of an instance.
//!
//! `saves/<carpeta>/level.dat` is gzipped NBT; it is read and rewritten as `fastnbt::Value` to
//! keep the tags that are not touched. Fields move around between versions, so reading is
//! tolerant: what is missing is `None`.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

use fastnbt::Value;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::Serialize;

use crate::content::ContentKind;
use crate::fsutil::{blocking, copy_whole, make_link, mtime_secs, write_atomic_std};
use crate::launcher::Core;
use crate::notice::{self, Notice};
use crate::paths::single_segment;
use crate::{Error, Result};

const LEVEL_DAT: &str = "level.dat";
/// Subfolder of `datapacks/` where disabled ones live (also for Contenido).
pub(crate) const DISABLED_DIR: &str = ".disabled";
/// Old form of a disabled datapack (`<nombre>.disabled`), the one Contenido wrote. It only
/// counts for a file: Minecraft ignores it, but loads a folder with that name, which is
/// therefore one more active datapack.
const DISABLED_SUFFIX: &str = ".disabled";
/// Cap on decompressed `level.dat` (real ones weigh a few KB). `read_to_end` doubles the buffer
/// right when it fills, so the largest allocation is double: with 64 MiB it was 128 MiB, with
/// 16 MiB it is 32.
const MAX_LEVEL_BYTES: u64 = 16 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

impl GameMode {
    pub fn id(self) -> i32 {
        match self {
            GameMode::Survival => 0,
            GameMode::Creative => 1,
            GameMode::Adventure => 2,
            GameMode::Spectator => 3,
        }
    }

    pub fn from_id(id: i64) -> Option<Self> {
        Some(match id {
            0 => GameMode::Survival,
            1 => GameMode::Creative,
            2 => GameMode::Adventure,
            3 => GameMode::Spectator,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            GameMode::Survival => "survival",
            GameMode::Creative => "creative",
            GameMode::Adventure => "adventure",
            GameMode::Spectator => "spectator",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "survival" => GameMode::Survival,
            "creative" => GameMode::Creative,
            "adventure" => GameMode::Adventure,
            "spectator" => GameMode::Spectator,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Difficulty {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

impl Difficulty {
    pub fn id(self) -> i8 {
        match self {
            Difficulty::Peaceful => 0,
            Difficulty::Easy => 1,
            Difficulty::Normal => 2,
            Difficulty::Hard => 3,
        }
    }

    pub fn from_id(id: i64) -> Option<Self> {
        Some(match id {
            0 => Difficulty::Peaceful,
            1 => Difficulty::Easy,
            2 => Difficulty::Normal,
            3 => Difficulty::Hard,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Difficulty::Peaceful => "peaceful",
            Difficulty::Easy => "easy",
            Difficulty::Normal => "normal",
            Difficulty::Hard => "hard",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "peaceful" => Difficulty::Peaceful,
            "easy" => Difficulty::Easy,
            "normal" => Difficulty::Normal,
            "hard" => Difficulty::Hard,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WorldInfo {
    /// Folder inside `saves/` (identifies the world).
    pub folder: String,
    /// `LevelName`; the folder if missing or empty.
    pub name: String,
    pub game_mode: Option<GameMode>,
    pub difficulty: Option<Difficulty>,
    pub hardcore: Option<bool>,
    /// `allowCommands`.
    pub cheats: Option<bool>,
    pub last_played_ms: Option<i64>,
    pub version_name: Option<String>,
    pub data_version: Option<i32>,
    pub size_bytes: u64,
    pub icon: Option<PathBuf>,
    /// `level.dat` could not be read; the other fields are left empty.
    pub error: Option<String>,
    /// The same error with its stable type (so the UI can translate it).
    pub error_notice: Option<Notice>,
}

/// Cambios sobre `level.dat`; `None` = no tocar.
#[derive(Debug, Clone, Default)]
pub struct WorldPatch {
    pub game_mode: Option<GameMode>,
    pub difficulty: Option<Difficulty>,
    pub hardcore: Option<bool>,
    pub allow_commands: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DatapackInfo {
    /// Name of the `.zip` file or the folder.
    pub name: String,
    pub is_dir: bool,
    pub enabled: bool,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotInfo {
    pub file: String,
    pub path: PathBuf,
    pub size: u64,
    /// Unix seconds of the last modification.
    pub modified: Option<i64>,
}

// ---------------------------------------------------------------------------
// API sobre `Core`
// ---------------------------------------------------------------------------

impl Core {
    /// Worlds of the instance, from last played to oldest.
    pub async fn list_worlds(&self, instance_id: &str) -> Result<Vec<WorldInfo>> {
        let saves = self.saves_dir(instance_id).await?;
        blocking(move || scan_worlds(&saves, true)).await
    }

    /// Folder and name of each world, in the same order as `list_worlds`, without walking their
    /// files to add up the size.
    pub async fn list_world_names(&self, instance_id: &str) -> Result<Vec<(String, String)>> {
        let saves = self.saves_dir(instance_id).await?;
        blocking(move || {
            Ok(scan_worlds(&saves, false)?
                .into_iter()
                .map(|w| (w.folder, w.name))
                .collect())
        })
        .await
    }

    /// Changes `Data.LevelName` (the folder is not renamed).
    pub async fn rename_world(
        &self,
        instance_id: &str,
        folder: &str,
        new_name: &str,
    ) -> Result<WorldInfo> {
        let new_name = new_name.trim().to_owned();
        if new_name.is_empty() {
            return Err(Error::InvalidInput("the world name cannot be empty".into()));
        }
        self.modify_level(instance_id, folder, move |data| {
            data.insert("LevelName".into(), Value::String(new_name));
            Ok(())
        })
        .await
    }

    /// Game mode, difficulty, hardcore and cheats of the world.
    pub async fn update_world(
        &self,
        instance_id: &str,
        folder: &str,
        patch: WorldPatch,
    ) -> Result<WorldInfo> {
        self.modify_level(instance_id, folder, move |data| {
            apply_patch(data, &patch);
            Ok(())
        })
        .await
    }

    /// Deletes the world for good (it does not go through the trash).
    pub async fn delete_world(&self, instance_id: &str, folder: &str) -> Result<()> {
        // A backup under way would stay with half of the world, and as a good one.
        let (instance, _turn) = self.copy_turn(instance_id).await?;
        let instance_id = &instance.id;
        let dir = self.world_dir(instance_id, folder).await?;
        let meta = tokio::fs::symlink_metadata(&dir)
            .await
            .map_err(|e| Error::io(&dir, e))?;
        let is_link = meta.file_type().is_symlink();
        // Of a link, only the link goes.
        let worlds = if is_link { vec![] } else { vec![dir.clone()] };
        self.ensure_worlds_free(instance_id, &worlds).await?;
        if is_link {
            remove_link(&dir).map_err(|e| Error::io(&dir, e))
        } else {
            tokio::fs::remove_dir_all(&dir)
                .await
                .map_err(|e| Error::io(&dir, e))
        }
    }

    /// Active and disabled datapacks of the world, sorted by name.
    pub async fn list_datapacks(
        &self,
        instance_id: &str,
        world: &str,
    ) -> Result<Vec<DatapackInfo>> {
        let packs = self.world_dir(instance_id, world).await?.join("datapacks");
        blocking(move || {
            // `.disabled/` first: between two disabled copies that one wins, as in `disk_path`.
            let mut out = list_packs(&packs.join(DISABLED_DIR), false)?;
            out.extend(list_packs(&packs, true)?);
            out.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then(a.name.cmp(&b.name))
                    .then(b.enabled.cmp(&a.enabled))
            });
            // The same name active and disabled: the active one stays, which is the one the game
            // loads (same as Contenido).
            out.dedup_by(|b, a| a.name == b.name);
            Ok(out)
        })
        .await
    }

    /// Enables or disables a datapack by moving it from/to `datapacks/.disabled/`. It also
    /// re-enables the old form (the `<nombre>.disabled` file).
    pub async fn set_datapack_enabled(
        &self,
        instance_id: &str,
        world: &str,
        name: &str,
        enabled: bool,
    ) -> Result<()> {
        let world = self.world_dir(instance_id, world).await?;
        let packs = world.join("datapacks");
        self.ensure_worlds_free(instance_id, &[world]).await?;
        let name = datapack_name(name)?;
        blocking(move || {
            let active = packs.join(&name);
            match (
                enabled,
                exists(&active),
                datapack_off(&packs, name.as_ref()),
            ) {
                // The active one wins: it is already in the requested state.
                (true, true, None) => Ok(()),
                // With the exact same name the list shows the active one; with different
                // capitalization (macOS, Windows) they are two and it cannot be enabled without
                // overwriting.
                (true, true, Some(_)) if has_entry(&packs, &name) => Ok(()),
                (true, true, Some(_)) => Err(Error::AlreadyExists(format!(
                    "a datapack named {name} already exists at the destination"
                ))),
                (true, false, Some(from)) => {
                    move_datapack(&from, &active).map_err(|e| Error::io(&from, e))
                }
                (false, false, Some(_)) => Ok(()),
                (_, false, None) => Err(no_datapack(&name)),
                (false, true, Some(_)) => Err(Error::AlreadyExists(format!(
                    "a disabled copy of datapack {name} already exists"
                ))),
                (false, true, None) => {
                    let [to, _] = datapack_disabled_paths(&packs, name.as_ref());
                    fs::create_dir_all(packs.join(DISABLED_DIR))
                        .map_err(|e| Error::io(&packs, e))?;
                    move_datapack(&active, &to).map_err(|e| Error::io(&active, e))
                }
            }
        })
        .await
    }

    /// Borra un datapack (activo o desactivado).
    pub async fn remove_datapack(&self, instance_id: &str, world: &str, name: &str) -> Result<()> {
        let world = self.world_dir(instance_id, world).await?;
        let packs = world.join("datapacks");
        self.ensure_worlds_free(instance_id, &[world]).await?;
        let name = datapack_name(name)?;
        blocking(move || {
            let off = datapack_off(&packs, name.as_ref());
            // On a disk that ignores case, `pack.zip` disabled would find `Pack.zip` active.
            let active = (off.is_none() || has_entry(&packs, &name)).then(|| packs.join(&name));
            for path in active.into_iter().chain(off) {
                match fs::symlink_metadata(&path) {
                    Ok(m) if m.is_symlink() => {
                        return remove_link(&path).map_err(|e| Error::io(&path, e));
                    }
                    Ok(m) if m.is_dir() => {
                        return fs::remove_dir_all(&path).map_err(|e| Error::io(&path, e));
                    }
                    Ok(_) => return fs::remove_file(&path).map_err(|e| Error::io(&path, e)),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(Error::io(&path, e)),
                }
            }
            Err(no_datapack(&name))
        })
        .await
    }

    /// Copies a `.zip` datapack (from outside the instance) into the world's `datapacks/`, enabled.
    /// Fails if one with that name already exists (active or not).
    pub async fn add_datapack(
        &self,
        instance_id: &str,
        world: &str,
        source: &Path,
    ) -> Result<DatapackInfo> {
        let world_dir = self.world_dir(instance_id, world).await?;
        let packs = world_dir.join("datapacks");
        self.ensure_worlds_free(instance_id, &[world_dir]).await?;
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::InvalidPath(format!("invalid name: {}", source.display())))?;
        let name = lower_zip(single_segment(name)?);
        if name.starts_with('.') || !name.ends_with(".zip") {
            return Err(Error::InvalidInput(format!(
                "{name} is not a datapack (.zip)"
            )));
        }
        let source = source.to_path_buf();
        let added = blocking(move || {
            if !source.is_file() {
                return Err(Error::InvalidInput(format!(
                    "file {} does not exist",
                    source.display()
                )));
            }
            if exists(&packs.join(&name)) || datapack_off(&packs, name.as_ref()).is_some() {
                return Err(Error::AlreadyExists(format!(
                    "a datapack named {name} already exists"
                )));
            }
            fs::create_dir_all(&packs).map_err(|e| Error::io(&packs, e))?;
            let to = packs.join(&name);
            let size_bytes = copy_whole(&source, &to).map_err(|e| Error::io(&to, e))?;
            Ok(DatapackInfo {
                name,
                is_dir: false,
                enabled: true,
                size_bytes,
            })
        })
        .await?;
        self.content()
            .forget(
                instance_id,
                ContentKind::Datapack,
                &format!("{world}/{}", added.name),
            )
            .await?;
        Ok(added)
    }

    /// Screenshots from `screenshots/`, newest first.
    pub async fn list_screenshots(&self, instance_id: &str) -> Result<Vec<ScreenshotInfo>> {
        let dir = self.screenshots_dir(instance_id).await?;
        blocking(move || {
            let rd = match fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
                Err(e) => return Err(Error::io(&dir, e)),
            };
            let mut out = Vec::new();
            for entry in rd {
                let entry = entry.map_err(|e| Error::io(&dir, e))?;
                let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !is_image(&file) {
                    continue;
                }
                let Ok(meta) = fs::metadata(entry.path()) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                out.push(ScreenshotInfo {
                    file,
                    path: entry.path(),
                    size: meta.len(),
                    modified: mtime_secs(&meta),
                });
            }
            out.sort_by(|a, b| {
                b.modified
                    .cmp(&a.modified)
                    .then_with(|| b.file.cmp(&a.file))
            });
            Ok(out)
        })
        .await
    }

    pub async fn delete_screenshot(&self, instance_id: &str, file: &str) -> Result<()> {
        let dir = self.screenshots_dir(instance_id).await?;
        let path = dir.join(single_segment(file)?);
        if !is_image(file) {
            return Err(Error::InvalidInput(format!("{file} is not a screenshot")));
        }
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Error::InvalidInput(format!(
                "screenshot {file} does not exist"
            ))),
            Err(e) => Err(Error::io(&path, e)),
        }
    }

    // -- rutas -------------------------------------------------------------

    async fn saves_dir(&self, instance_id: &str) -> Result<PathBuf> {
        let instance = self.get_instance(instance_id).await?;
        Ok(self.instance_game_dir(&instance.id)?.join("saves"))
    }

    async fn screenshots_dir(&self, instance_id: &str) -> Result<PathBuf> {
        let instance = self.get_instance(instance_id).await?;
        Ok(self.instance_game_dir(&instance.id)?.join("screenshots"))
    }

    pub(crate) async fn world_dir(&self, instance_id: &str, folder: &str) -> Result<PathBuf> {
        let dir = self
            .saves_dir(instance_id)
            .await?
            .join(single_segment(folder)?);
        if !tokio::fs::metadata(&dir)
            .await
            .map(|m| m.is_dir())
            .unwrap_or(false)
        {
            return Err(Error::InvalidInput(format!(
                "world {folder} does not exist"
            )));
        }
        Ok(dir)
    }

    /// Reads `level.dat`, applies `f` over `Data` and saves it (with a copy in `level.dat_old`).
    async fn modify_level(
        &self,
        instance_id: &str,
        folder: &str,
        f: impl FnOnce(&mut HashMap<String, Value>) -> Result<()> + Send + 'static,
    ) -> Result<WorldInfo> {
        let dir = self.world_dir(instance_id, folder).await?;
        self.ensure_worlds_free(instance_id, std::slice::from_ref(&dir))
            .await?;
        let folder = folder.to_owned();
        // Two changes at once, here or from another Shard, would each save without the other's.
        let turn = self.save_turn("worlds").await;
        blocking(move || {
            let _turn = turn;
            let path = dir.join(LEVEL_DAT);
            let source = level_to_read(&dir);
            if !source.is_file() {
                return Err(Error::InvalidInput(format!(
                    "{folder} is not a world (level.dat is missing)"
                )));
            }
            let mut root = read_level(&source)?;
            f(data_mut(&mut root, &source)?)?;
            write_level(&path, &root)?;
            Ok(world_info(&folder, &dir, true))
        })
        .await
    }
}

// ---------------------------------------------------------------------------
// NBT
// ---------------------------------------------------------------------------

/// Reads gzipped NBT (or uncompressed, if it does not start with the gzip signature). Anything
/// over `MAX_LEVEL_BYTES` once decompressed is an error, compressed or not: `write_level` saves
/// it with gzip and the next read would cut it.
pub fn read_level(path: &Path) -> Result<Value> {
    let file = fs::File::open(path).map_err(|e| Error::io(path, e))?;
    let mut file = io::BufReader::new(file);
    let gzip = file
        .fill_buf()
        .map_err(|e| Error::io(path, e))?
        .starts_with(&[0x1f, 0x8b]);
    let origen: Box<dyn Read> = if gzip {
        Box::new(GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let mut raw = Vec::new();
    origen
        .take(MAX_LEVEL_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|e| Error::io(path, e))?;
    if raw.len() as u64 > MAX_LEVEL_BYTES {
        return Err(bad_level(path, demasiado_grande()));
    }
    crate::nbt::check(&raw).map_err(|e| bad_level(path, e))?;
    fastnbt::from_bytes::<Value>(&raw).map_err(|e| bad_level(path, e))
}

fn demasiado_grande() -> String {
    format!("over {} MiB uncompressed", MAX_LEVEL_BYTES >> 20)
}

/// The most that fits in an NBT string: its length goes in a `u16`.
const MAX_TEXTO_NBT: usize = u16::MAX as usize;

/// Bytes that `s` takes in the NBT (Java's CESU-8: NUL is 2 bytes and a character outside the
/// basic plane, 6). `read_level` accepts ordinary UTF-8 strings, which can take more when
/// written (40 000 NULs are 80 000 bytes).
fn largo_nbt(s: &str) -> usize {
    s.chars()
        .map(|c| match c as u32 {
            0 => 2,
            1..=0x7f => 1,
            0x80..=0x7ff => 2,
            0x800..=0xffff => 3,
            _ => 6,
        })
        .sum()
}

/// Some string (value or field name) that does not fit in its `u16` length.
fn hay_texto_largo(v: &Value) -> bool {
    match v {
        Value::String(s) => largo_nbt(s) > MAX_TEXTO_NBT,
        Value::List(l) => l.iter().any(hay_texto_largo),
        Value::Compound(c) => c
            .iter()
            .any(|(k, v)| largo_nbt(k) > MAX_TEXTO_NBT || hay_texto_largo(v)),
        _ => false,
    }
}

/// Writes the NBT with gzip: first it copies the current one to `level.dat_old` and then writes
/// a temporary file and renames it. It gives an error, touching nothing, if what is written
/// could not be read back the same: a string of more than 65 535 bytes already in CESU-8
/// (`fastnbt` would truncate its length silently) or an NBT of more than `MAX_LEVEL_BYTES`.
pub fn write_level(path: &Path, value: &Value) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
    if hay_texto_largo(value) {
        return Err(bad_level(
            path,
            format!("a text exceeds {MAX_TEXTO_NBT} bytes when written"),
        ));
    }
    let raw = fastnbt::to_bytes(value).map_err(|e| bad_level(path, e))?;
    // What `read_level` would not read again is not written: it would leave the world unable to be
    // listed or edited.
    if raw.len() as u64 > MAX_LEVEL_BYTES {
        return Err(bad_level(path, demasiado_grande()));
    }
    if path.exists() {
        let old = dir.join(format!("{LEVEL_DAT}_old"));
        let bytes = fs::read(path).map_err(|e| Error::io(path, e))?;
        // Not `fs::copy`: a read-only `level.dat` would leave one that cannot be replaced next time.
        write_atomic_std(&old, &bytes)?;
    }
    let tmp = dir.join(format!(".{LEVEL_DAT}.{:08x}.tmp", fastrand::u32(..)));
    let result = (|| {
        let file = fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
        let mut gz = GzEncoder::new(file, Compression::default());
        gz.write_all(&raw).map_err(|e| Error::io(&tmp, e))?;
        let file = gz.finish().map_err(|e| Error::io(&tmp, e))?;
        file.sync_all().map_err(|e| Error::io(&tmp, e))?;
        drop(file);
        fs::rename(&tmp, path).map_err(|e| Error::io(path, e))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn bad_level(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::InvalidInput(format!("{}: invalid level.dat: {e}", path.display()))
}

fn data_mut<'a>(root: &'a mut Value, path: &Path) -> Result<&'a mut HashMap<String, Value>> {
    match root {
        Value::Compound(top) => match top.get_mut("Data") {
            Some(Value::Compound(data)) => Ok(data),
            _ => Err(bad_level(path, "no Data compound")),
        },
        _ => Err(bad_level(path, "the root is not a compound")),
    }
}

pub(crate) fn data_ref(root: &Value) -> Option<&HashMap<String, Value>> {
    match root {
        Value::Compound(top) => match top.get("Data") {
            Some(Value::Compound(data)) => Some(data),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn compound<'a>(
    map: &'a HashMap<String, Value>,
    key: &str,
) -> Option<&'a HashMap<String, Value>> {
    match map.get(key) {
        Some(Value::Compound(c)) => Some(c),
        _ => None,
    }
}

pub(crate) fn int_of(v: &Value) -> Option<i64> {
    match v {
        Value::Byte(_) | Value::Short(_) | Value::Int(_) | Value::Long(_) => v.as_i64(),
        _ => None,
    }
}

fn bool_of(v: &Value) -> Option<bool> {
    int_of(v).map(|n| n != 0)
}

fn mode_of(v: &Value) -> Option<GameMode> {
    match v {
        Value::String(s) => GameMode::parse(s),
        other => int_of(other).and_then(GameMode::from_id),
    }
}

fn difficulty_of(v: &Value) -> Option<Difficulty> {
    match v {
        Value::String(s) => Difficulty::parse(s),
        other => int_of(other).and_then(Difficulty::from_id),
    }
}

/// Fields that already exist keep their type (number or string); new ones use the classic
/// format.
fn apply_patch(data: &mut HashMap<String, Value>, patch: &WorldPatch) {
    if let Some(mode) = patch.game_mode {
        let value = match data.get("GameType") {
            Some(Value::String(_)) => Value::String(mode.as_str().into()),
            _ => Value::Int(mode.id()),
        };
        data.insert("GameType".into(), value);
    }
    if let Some(difficulty) = patch.difficulty {
        let typed = |old: Option<&Value>| match old {
            Some(Value::String(_)) => Value::String(difficulty.as_str().into()),
            _ => Value::Byte(difficulty.id()),
        };
        let mut done = false;
        if let Some(Value::Compound(settings)) = data.get_mut("difficulty_settings") {
            let value = match settings.get("difficulty") {
                Some(Value::String(_)) | None => Value::String(difficulty.as_str().into()),
                old => typed(old),
            };
            settings.insert("difficulty".into(), value);
            done = true;
        }
        if !done || data.contains_key("Difficulty") {
            let value = typed(data.get("Difficulty"));
            data.insert("Difficulty".into(), value);
        }
    }
    if let Some(hardcore) = patch.hardcore {
        let flag = Value::Byte(i8::from(hardcore));
        let mut done = false;
        if let Some(Value::Compound(settings)) = data.get_mut("difficulty_settings")
            && settings.contains_key("hardcore")
        {
            settings.insert("hardcore".into(), flag.clone());
            done = true;
        }
        if !done || data.contains_key("hardcore") {
            data.insert("hardcore".into(), flag);
        }
    }
    if let Some(cheats) = patch.allow_commands {
        data.insert("allowCommands".into(), Value::Byte(i8::from(cheats)));
    }
}

/// Worlds in `saves` sorted by last played; with `with_size` it also adds up the size of each
/// one, spreading the worlds across threads.
fn scan_worlds(saves: &Path, with_size: bool) -> Result<Vec<WorldInfo>> {
    let rd = match fs::read_dir(saves) {
        Ok(rd) => rd,
        // A link whose disk is not there is not an empty folder.
        Err(e) if e.kind() == io::ErrorKind::NotFound && !saves.is_symlink() => {
            return Ok(Vec::new());
        }
        Err(e) => return Err(Error::io(saves, e)),
    };
    let mut dirs = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| Error::io(saves, e))?;
        let Some(folder) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let dir = entry.path();
        if dir.is_dir() && level_to_read(&dir).is_file() {
            dirs.push((folder, dir));
        }
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(dirs.len());
    let mut out: Vec<WorldInfo> = if workers <= 1 {
        dirs.iter()
            .map(|(f, d)| world_info(f, d, with_size))
            .collect()
    } else {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let mut parts: Vec<Vec<(usize, WorldInfo)>> = std::thread::scope(|scope| {
            let hilos: Vec<_> = (0..workers)
                .map(|_| {
                    scope.spawn(|| {
                        let mut mios = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some((f, d)) = dirs.get(i) else { break };
                            mios.push((i, world_info(f, d, with_size)));
                        }
                        mios
                    })
                })
                .collect();
            hilos
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .collect()
        });
        let mut all: Vec<(usize, WorldInfo)> = parts.drain(..).flatten().collect();
        all.sort_by_key(|(i, _)| *i);
        all.into_iter().map(|(_, w)| w).collect()
    };
    out.sort_by(|a, b| {
        b.last_played_ms
            .cmp(&a.last_played_ms)
            .then_with(|| a.folder.cmp(&b.folder))
    });
    Ok(out)
}

/// `level.dat`, or the previous one if the game was cut between setting it aside and putting the
/// new one: it still opens that world.
pub(crate) fn level_to_read(dir: &Path) -> PathBuf {
    let path = dir.join(LEVEL_DAT);
    let old = dir.join("level.dat_old");
    if !path.exists() && old.is_file() {
        old
    } else {
        path
    }
}

fn world_info(folder: &str, dir: &Path, with_size: bool) -> WorldInfo {
    let icon = dir.join("icon.png");
    let mut info = WorldInfo {
        folder: folder.to_owned(),
        name: folder.to_owned(),
        game_mode: None,
        difficulty: None,
        hardcore: None,
        cheats: None,
        last_played_ms: None,
        version_name: None,
        data_version: None,
        size_bytes: if with_size { dir_size(dir) } else { 0 },
        icon: icon.is_file().then_some(icon),
        error: None,
        error_notice: None,
    };
    let root = match read_level(&level_to_read(dir)) {
        Ok(root) => root,
        Err(e) => {
            let detail = e.to_string();
            info.error_notice = Some(match e {
                Error::Io { .. } => notice::level_dat_unreadable(&detail),
                _ => notice::level_dat_invalid(&detail),
            });
            info.error = Some(detail);
            return info;
        }
    };
    let Some(data) = data_ref(&root) else {
        let why = notice::level_dat_no_data();
        info.error = Some(why.message.clone());
        info.error_notice = Some(why);
        return info;
    };
    if let Some(Value::String(name)) = data.get("LevelName")
        && !name.trim().is_empty()
    {
        info.name = name.clone();
    }
    info.game_mode = data.get("GameType").and_then(mode_of);
    let settings = compound(data, "difficulty_settings");
    info.difficulty = settings
        .and_then(|s| s.get("difficulty"))
        .or_else(|| data.get("Difficulty"))
        .and_then(difficulty_of);
    info.hardcore = settings
        .and_then(|s| s.get("hardcore"))
        .or_else(|| data.get("hardcore"))
        .and_then(bool_of);
    info.cheats = data.get("allowCommands").and_then(bool_of);
    info.last_played_ms = data.get("LastPlayed").and_then(int_of);
    info.data_version = data
        .get("DataVersion")
        .and_then(int_of)
        .and_then(|n| i32::try_from(n).ok());
    info.version_name = compound(data, "Version")
        .and_then(|v| v.get("Name"))
        .and_then(|n| match n {
            Value::String(s) => Some(s.clone()),
            _ => None,
        });
    info
}

// ---------------------------------------------------------------------------
// Utilidades
// ---------------------------------------------------------------------------

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// `Pack.ZIP` as `Pack.zip`: Java Minecraft does not see a pack whose extension has capitals.
pub(crate) fn lower_zip(name: &str) -> String {
    let mut name = name.to_owned();
    if name.to_ascii_lowercase().ends_with(".zip") {
        let dot = name.len() - ".zip".len();
        name[dot..].make_ascii_lowercase();
    }
    name
}

/// Where the disabled datapack `name` of `packs` can be: first `.disabled/<name>` (where it is
/// written) and then `<name>.disabled` (the old form).
pub(crate) fn datapack_disabled_paths(packs: &Path, name: &OsStr) -> [PathBuf; 2] {
    let mut old = name.to_os_string();
    old.push(DISABLED_SUFFIX);
    [packs.join(DISABLED_DIR).join(name), packs.join(old)]
}

/// The disabled copy of the datapack `name` on disk, if there is one: first `.disabled/<name>`
/// and then the file `<name>.disabled`, if it is a `.zip` (the same as [`list_packs`] shows).
pub(crate) fn datapack_off(packs: &Path, name: &OsStr) -> Option<PathBuf> {
    let [subdir, suffix] = datapack_disabled_paths(packs, name);
    if exists(&subdir) {
        return Some(subdir);
    }
    let old = Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        && fs::metadata(&suffix).is_ok_and(|m| m.is_file());
    old.then_some(suffix)
}

/// Moves a datapack between `datapacks/` and `.disabled/`. A relative link counts from the folder
/// it is in, so it is made again with the path from the new one. A link that leads nowhere is
/// moved as it is: older versions did that when disabling, and putting it back mends it.
pub(crate) fn move_datapack(from: &Path, to: &Path) -> io::Result<()> {
    let (target, meta) = match (fs::read_link(from), fs::metadata(from)) {
        (Ok(target), Ok(meta)) if !target.has_root() && from.parent() != to.parent() => {
            (target, meta)
        }
        _ => return fs::rename(from, to),
    };
    let target = if to.parent().is_some_and(|dir| dir.ends_with(DISABLED_DIR)) {
        Path::new("..").join(target)
    } else {
        match target.strip_prefix("..") {
            Ok(rest) => rest.to_path_buf(),
            Err(_) => Path::new(DISABLED_DIR).join(target),
        }
    };
    make_link(&target, to, meta.is_dir())?;
    remove_link(from).inspect_err(|_| {
        let _ = remove_link(to);
    })
}

/// Deletes a link and leaves what it leads to. On Windows, one to a folder counts as a folder.
fn remove_link(link: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if fs::symlink_metadata(link)?.file_type().is_symlink_dir() {
            return fs::remove_dir(link);
        }
    }
    fs::remove_file(link)
}

/// Is there an entry in `dir` named exactly `name`? (`exists` does not distinguish case on
/// macOS and Windows).
fn has_entry(dir: &Path, name: &str) -> bool {
    fs::read_dir(dir).is_ok_and(|rd| rd.flatten().any(|e| e.file_name() == name))
}

/// Name of a datapack as listed, validated.
fn datapack_name(name: &str) -> Result<String> {
    let name = single_segment(name)?;
    if name.starts_with('.') {
        return Err(Error::InvalidPath(format!("invalid name: {name:?}")));
    }
    Ok(name.to_owned())
}

fn no_datapack(name: &str) -> Error {
    Error::InvalidInput(format!("datapack {name} does not exist"))
}

fn is_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    // macOS writes a `._` file next to each one on exFAT or a network disk.
    !lower.starts_with("._") && [".png", ".jpg", ".jpeg"].iter().any(|e| lower.ends_with(e))
}

/// Total size of a directory without following symlinks.
fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

/// Datapacks in `dir`; `enabled` is `false` when `dir` is `datapacks/.disabled/`.
fn list_packs(dir: &Path, enabled: bool) -> Result<Vec<DatapackInfo>> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        // A `.disabled` that cannot be read (a file, no permission) counts as empty, as in
        // Contenido: it does not hide the active datapacks.
        Err(_) if !enabled => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    let mut out = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(meta) = fs::metadata(entry.path()) else {
            continue;
        };
        let is_dir = meta.is_dir();
        // A file `<nombre>.disabled` in `datapacks/` is the old form of disabled. A folder like
        // that is loaded by the game, and in `.disabled/` everything goes by its name on disk.
        let (name, enabled) = match file.strip_suffix(DISABLED_SUFFIX) {
            Some(base) if enabled && !is_dir => (base.to_owned(), false),
            _ => (file, enabled),
        };
        if name.starts_with('.') || name.is_empty() {
            continue;
        }
        if !is_dir && !(meta.is_file() && name.to_ascii_lowercase().ends_with(".zip")) {
            continue;
        }
        out.push(DatapackInfo {
            size_bytes: if is_dir {
                dir_size(&entry.path())
            } else {
                meta.len()
            },
            name,
            is_dir,
            enabled,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Pruebas
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::GameInfo;
    use crate::testutil::{core, instance};
    use fastnbt::{ByteArray, IntArray, LongArray, nbt};

    /// Classic `level.dat` (1.16 – 1.21) with tags that must not be lost.
    fn classic_level(name: &str, last_played: i64) -> Value {
        nbt!({
            "Data": {
                "LevelName": name,
                "GameType": 0i32,
                "Difficulty": 2i8,
                "hardcore": 0i8,
                "allowCommands": 0i8,
                "LastPlayed": last_played,
                "DataVersion": 3953i32,
                "Version": { "Name": "1.21", "Id": 3953i32, "Snapshot": 0i8 },
                "SpawnX": 10i32,
                "RandomSeed": 123456789i64,
                "BorderSize": 59999968.0f64,
                "DayTime": 6000i64,
                "WanderingTraderSpawnChance": 25.5f32,
                "GameRules": { "keepInventory": "true", "doFireTick": "false" },
                "ServerBrands": ["vanilla", "fabric"],
                "Player": {
                    "Pos": [1.5f64, 64.0f64, -3.25f64],
                    "Inventory": [
                        { "id": "minecraft:stone", "Count": 3i8, "Slot": 0i8 },
                        { "id": "minecraft:dirt", "Count": 1i8, "Slot": 1i8 }
                    ],
                    "UUID": IntArray::new(vec![1, 2, 3, 4])
                },
                "DataPacks": { "Enabled": ["vanilla"], "Disabled": [] },
                "Blob": ByteArray::new(vec![1, -2, 3]),
                "Longs": LongArray::new(vec![9_000_000_000i64, -1])
            },
            "Extra": "fuera de Data"
        })
    }

    fn put_level(dir: &Path, root: &Value) {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(LEVEL_DAT);
        // No earlier copy that dirties the directory.
        let raw = fastnbt::to_bytes(root).unwrap();
        let mut gz = GzEncoder::new(fs::File::create(&path).unwrap(), Compression::default());
        gz.write_all(&raw).unwrap();
        gz.finish().unwrap();
    }

    #[tokio::test]
    async fn solo_nombres_igual_que_la_lista_completa() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Nombres").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        // Many worlds, with repeated dates (tie broken by folder), one broken and one nameless,
        // with files of different sizes.
        for i in 0..20 {
            let dir = saves.join(format!("m{i:02}"));
            put_level(
                &dir,
                &classic_level(&format!("Nombre {}", 19 - i), 1_000 * (i % 4)),
            );
            fs::write(dir.join("region.mca"), vec![0u8; 50 * (i as usize + 1)]).unwrap();
        }
        fs::create_dir_all(saves.join("roto")).unwrap();
        fs::write(saves.join("roto/level.dat"), "basura").unwrap();
        put_level(&saves.join("vacio"), &nbt!({ "Data": {} }));
        fs::create_dir_all(saves.join("no-es-mundo")).unwrap();

        let completa = core.list_worlds(&id).await.unwrap();
        let esperado: Vec<_> = completa
            .iter()
            .map(|w| (w.folder.clone(), w.name.clone()))
            .collect();
        assert_eq!(esperado.len(), 22);
        assert_eq!(core.list_world_names(&id).await.unwrap(), esperado);
        // Each world's size still adds up its files.
        let m19 = completa.iter().find(|w| w.folder == "m19").unwrap();
        assert!(m19.size_bytes >= 50 * 20);
        // No instance with saves, empty list.
        let otra = instance(&core, "Sin saves").await;
        assert!(core.list_world_names(&otra).await.unwrap().is_empty());
    }

    /// A world saved with the name empty is called like its folder, as one without a name.
    #[tokio::test]
    async fn a_world_with_an_empty_name_shows_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        for (folder, name) in [("New World", ""), ("New World (1)", "  ")] {
            put_level(&saves.join(folder), &classic_level(name, 1));
        }
        for w in core.list_worlds(&id).await.unwrap() {
            assert_eq!(w.name, w.folder);
        }
        for (folder, name) in core.list_world_names(&id).await.unwrap() {
            assert_eq!(name, folder);
        }
    }

    #[tokio::test]
    async fn lista_mundos_ordenados_y_tolerantes() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        put_level(&saves.join("viejo"), &classic_level("Mundo viejo", 1_000));
        put_level(&saves.join("nuevo"), &classic_level("Mundo nuevo", 9_000));
        fs::write(saves.join("nuevo/icon.png"), "png").unwrap();
        fs::write(saves.join("nuevo/region.mca"), vec![0u8; 100]).unwrap();
        // Modern format: difficulty in `difficulty_settings`, mode as text, no Version.
        put_level(
            &saves.join("moderno"),
            &nbt!({ "Data": {
                "LevelName": "Moderno",
                "GameType": "creative",
                "difficulty_settings": { "difficulty": "hard", "hardcore": 1i8, "locked": 0i8 },
                "allowCommands": 1i8,
                "LastPlayed": 5_000i64
            }}),
        );
        // Minimal: almost everything is missing.
        put_level(&saves.join("vacio"), &nbt!({ "Data": {} }));
        // Broken and without level.dat.
        fs::create_dir_all(saves.join("roto")).unwrap();
        fs::write(saves.join("roto/level.dat"), "basura").unwrap();
        fs::create_dir_all(saves.join("no-es-mundo")).unwrap();

        let list = core.list_worlds(&id).await.unwrap();
        let folders: Vec<_> = list.iter().map(|w| w.folder.as_str()).collect();
        assert_eq!(folders, ["nuevo", "moderno", "viejo", "roto", "vacio"]);
        let nuevo = &list[0];
        assert_eq!(nuevo.name, "Mundo nuevo");
        assert_eq!(nuevo.game_mode, Some(GameMode::Survival));
        assert_eq!(nuevo.difficulty, Some(Difficulty::Normal));
        assert_eq!(nuevo.hardcore, Some(false));
        assert_eq!(nuevo.cheats, Some(false));
        assert_eq!(nuevo.last_played_ms, Some(9_000));
        assert_eq!(nuevo.version_name.as_deref(), Some("1.21"));
        assert_eq!(nuevo.data_version, Some(3953));
        assert!(nuevo.size_bytes >= 100 + 3);
        assert!(nuevo.icon.as_ref().is_some_and(|p| p.ends_with("icon.png")));
        let moderno = &list[1];
        assert_eq!(moderno.game_mode, Some(GameMode::Creative));
        assert_eq!(moderno.difficulty, Some(Difficulty::Hard));
        assert_eq!(moderno.hardcore, Some(true));
        assert_eq!(moderno.cheats, Some(true));
        assert_eq!(moderno.version_name, None);
        let roto = &list[3];
        assert!(roto.error.is_some() && roto.name == "roto");
        // The same error with its stable type, so the UI can translate it.
        let aviso = roto.error_notice.as_ref().unwrap();
        assert_eq!(aviso.kind, "level_dat_invalid");
        assert_eq!(Some(&aviso.message), roto.error.as_ref());
        let vacio = &list[4];
        assert_eq!(vacio.name, "vacio");
        assert!(vacio.game_mode.is_none() && vacio.difficulty.is_none() && vacio.error.is_none());
    }

    /// A world copied with its read-only files (a CD, a shared folder) is edited more than once:
    /// `level.dat_old` does not stay read-only.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_world_with_a_read_only_level_dat_is_edited_twice() {
        use std::os::unix::fs::PermissionsExt;
        // root skips permissions.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_game_dir(&id).unwrap().join("saves/m");
        put_level(&dir, &classic_level("Original", 42));
        fs::set_permissions(dir.join(LEVEL_DAT), fs::Permissions::from_mode(0o444)).unwrap();

        core.rename_world(&id, "m", "Uno").await.unwrap();
        let info = core.rename_world(&id, "m", "Dos").await.unwrap();
        assert_eq!(info.name, "Dos");
    }

    #[tokio::test]
    async fn renombrar_y_modificar_conserva_etiquetas() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_game_dir(&id).unwrap().join("saves/m");
        let original = classic_level("Original", 42);
        put_level(&dir, &original);

        let info = core
            .rename_world(&id, "m", "  Nuevo nombre ")
            .await
            .unwrap();
        assert_eq!(info.name, "Nuevo nombre");
        assert_eq!(info.folder, "m");
        assert!(dir.join("level.dat_old").is_file());
        // Only LevelName changed.
        let mut expected = original.clone();
        if let Value::Compound(top) = &mut expected
            && let Some(Value::Compound(data)) = top.get_mut("Data")
        {
            data.insert("LevelName".into(), Value::String("Nuevo nombre".into()));
        }
        assert_eq!(read_level(&dir.join(LEVEL_DAT)).unwrap(), expected);
        // `level.dat_old` is the previous one, readable.
        assert_eq!(read_level(&dir.join("level.dat_old")).unwrap(), original);

        let info = core
            .update_world(
                &id,
                "m",
                WorldPatch {
                    game_mode: Some(GameMode::Creative),
                    difficulty: Some(Difficulty::Hard),
                    hardcore: Some(true),
                    allow_commands: Some(true),
                },
            )
            .await
            .unwrap();
        assert_eq!(info.game_mode, Some(GameMode::Creative));
        assert_eq!(info.difficulty, Some(Difficulty::Hard));
        assert_eq!(info.hardcore, Some(true));
        assert_eq!(info.cheats, Some(true));
        let after = read_level(&dir.join(LEVEL_DAT)).unwrap();
        let (Value::Compound(top), Value::Compound(exp_top)) = (&after, &expected) else {
            panic!()
        };
        assert_eq!(top.get("Extra"), exp_top.get("Extra"));
        let (Some(Value::Compound(d)), Some(Value::Compound(e))) =
            (top.get("Data"), exp_top.get("Data"))
        else {
            panic!()
        };
        // Classic types: GameType int, Difficulty/hardcore/allowCommands byte.
        assert_eq!(d.get("GameType"), Some(&Value::Int(1)));
        assert_eq!(d.get("Difficulty"), Some(&Value::Byte(3)));
        assert_eq!(d.get("hardcore"), Some(&Value::Byte(1)));
        assert_eq!(d.get("allowCommands"), Some(&Value::Byte(1)));
        // Everything else, intact (unknown tags included).
        for key in e.keys() {
            if [
                "GameType",
                "Difficulty",
                "hardcore",
                "allowCommands",
                "LevelName",
            ]
            .contains(&key.as_str())
            {
                continue;
            }
            assert_eq!(d.get(key), e.get(key), "cambió {key}");
        }
        assert_eq!(d.len(), e.len());
        // No stray temporary file.
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|x| x.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");

        assert!(core.rename_world(&id, "m", "   ").await.is_err());
        fs::create_dir_all(dir.parent().unwrap().join("sin-level")).unwrap();
        let e = core.rename_world(&id, "sin-level", "x").await.unwrap_err();
        assert!(e.to_string().contains("is not a world"), "{e}");
        assert!(core.rename_world(&id, "../m", "x").await.is_err());
        assert!(core.rename_world(&id, "no-existe", "x").await.is_err());
    }

    #[tokio::test]
    async fn parche_respeta_formato_moderno() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_game_dir(&id).unwrap().join("saves/mod");
        put_level(
            &dir,
            &nbt!({ "Data": {
                "LevelName": "M",
                "GameType": "survival",
                "difficulty_settings": { "difficulty": "easy", "hardcore": 0i8, "locked": 1i8 }
            }}),
        );
        let info = core
            .update_world(
                &id,
                "mod",
                WorldPatch {
                    game_mode: Some(GameMode::Spectator),
                    difficulty: Some(Difficulty::Peaceful),
                    hardcore: Some(true),
                    allow_commands: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(info.game_mode, Some(GameMode::Spectator));
        assert_eq!(info.difficulty, Some(Difficulty::Peaceful));
        assert_eq!(info.hardcore, Some(true));
        let root = read_level(&dir.join(LEVEL_DAT)).unwrap();
        let data = data_ref(&root).unwrap();
        assert_eq!(
            data.get("GameType"),
            Some(&Value::String("spectator".into()))
        );
        assert!(!data.contains_key("Difficulty") && !data.contains_key("hardcore"));
        let settings = compound(data, "difficulty_settings").unwrap();
        assert_eq!(
            settings.get("difficulty"),
            Some(&Value::String("peaceful".into()))
        );
        assert_eq!(settings.get("hardcore"), Some(&Value::Byte(1)));
        assert_eq!(settings.get("locked"), Some(&Value::Byte(1)));
    }

    #[tokio::test]
    async fn no_modifica_con_el_juego_en_marcha_y_borra_con_permiso() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        put_level(&saves.join("m"), &classic_level("M", 1));
        fs::create_dir_all(saves.join("m/datapacks")).unwrap();
        fs::write(saves.join("m/datapacks/a.zip"), "zip").unwrap();
        core.inner.games.lock().await.insert(
            1,
            GameInfo {
                game_id: 1,
                instance_id: id.clone(),
                pid: None,
                started_at: 0,
            },
        );
        let before = fs::read(saves.join("m/level.dat")).unwrap();
        assert!(core.rename_world(&id, "m", "X").await.is_err());
        assert!(
            core.update_world(&id, "m", WorldPatch::default())
                .await
                .is_err()
        );
        assert!(core.delete_world(&id, "m").await.is_err());
        assert!(
            core.set_datapack_enabled(&id, "m", "a.zip", false)
                .await
                .is_err()
        );
        assert!(core.remove_datapack(&id, "m", "a.zip").await.is_err());
        assert_eq!(fs::read(saves.join("m/level.dat")).unwrap(), before);
        assert!(saves.join("m/datapacks/a.zip").exists());
        // Listing is possible.
        assert_eq!(core.list_worlds(&id).await.unwrap().len(), 1);

        core.inner.games.lock().await.clear();
        core.delete_world(&id, "m").await.unwrap();
        assert!(!saves.join("m").exists());
        assert!(core.list_worlds(&id).await.unwrap().is_empty());
        assert!(core.delete_world(&id, "m").await.is_err());
    }

    #[tokio::test]
    async fn datapacks_activar_desactivar_borrar() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let world = core.instance_game_dir(&id).unwrap().join("saves/m");
        put_level(&world, &classic_level("M", 1));
        let packs = world.join("datapacks");
        fs::create_dir_all(packs.join("carpeta/data")).unwrap();
        fs::write(packs.join("carpeta/pack.mcmeta"), "{}").unwrap();
        fs::write(packs.join("a.zip"), "12345").unwrap();
        fs::write(packs.join("notas.txt"), "no es un pack").unwrap();
        fs::create_dir_all(packs.join(".disabled")).unwrap();
        fs::write(packs.join(".disabled/b.zip"), "1").unwrap();

        let list = core.list_datapacks(&id, "m").await.unwrap();
        let view: Vec<_> = list
            .iter()
            .map(|p| (p.name.as_str(), p.enabled, p.is_dir))
            .collect();
        assert_eq!(
            view,
            [
                ("a.zip", true, false),
                ("b.zip", false, false),
                ("carpeta", true, true)
            ]
        );
        assert_eq!(list[0].size_bytes, 5);

        core.set_datapack_enabled(&id, "m", "a.zip", false)
            .await
            .unwrap();
        core.set_datapack_enabled(&id, "m", "b.zip", true)
            .await
            .unwrap();
        core.set_datapack_enabled(&id, "m", "carpeta", false)
            .await
            .unwrap();
        // Repeating does not fail.
        core.set_datapack_enabled(&id, "m", "b.zip", true)
            .await
            .unwrap();
        assert!(packs.join(".disabled/a.zip").exists());
        assert!(packs.join("b.zip").exists());
        assert!(packs.join(".disabled/carpeta/pack.mcmeta").exists());
        assert!(
            core.set_datapack_enabled(&id, "m", "fantasma.zip", true)
                .await
                .is_err()
        );
        assert!(
            core.set_datapack_enabled(&id, "m", "../level.dat", true)
                .await
                .is_err()
        );
        assert!(
            core.set_datapack_enabled(&id, "m", ".disabled", true)
                .await
                .is_err()
        );

        core.remove_datapack(&id, "m", "a.zip").await.unwrap(); // desactivado
        core.remove_datapack(&id, "m", "b.zip").await.unwrap(); // activo
        core.remove_datapack(&id, "m", "carpeta").await.unwrap(); // carpeta desactivada
        assert!(core.list_datapacks(&id, "m").await.unwrap().is_empty());
        assert!(core.remove_datapack(&id, "m", "a.zip").await.is_err());
        assert!(core.list_datapacks(&id, "nada").await.is_err());
    }

    #[tokio::test]
    async fn datapacks_anadir_zip() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let world = core.instance_game_dir(&id).unwrap().join("saves/m");
        put_level(&world, &classic_level("M", 1));
        let fuera = tmp.path().join("descargas");
        fs::create_dir_all(&fuera).unwrap();
        fs::write(fuera.join("Terralith.zip"), "zip!").unwrap();
        fs::write(fuera.join("notas.txt"), "no").unwrap();

        // No datapacks folder yet: it creates it.
        let p = core
            .add_datapack(&id, "m", &fuera.join("Terralith.zip"))
            .await
            .unwrap();
        assert_eq!(
            (p.name.as_str(), p.enabled, p.is_dir, p.size_bytes),
            ("Terralith.zip", true, false, 4)
        );
        assert_eq!(
            fs::read(world.join("datapacks/Terralith.zip")).unwrap(),
            b"zip!"
        );
        // Repeated (also if disabled): error, it is not overwritten.
        assert!(
            core.add_datapack(&id, "m", &fuera.join("Terralith.zip"))
                .await
                .is_err()
        );
        core.set_datapack_enabled(&id, "m", "Terralith.zip", false)
            .await
            .unwrap();
        assert!(
            core.add_datapack(&id, "m", &fuera.join("Terralith.zip"))
                .await
                .is_err()
        );
        // Only .zip files that exist, and in a world that exists.
        assert!(
            core.add_datapack(&id, "m", &fuera.join("notas.txt"))
                .await
                .is_err()
        );
        assert!(
            core.add_datapack(&id, "m", &fuera.join("falta.zip"))
                .await
                .is_err()
        );
        assert!(
            core.add_datapack(&id, "nada", &fuera.join("Terralith.zip"))
                .await
                .is_err()
        );
        assert_eq!(core.list_datapacks(&id, "m").await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn capturas_ordenadas_y_borrado() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        assert!(core.list_screenshots(&id).await.unwrap().is_empty());
        let dir = core.instance_game_dir(&id).unwrap().join("screenshots");
        fs::create_dir_all(&dir).unwrap();
        for (name, secs) in [
            ("a.png", 1_000_000u64),
            ("b.png", 3_000_000),
            ("c.jpg", 2_000_000),
        ] {
            let path = dir.join(name);
            fs::write(&path, "img").unwrap();
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        fs::write(dir.join("notas.txt"), "no").unwrap();
        let list = core.list_screenshots(&id).await.unwrap();
        let names: Vec<_> = list.iter().map(|s| s.file.as_str()).collect();
        assert_eq!(names, ["b.png", "c.jpg", "a.png"]);
        assert_eq!(list[0].size, 3);
        assert_eq!(list[0].modified, Some(3_000_000));
        assert!(list[0].path.ends_with("screenshots/b.png"));

        core.delete_screenshot(&id, "b.png").await.unwrap();
        assert!(!dir.join("b.png").exists());
        assert!(core.delete_screenshot(&id, "b.png").await.is_err());
        assert!(core.delete_screenshot(&id, "../x.png").await.is_err());
        assert!(core.delete_screenshot(&id, "notas.txt").await.is_err());
        assert!(dir.join("notas.txt").exists());
    }

    /// On exFAT and network disks, macOS keeps the attributes of `a.png` in `._a.png`.
    #[tokio::test]
    async fn the_companion_files_of_macos_are_not_screenshots() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_game_dir(&id).unwrap().join("screenshots");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.png"), "img").unwrap();
        fs::write(dir.join("._a.png"), [0, 5, 0x16, 7, 0, 2, 0, 0]).unwrap();
        let list = core.list_screenshots(&id).await.unwrap();
        let names: Vec<_> = list.iter().map(|s| s.file.as_str()).collect();
        assert_eq!(names, ["a.png"]);
    }

    #[test]
    fn nbt_ida_y_vuelta_directa() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(LEVEL_DAT);
        let root = classic_level("Ida y vuelta", 7);
        write_level(&path, &root).unwrap();
        assert_eq!(read_level(&path).unwrap(), root);
        // Uncompressed is also read.
        let plain = tmp.path().join("plano.dat");
        fs::write(&plain, fastnbt::to_bytes(&root).unwrap()).unwrap();
        assert_eq!(read_level(&plain).unwrap(), root);
        assert!(read_level(&tmp.path().join("no-existe")).is_err());
    }

    /// A level.dat with 1 to about 3000 nesting levels and with `End` lists (plain or gzipped): it
    /// never panics or overflows the stack, and if it nests more than 128 levels or has an `End`
    /// list with elements it is an error.
    #[test]
    fn level_dat_anidado_o_con_listas_de_end() {
        use proptest::prelude::*;
        use proptest::test_runner::TestRunner;

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        TestRunner::new(crate::proptest_util::config(128))
            .run(
                &(crate::nbt::arbitrario::nbt(), any::<bool>()),
                |(n, gz)| {
                    let bytes = if gz {
                        use std::io::Write;
                        let mut e =
                            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                        e.write_all(&n.bytes).unwrap();
                        e.finish().unwrap()
                    } else {
                        n.bytes.clone()
                    };
                    fs::write(&path, bytes).unwrap();
                    let result = read_level(&path);
                    if n.debe_rechazarse() {
                        prop_assert!(result.is_err(), "profundidad {}", n.depth);
                    }
                    Ok(())
                },
            )
            .unwrap();
    }

    /// A level.dat with 100 000 nested compounds overflowed the stack (it aborted the process).
    /// With random bytes, error or value, no panic.
    #[test]
    fn level_dat_hostil() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        let mut deep = vec![0x0a, 0, 0];
        for _ in 0..100_000 {
            deep.extend_from_slice(&[0x0a, 0, 1, b'x']);
        }
        fs::write(&path, &deep).unwrap();
        assert!(read_level(&path).is_err());
        let mut seed = 0x9e37_79b9_u32;
        for len in 0..200 {
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    [0, 1, 8, 9, 10, 11, b'x'][(seed % 7) as usize]
                })
                .collect();
            fs::write(&path, [&[0x0a, 0, 0][..], &bytes].concat()).unwrap();
            let _ = read_level(&path);
        }
    }

    /// A gzip of a few KB with a list of millions of bytes was read whole: 56 bytes per element,
    /// hundreds of MB. Now it is an error without allocating anything.
    #[test]
    fn level_dat_con_una_lista_enorme_en_pocos_bytes() {
        use crate::nbt::arbitrario::{gzip, lista_de_bytes};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        let bomba = gzip(&lista_de_bytes(4_000_000));
        assert!(bomba.len() < 16 * 1024, "{} bytes", bomba.len());
        fs::write(&path, &bomba).unwrap();
        assert!(read_level(&path).is_err());
        // With few elements, the same file is read.
        fs::write(&path, gzip(&lista_de_bytes(1000))).unwrap();
        assert!(read_level(&path).is_ok());
    }

    /// The `level.dat` of a world with Forge (1.7.10 to 1.16) stores the id map of each registry as
    /// a list of `{K, V}` compounds: with a big pack that is tens of thousands of ids, and it still
    /// has to be read, listed and edited. 100 000 ids are about 50 MB of memory for `nbt`'s cap (64
    /// MiB).
    #[tokio::test]
    async fn level_dat_de_forge_con_muchos_ids_se_lee_y_se_edita() {
        let ids = |prefijo: &str, n: usize| {
            Value::List(
                (0..n)
                    .map(|i| nbt!({ "K": format!("{prefijo}:{i}"), "V": i as i32 }))
                    .collect(),
            )
        };
        let mut root = classic_level("Con Forge", 7);
        let Value::Compound(raiz) = &mut root else {
            unreachable!()
        };
        raiz.insert(
            "FML".into(),
            nbt!({
                "LoadingModList": [{ "ModId": "forge", "ModVersion": "14.23.5.2860" }],
                "Registries": {
                    "minecraft:block": { "ids": ids("mod:bloque", 20_000) },
                    "minecraft:item": { "ids": ids("mod:objeto", 80_000) }
                }
            }),
        );
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        put_level(&saves.join("Forge"), &root);

        let lista = core.list_worlds(&id).await.unwrap();
        assert_eq!(lista.len(), 1);
        assert_eq!(lista[0].error, None);
        assert_eq!(lista[0].name, "Con Forge");
        assert_eq!(
            read_level(&saves.join("Forge").join(LEVEL_DAT)).unwrap(),
            root
        );
        let editado = core
            .update_world(
                &id,
                "Forge",
                WorldPatch {
                    difficulty: Some(Difficulty::Hard),
                    ..WorldPatch::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(editado.error, None);
        assert_eq!(editado.difficulty, Some(Difficulty::Hard));
    }

    /// Plain NBT with an array of `n` bytes: `n + 12` bytes in total.
    fn array_plano(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, 0x07, 0, 1, b'x'];
        b.extend_from_slice(&(n as i32).to_be_bytes());
        b.extend(std::iter::repeat_n(0, n));
        b.push(0);
        b
    }

    /// A 17 MiB gzip of zeros inside a well-formed byte array: decompressed it exceeds what is read
    /// from a level.dat.
    #[test]
    fn level_dat_descomprimido_enorme() {
        use crate::nbt::arbitrario::gzip;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        fs::write(&path, gzip(&array_plano(17 * 1024 * 1024))).unwrap();
        let err = read_level(&path).unwrap_err().to_string();
        assert!(err.contains("over 16 MiB"), "{err}");
        fs::write(&path, gzip(&array_plano(1024 * 1024))).unwrap();
        assert!(read_level(&path).is_ok());
    }

    /// Writing what was read keeps it, also with an uncompressed level.dat of more than 16 MiB: it
    /// was read whole (no cap), `write_level` saved it with gzip and the next read cut it at 16 MiB
    /// and failed, leaving a world that could not be listed or edited. Now it is an error on
    /// reading, like its compressed version, and what fits goes back and forth.
    #[test]
    fn level_dat_plano_enorme_no_rompe_la_ida_y_vuelta() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        let tope = MAX_LEVEL_BYTES as usize;
        // Right at the cap: it is read, written and read again the same.
        fs::write(&path, array_plano(tope - 12)).unwrap();
        let leido = read_level(&path).unwrap();
        write_level(&path, &leido).unwrap();
        assert_eq!(read_level(&path).unwrap(), leido);
        // One byte more: size error (not an `eof` on the next read).
        fs::write(&path, array_plano(tope - 11)).unwrap();
        let err = read_level(&path).unwrap_err().to_string();
        assert!(err.contains("over 16 MiB"), "{err}");
        fs::write(&path, array_plano(17 * 1024 * 1024)).unwrap();
        assert!(read_level(&path).is_err());
    }

    /// A value that serialized exceeds the cap is not written: it would leave a level.dat that
    /// `read_level` rejects. The file that was there stays as it is.
    #[test]
    fn write_level_no_escribe_lo_que_no_se_puede_volver_a_leer() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        let bueno = classic_level("Bueno", 1);
        write_level(&path, &bueno).unwrap();
        let antes = fs::read(&path).unwrap();
        let grande = nbt!({ "x": fastnbt::ByteArray::new(vec![0i8; 17 * 1024 * 1024]) });
        assert!(write_level(&path, &grande).is_err());
        assert_eq!(fs::read(&path).unwrap(), antes);
        let nombres: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(nombres, ["level.dat"], "sin level.dat_old ni temporales");
    }

    /// Plain NBT with root `{<nombre>: <texto>}`; strings go as they are (ordinary UTF-8, without
    /// going through `fastnbt`, which would truncate their length).
    fn plano_con_texto(nombre: &str, texto: &str) -> Vec<u8> {
        let mut v = vec![0x0a, 0, 0, 0x08];
        v.extend((nombre.len() as u16).to_be_bytes());
        v.extend(nombre.as_bytes());
        v.extend((texto.len() as u16).to_be_bytes());
        v.extend(texto.as_bytes());
        v.push(0);
        v
    }

    /// `read_level` accepts ordinary UTF-8 strings (stray NULs, 4-byte emojis) that take more when
    /// written in CESU-8: 40 000 NULs are 80 000 bytes and 16 383 emojis, 98 298. More than 65 535
    /// bytes do not fit in the string length: `write_level` gives an error and touches nothing,
    /// instead of writing a level.dat that can no longer be read.
    #[test]
    fn write_level_no_trunca_un_texto_que_crece_al_escribirse() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        let nul = "\0".repeat(40_000);
        let emojis = "😀".repeat(16_383);
        let largo_en_el_nombre = [
            ("x", nul.as_str()),
            ("x", emojis.as_str()),
            (nul.as_str(), ""),
        ];
        for (nombre, texto) in largo_en_el_nombre {
            fs::write(&path, plano_con_texto(nombre, texto)).unwrap();
            let leido = read_level(&path).unwrap();
            let antes = fs::read(&path).unwrap();
            let err = write_level(&path, &leido).unwrap_err().to_string();
            assert!(err.contains("exceeds 65535"), "{err}");
            assert_eq!(fs::read(&path).unwrap(), antes);
            assert_eq!(read_level(&path).unwrap(), leido);
            let nombres: Vec<_> = fs::read_dir(tmp.path()).unwrap().collect();
            assert_eq!(nombres.len(), 1, "sin level.dat_old ni temporales");
        }
    }

    /// The exact edge: what just fits in 65 535 bytes already in CESU-8 is written and read the
    /// same (if the byte count came up short, the read would fail); one byte more, no.
    #[test]
    fn un_texto_justo_en_el_tope_de_longitud_va_y_vuelve() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        let justos = [
            "\0".repeat(32_767),                // 2 bytes each (65 534)
            "…".repeat(21_845),                 // 3 bytes (65 535)
            "😀".repeat(10_922),                // 4 when reading, 6 when writing (65 532)
            format!("{}é", "a".repeat(65_533)), // 65 535
        ];
        for texto in justos {
            fs::write(&path, plano_con_texto("x", &texto)).unwrap();
            let leido = read_level(&path).unwrap();
            write_level(&path, &leido).unwrap();
            assert_eq!(read_level(&path).unwrap(), leido);
        }
        // Those that do not grow when written (…) cannot get through: they would no longer fit when
        // reading.
        let pasado = ["\0".repeat(32_768), "😀".repeat(10_923)];
        for texto in pasado {
            fs::write(&path, plano_con_texto("x", &texto)).unwrap();
            let leido = read_level(&path).unwrap();
            assert!(write_level(&path, &leido).is_err());
        }
    }

    /// In the product: editing a world with a plain level.dat of more than 16 MiB gives an error
    /// and leaves it intact (before, it rewrote it with gzip and Shard could no longer list or edit
    /// it). With the same world smaller, it is edited.
    #[tokio::test]
    async fn editar_un_mundo_con_level_dat_plano_enorme_no_lo_rompe() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        let con_relleno = |mib: usize| {
            let mut root = classic_level("Grande", 7);
            let Value::Compound(raiz) = &mut root else {
                unreachable!()
            };
            let Some(Value::Compound(data)) = raiz.get_mut("Data") else {
                unreachable!()
            };
            data.insert(
                "Relleno".into(),
                Value::ByteArray(ByteArray::new(vec![0; mib * 1024 * 1024])),
            );
            fastnbt::to_bytes(&root).unwrap()
        };
        let patch = || WorldPatch {
            difficulty: Some(Difficulty::Hard),
            ..WorldPatch::default()
        };
        let dir = saves.join("Pequeno");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(LEVEL_DAT), con_relleno(1)).unwrap();
        let editado = core.update_world(&id, "Pequeno", patch()).await.unwrap();
        assert_eq!(editado.difficulty, Some(Difficulty::Hard));

        let dir = saves.join("Grande");
        fs::create_dir_all(&dir).unwrap();
        let bytes = con_relleno(17);
        fs::write(dir.join(LEVEL_DAT), &bytes).unwrap();
        assert!(core.update_world(&id, "Grande", patch()).await.is_err());
        assert_eq!(fs::read(dir.join(LEVEL_DAT)).unwrap(), bytes);
        assert!(!dir.join("level.dat_old").exists());
    }

    /// What weighs in memory is not only how many elements it has: 2^19-1 compounds with one field
    /// (about 215 MB alive) or lists of one element fit in a few KB of gzip and passed the element
    /// cap. With fewer, it is read and goes back and forth.
    #[test]
    fn level_dat_con_compuestos_o_listas_pequenos_en_pocos_bytes() {
        use crate::nbt::arbitrario::{compuestos_de_un_campo, gzip, listas_de_un_elemento};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("level.dat");
        for forma in [compuestos_de_un_campo, listas_de_un_elemento] {
            let bomba = gzip(&forma((1 << 19) - 1));
            assert!(bomba.len() < 16 * 1024, "{} bytes", bomba.len());
            fs::write(&path, &bomba).unwrap();
            assert!(read_level(&path).is_err());
            fs::write(&path, gzip(&forma(1000))).unwrap();
            let leido = read_level(&path).unwrap();
            write_level(&path, &leido).unwrap();
            assert_eq!(read_level(&path).unwrap(), leido);
        }
    }

    /// Two changes to one world at once (two clicks, or the app and the CLI) both stay.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_changes_to_a_world_at_once_both_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let app = core(tmp.path()).await;
        let id = instance(&app, "Pruebas").await;
        let cli = core(tmp.path()).await;
        let path = app
            .instance_game_dir(&id)
            .unwrap()
            .join("saves/m/level.dat");
        // Big, so that saving takes long enough for the two to overlap.
        let mut level = classic_level("M", 1);
        let noise = (0..150_000).map(|_| fastrand::i64(..)).collect();
        data_mut(&mut level, &path)
            .unwrap()
            .insert("Noise".into(), Value::LongArray(LongArray::new(noise)));
        for other in [&app, &cli] {
            put_level(path.parent().unwrap(), &level);
            let mode = WorldPatch {
                game_mode: Some(GameMode::Creative),
                ..WorldPatch::default()
            };
            let cheats = WorldPatch {
                allow_commands: Some(true),
                ..WorldPatch::default()
            };
            let (a, b) = tokio::join!(
                app.update_world(&id, "m", mode),
                other.update_world(&id, "m", cheats)
            );
            a.unwrap();
            b.unwrap();
            let world = app.list_worlds(&id).await.unwrap().remove(0);
            assert_eq!(
                (world.game_mode, world.cheats),
                (Some(GameMode::Creative), Some(true))
            );
        }
    }

    /// The game renames `level.dat` to `level.dat_old` before putting the new one: cut in between,
    /// only the old one is left. The game still lists that world, and so does Shard.
    #[tokio::test]
    async fn a_world_with_only_the_previous_level_dat_is_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let dir = core.instance_game_dir(&id).unwrap().join("saves/m");
        put_level(&dir, &classic_level("M", 1));
        fs::rename(dir.join(LEVEL_DAT), dir.join("level.dat_old")).unwrap();

        let list = core.list_worlds(&id).await.unwrap();
        let names: Vec<_> = list.iter().map(|w| (&*w.folder, &*w.name)).collect();
        assert_eq!(names, [("m", "M")]);
        // And what the panel offers for it works.
        assert_eq!(core.rename_world(&id, "m", "N").await.unwrap().name, "N");
    }

    /// On a disk that ignores case (macOS, Windows) `Pack.zip` active and `pack.zip` disabled are
    /// two rows: removing the disabled one leaves the active one.
    #[tokio::test]
    async fn removing_a_disabled_datapack_keeps_the_active_one_with_other_case() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("case"), "").unwrap();
        if !tmp.path().join("CASE").exists() {
            // This disk tells them apart: nothing to test.
            return;
        }
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let world = core.instance_game_dir(&id).unwrap().join("saves/m");
        put_level(&world, &classic_level("M", 1));
        let packs = world.join("datapacks");
        fs::create_dir_all(packs.join(DISABLED_DIR)).unwrap();
        fs::write(packs.join("Pack.zip"), "new").unwrap();
        fs::write(packs.join(DISABLED_DIR).join("pack.zip"), "old").unwrap();
        let rows = |list: Vec<DatapackInfo>| -> Vec<_> {
            list.into_iter().map(|p| (p.name, p.enabled)).collect()
        };
        let list = rows(core.list_datapacks(&id, "m").await.unwrap());
        assert_eq!(
            list,
            [("Pack.zip".into(), true), ("pack.zip".into(), false)]
        );

        core.remove_datapack(&id, "m", "pack.zip").await.unwrap();

        let list = rows(core.list_datapacks(&id, "m").await.unwrap());
        assert_eq!(list, [("Pack.zip".into(), true)]);
    }

    /// A junction `link` to the folder `target`, which needs no permission.
    #[cfg(windows)]
    fn junction(target: &Path, link: &Path) {
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            // `cmd` takes a `/` in a path for an option.
            .args([link, target].map(|p| p.components().collect::<PathBuf>()))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    /// `saves/` is a link to a disk that is not connected: that is not having no worlds.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_unplugged_worlds_disk_is_not_an_empty_list() {
        let (tmp, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        put_level(&disk.path().join("mounted/m"), &classic_level("M", 1));
        let game = core.instance_game_dir(&id).unwrap();
        fs::create_dir_all(&game).unwrap();
        std::os::unix::fs::symlink(disk.path().join("mounted"), game.join("saves")).unwrap();
        assert_eq!(core.list_worlds(&id).await.unwrap().len(), 1);

        fs::rename(disk.path().join("mounted"), disk.path().join("away")).unwrap();
        core.list_worlds(&id).await.unwrap_err();
    }

    /// A world or a datapack that is a link to a folder elsewhere: deleting it removes the link
    /// and leaves the folder. On Windows that needs `remove_dir`.
    #[cfg(windows)]
    #[tokio::test]
    async fn deleting_a_linked_world_removes_only_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        fs::create_dir_all(&saves).unwrap();
        put_level(&outside.path().join("m"), &classic_level("M", 1));
        junction(&outside.path().join("m"), &saves.join("m"));
        assert_eq!(core.list_worlds(&id).await.unwrap().len(), 1);

        core.delete_world(&id, "m").await.unwrap();

        assert!(fs::symlink_metadata(saves.join("m")).is_err());
        assert!(outside.path().join("m/level.dat").is_file());
    }

    /// See [`deleting_a_linked_world_removes_only_the_link`].
    #[cfg(windows)]
    #[tokio::test]
    async fn removing_a_linked_datapack_removes_only_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let id = instance(&core, "Pruebas").await;
        let world = core.instance_game_dir(&id).unwrap().join("saves/m");
        put_level(&world, &classic_level("M", 1));
        let pack = outside.path().join("pack");
        fs::create_dir_all(pack.join("data")).unwrap();
        fs::write(pack.join("pack.mcmeta"), "{}").unwrap();
        fs::create_dir_all(world.join("datapacks")).unwrap();
        let link = world.join("datapacks/pack");
        junction(&pack, &link);
        assert_eq!(core.list_datapacks(&id, "m").await.unwrap().len(), 1);

        core.remove_datapack(&id, "m", "pack").await.unwrap();

        assert!(fs::symlink_metadata(&link).is_err());
        assert!(pack.join("pack.mcmeta").is_file());
    }
}
