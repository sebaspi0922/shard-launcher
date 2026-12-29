//! `upgrade.json`, next to `instance.json`: which pack the instance came from and what that pack
//! brought. Without it nobody can tell the files of the pack from the person's. It is a file of its
//! own because an older Shard writes `content.json` again without the fields it does not know.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::content::modpack::PackFormat;
use crate::doctor::metadata::{JarMeta, read_jar};
use crate::fsutil::read_json;
use crate::instance::GameVersion;
use crate::paths::safe_join;
use crate::{Error, Result};

pub(crate) const RECORD_FILE: &str = "upgrade.json";
const RECORD_SCHEMA: u32 = 1;

type Extra = serde_json::Map<String, serde_json::Value>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct UpgradeRecord {
    #[serde(default)]
    pub schema: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<PackRecord>,
    /// Mods that an upgrade turned off for not having a version: the next one turns them on again,
    /// unlike those that the person turned off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turned_off: Vec<TurnedOff>,
    /// What a newer Shard wrote.
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct TurnedOff {
    /// Name in `mods/`, without `.disabled`.
    pub file: String,
    pub sha1: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PackRecord {
    pub format: PackFormat,
    pub name: String,
    /// Of the `.mrpack` or the zip: it is how Modrinth and CurseForge say which version it is.
    pub sha1: String,
    /// The id of the file on CurseForge, if its address gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curseforge_file: Option<u64>,
    pub game: GameVersion,
    pub files: Vec<PackFile>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A file as the pack left it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PackFile {
    /// Path in `game/`, with `/`.
    pub path: String,
    pub sha1: String,
    /// `modrinth` or `curseforge`, with the id of the project there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<(String, String)>,
    /// The mods of a jar of no known project, to recognize its next version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<String>,
}

impl UpgradeRecord {
    /// A damaged or missing file is an instance of unknown origin. It can come in a backup made
    /// elsewhere: a path that leaves `game/` is as if it were not there.
    pub async fn load(instance_dir: &Path) -> Self {
        let path = instance_dir.join(RECORD_FILE);
        let mut record: Self = read_json(&path)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "unreadable upgrade.json; ignored");
                None
            })
            .unwrap_or_default();
        if let Some(pack) = &mut record.pack {
            pack.files
                .retain(|f| safe_join(Path::new(""), &f.path).is_ok());
        }
        record
    }

    pub fn new(pack: Option<PackRecord>) -> Self {
        Self {
            schema: RECORD_SCHEMA,
            pack,
            ..Self::default()
        }
    }
}

/// A SHA-1 that somebody else wrote, if it is one: it names a file in the cache of the upgrades.
pub(crate) fn checked_sha1(text: &str) -> Option<String> {
    let hash = text.trim();
    let is_one = hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    is_one.then(|| hash.to_ascii_lowercase())
}

pub(crate) fn sha1_of(mut from: impl std::io::Read) -> std::io::Result<String> {
    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match from.read(&mut buf)? {
            0 => return Ok(hex::encode(hasher.finalize())),
            n => hasher.update(&buf[..n]),
        }
    }
}

/// The ids of the mods that a jar has on its own, not those nested in it.
pub(crate) fn mod_ids(meta: &JarMeta) -> Vec<String> {
    match meta {
        JarMeta::Mods { mods, .. } => mods.iter().map(|m| m.id.clone()).collect(),
        JarMeta::Corrupt { .. } => Vec::new(),
    }
}

/// Everything in `game_dir`, where a pack has just been put together. `projects` says the project of
/// each path that has one.
pub(crate) fn files_in(
    game_dir: &Path,
    projects: &BTreeMap<String, (String, String)>,
) -> Result<Vec<PackFile>> {
    let mut files = Vec::new();
    let mut dirs: Vec<(PathBuf, String)> = vec![(game_dir.to_owned(), String::new())];
    while let Some((dir, prefix)) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
            let entry = entry.map_err(|e| Error::io(&dir, e))?;
            let at = entry.path();
            let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type().map_err(|e| Error::io(&at, e))?.is_dir() {
                dirs.push((at, format!("{path}/")));
                continue;
            }
            let sha1 = std::fs::File::open(&at)
                .and_then(sha1_of)
                .map_err(|e| Error::io(&at, e))?;
            let project = projects.get(&path).cloned();
            let jar = path.trim_end_matches(".disabled").ends_with(".jar");
            let mods = if project.is_none() && jar && path.starts_with("mods/") {
                mod_ids(&read_jar(&at, &path, true))
            } else {
                Vec::new()
            };
            files.push(PackFile {
                path,
                sha1,
                project,
                mods,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}
