//! What the page gets of a world: a summary, made once when it is opened, and its region files.
//! Everything is only read, and nothing outside the folder of the world is.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use fastnbt::Value;
use serde::Serialize;
use serde_json::json;

use super::{ViewerTexts, WorldViewError};
use crate::world::{compound, data_ref, int_of, level_to_read, read_level};
use crate::{Error, Result};

/// The overworld: since 26.1, and before.
const REGION_DIRS: [&str; 2] = ["dimensions/minecraft/overworld/region", "region"];
/// The players: since 26.1, and before.
const PLAYER_DIRS: [&str; 2] = ["players/data", "playerdata"];
/// First version (17w47a) that names the blocks in each chunk, which is what the page reads.
const FIRST_DATA_VERSION: i64 = 1451;
/// The game ends at 30 million blocks: no region is further than this.
const FURTHEST_REGION: i32 = 60_000;
/// No region that the game writes gets near this.
const MAX_REGION_BYTES: u64 = 256 << 20;
/// Start of a region file: where each of its 32x32 chunks is, 4 bytes each.
const HEADER_BYTES: usize = 4096;

pub(super) struct Save {
    /// Without symbolic links.
    root: PathBuf,
    regions: PathBuf,
    /// `world.json` and `texts.json`.
    pub summary: String,
    pub texts: String,
}

#[derive(Serialize)]
struct Player {
    x: f64,
    y: f64,
    z: f64,
    rotation: f64,
}

impl Save {
    pub fn open(dir: &Path, folder: &str, texts: &ViewerTexts) -> Result<Self, WorldViewError> {
        let root = fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
        let level = level_to_read(&root);
        inside(&root, &level).map_err(|e| Error::io(&level, e))?;
        let level = read_level(&level)?;
        let data = data_ref(&level)
            .ok_or_else(|| Error::InvalidInput("level.dat has no Data compound".into()))?;
        let data_version = data.get("DataVersion").and_then(int_of).unwrap_or(0);
        if data_version < FIRST_DATA_VERSION {
            return Err(WorldViewError::TooOld);
        }
        let (regions, index) = REGION_DIRS
            .iter()
            .map(|sub| (root.join(sub), index_regions(&root, &root.join(sub))))
            .find(|(_, index)| !index.is_empty())
            .ok_or(WorldViewError::NoChunks)?;
        let (player, elsewhere) = match last_player(&root, data) {
            Some((dimension, player)) => match dimension.as_str() {
                "minecraft:overworld" => (Some(player), None),
                "minecraft:the_nether" => (None, Some("nether")),
                "minecraft:the_end" => (None, Some("end")),
                _ => (None, Some("other")),
            },
            None => (None, None),
        };
        let summary = json!({
            "name": text(data.get("LevelName")).unwrap_or(folder),
            "version": compound(data, "Version").and_then(|v| text(v.get("Name"))).unwrap_or(""),
            "player": player,
            "elsewhere": elsewhere,
            "spawn": spawn(data),
            "regions": index,
        });
        Ok(Self {
            root,
            regions,
            summary: summary.to_string(),
            texts: json!(texts).to_string(),
        })
    }

    pub fn exists(&self) -> bool {
        self.root.is_dir()
    }

    /// A region file and its size, or nothing if it is not there or is not one.
    pub fn region(&self, x: i32, z: i32) -> Option<(File, u64)> {
        if !is_in_the_world(x, z) {
            return None;
        }
        let path = self.regions.join(format!("r.{x}.{z}.mca"));
        let (file, size) = open_inside(&self.root, &path).ok()?;
        (size <= MAX_REGION_BYTES).then_some((file, size))
    }
}

fn is_in_the_world(x: i32, z: i32) -> bool {
    [x, z]
        .iter()
        .all(|n| n.unsigned_abs() <= FURTHEST_REGION as u32)
}

/// The real path of a file, that must be in the folder of the world: a link inside it could point
/// to anything in the PC.
fn inside(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let real = fs::canonicalize(path)?;
    if real.starts_with(root) && real.is_file() {
        Ok(real)
    } else {
        Err(io::ErrorKind::NotFound.into())
    }
}

/// Opens a file of the world to read it. On Windows the standard library already lets the game
/// read, write and delete it meanwhile.
fn open_inside(root: &Path, path: &Path) -> io::Result<(File, u64)> {
    let mut options = OpenOptions::new();
    options.read(true);
    // If it was swapped since the check: neither a link nor a pipe that never answers.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let file = options.open(inside(root, path)?)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok((file, meta.len()))
}

/// `r.<x>.<z>.mca`, written the way the game does.
fn region_of(name: &str) -> Option<(i32, i32)> {
    let (x, z) = name
        .strip_prefix("r.")?
        .strip_suffix(".mca")?
        .split_once('.')?;
    let (x, z) = (super::http::integer(x)?, super::http::integer(z)?);
    is_in_the_world(x, z).then_some((x, z))
}

/// Which parts of the world there are: for each region file, a bit for every square of 4x4 chunks
/// that has some, in hexadecimal. It only reads the start of each file.
fn index_regions(root: &Path, dir: &Path) -> Vec<(i32, i32, String)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut index: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let (x, z) = region_of(entry.file_name().to_str()?)?;
            let (mut file, _) = open_inside(root, &entry.path()).ok()?;
            let mut header = [0; HEADER_BYTES];
            file.read_exact(&mut header).ok()?;
            let squares = squares_with_chunks(&header);
            (squares != 0).then(|| (x, z, format!("{squares:016x}")))
        })
        .collect();
    index.sort_unstable();
    index
}

fn squares_with_chunks(header: &[u8; HEADER_BYTES]) -> u64 {
    let mut squares = 0;
    for (i, place) in header.as_chunks::<4>().0.iter().enumerate() {
        if place[..3] != [0; 3] {
            let (x, z) = (i % 32, i / 32);
            squares |= 1 << (x / 4 + z / 4 * 8);
        }
    }
    squares
}

fn text(value: Option<&Value>) -> Option<&str> {
    match value {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s),
        _ => None,
    }
}

fn numbers(value: Option<&Value>) -> Vec<f64> {
    match value {
        Some(Value::List(list)) => list.iter().filter_map(Value::as_f64).collect(),
        Some(Value::IntArray(array)) => array.iter().map(|n| f64::from(*n)).collect(),
        _ => Vec::new(),
    }
}

/// A place where the game can be: the numbers come from a file that could say anything.
fn place(numbers: &[f64]) -> Option<[f64; 3]> {
    match numbers {
        &[x, y, z] if [x, y, z].iter().all(|n| n.abs() <= 3.2e7) => Some([x, y, z]),
        _ => None,
    }
}

/// Where the world starts.
fn spawn(data: &HashMap<String, Value>) -> [f64; 3] {
    let new = compound(data, "spawn").and_then(|spawn| place(&numbers(spawn.get("pos"))));
    let old = || {
        let axes = ["SpawnX", "SpawnY", "SpawnZ"];
        let axes = axes.map(|key| data.get(key).and_then(int_of).map(|n| n as f64));
        place(&axes.into_iter().flatten().collect::<Vec<_>>())
    };
    new.or_else(old).unwrap_or([0.0, 80.0, 0.0])
}

/// The player of `level.dat` or, if it has none, the one that played last; with its dimension.
fn last_player(root: &Path, data: &HashMap<String, Value>) -> Option<(String, Player)> {
    if let Some(player) = compound(data, "Player") {
        return player_of(player);
    }
    let newest = PLAYER_DIRS
        .iter()
        .filter_map(|dir| fs::read_dir(root.join(dir)).ok())
        .flat_map(|entries| entries.flatten())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "dat"))
        .filter_map(|path| inside(root, &path).ok())
        .max_by_key(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())?;
    match read_level(&newest).ok()? {
        Value::Compound(player) => player_of(&player),
        _ => None,
    }
}

fn player_of(player: &HashMap<String, Value>) -> Option<(String, Player)> {
    let [x, y, z] = place(&numbers(player.get("Pos")))?;
    let dimension = match player.get("Dimension") {
        Some(Value::String(name)) => name.clone(),
        // Until 1.15 they were numbers.
        Some(number) => match int_of(number) {
            Some(-1) => "minecraft:the_nether".into(),
            Some(1) => "minecraft:the_end".into(),
            _ => "minecraft:overworld".into(),
        },
        None => "minecraft:overworld".into(),
    };
    let rotation = numbers(player.get("Rotation"));
    let rotation = rotation.first().copied().filter(|n| n.is_finite());
    let rotation = rotation.unwrap_or(0.0);
    Some((dimension, Player { x, y, z, rotation }))
}
