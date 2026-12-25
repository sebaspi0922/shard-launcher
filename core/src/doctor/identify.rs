//! Identification by hash of an instance's content (mods, resource packs and
//! shaders): SHA-1 against Modrinth (`POST /version_files`, in batch) and, if there is
//! a key, the CurseForge fingerprint. Everything is kept in a local cache, so without
//! network what was identified once is still known.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::content::curseforge::fingerprint_reader;
use crate::content::{Content, ContentKind, ContentVersion, InstalledContent, Source, disk_path};
use crate::fsutil::{blocking, mtime_secs, now_secs, read_json, write_json};
use crate::{Error, Result};

const CACHE_SCHEMA: u32 = 1;
/// A file that nobody recognized is asked about again after this time.
const UNKNOWN_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

/// Which project and version a file is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub source: Source,
    pub project_id: String,
    pub project_name: Option<String>,
    pub version_id: String,
    pub version_number: String,
    /// Minecraft versions that the platform declares (not always reliable).
    pub mc_versions: Vec<String>,
    pub loaders: Vec<String>,
}

impl Origin {
    fn from_version(v: &ContentVersion) -> Self {
        Self {
            source: v.source,
            project_id: v.project_id.clone(),
            project_name: None,
            version_id: v.id.clone(),
            version_number: v.version_number.clone(),
            mc_versions: v.mc_versions.clone(),
            loaders: v.loaders.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IdentifiedFile {
    pub kind: ContentKind,
    /// Name without `.disabled`.
    pub file: String,
    pub enabled: bool,
    pub sha1: String,
    /// `None` if neither Modrinth nor CurseForge knows it (or it has not been asked yet).
    pub origin: Option<Origin>,
    /// The response came from the cache, not the network.
    pub cached: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Identification {
    pub files: Vec<IdentifiedFile>,
    /// The network could not be asked (no connection or offline mode): what is not cached
    /// stays unidentified.
    pub offline: bool,
    pub warnings: Vec<String>,
}

impl Identification {
    /// The file (without `.disabled`) of a project, if present.
    pub fn by_file(&self, file: &str) -> Option<&IdentifiedFile> {
        let file = file.strip_suffix(".disabled").unwrap_or(file);
        self.files.iter().find(|f| f.file == file)
    }
}

/// `cache/doctor-identity.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    schema: u32,
    /// Absolute path -> file hash, valid as long as size and date do not change.
    #[serde(default)]
    hashes: BTreeMap<String, HashEntry>,
    /// SHA-1 -> what is known about it.
    #[serde(default)]
    known: BTreeMap<String, KnownEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HashEntry {
    size: u64,
    mtime: u64,
    sha1: String,
    #[serde(default)]
    fingerprint: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KnownEntry {
    origin: Option<Origin>,
    /// Seconds since 1970 of the last query.
    checked_at: u64,
}

/// SHA-1 of the file and, if requested, its CurseForge fingerprint.
async fn hash_file(path: &Path, want_fingerprint: bool) -> Result<(String, Option<u32>)> {
    let path = path.to_path_buf();
    blocking(move || {
        let io = |e| Error::io(&path, e);
        let mut f = std::fs::File::open(&path).map_err(io)?;
        let mut sha1 = Sha1::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => sha1.update(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(io(e)),
            }
        }
        let fp = if want_fingerprint {
            f.rewind().map_err(io)?;
            Some(fingerprint_reader(&mut f).map_err(io)?)
        } else {
            None
        };
        Ok((hex::encode(sha1.finalize()), fp))
    })
    .await
}

fn is_identifiable(item: &InstalledContent) -> bool {
    !item.is_dir
        && matches!(
            item.kind,
            ContentKind::Mod | ContentKind::ResourcePack | ContentKind::Shader
        )
}

impl Content {
    fn identity_cache_path(&self) -> PathBuf {
        self.core
            .paths()
            .root()
            .join("cache")
            .join("doctor-identity.json")
    }

    /// Identifies by hash the instance's mods, resource packs and shaders.
    /// With `online = false` (or without network) it uses only the cache.
    pub async fn identify_files(&self, instance: &str, online: bool) -> Result<Identification> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let items: Vec<InstalledContent> = self
            .list_disk(&inst.id)
            .await?
            .into_iter()
            .filter(is_identifiable)
            .collect();

        let cache_path = self.identity_cache_path();
        let mut cache: Cache = read_json(&cache_path).await?.unwrap_or_default();
        let use_cf = online && self.core.has_curseforge_key().await.unwrap_or(false);

        // 1. Hash of each file (reuses the one from the cache if it did not change).
        let mut hashed: Vec<(InstalledContent, String, Option<u32>)> = Vec::new();
        for item in items {
            // A file whose path cannot be told from its name does not stop the others.
            let Ok(path) = disk_path(&game_dir, item.kind, &item.file, item.enabled) else {
                tracing::warn!(file = %item.file, "not identified: its path is not known");
                continue;
            };
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|e| Error::io(&path, e))?;
            let key = path.to_string_lossy().into_owned();
            let (size, mtime) = (meta.len(), mtime_secs(&meta).unwrap_or(0) as u64);
            let reuse = cache.hashes.get(&key).filter(|h| {
                h.size == size && h.mtime == mtime && (!use_cf || h.fingerprint.is_some())
            });
            let (sha1, fp) = match reuse {
                Some(h) => (h.sha1.clone(), h.fingerprint),
                None => {
                    let (sha1, fp) = hash_file(&path, use_cf).await?;
                    cache.hashes.insert(
                        key,
                        HashEntry {
                            size,
                            mtime,
                            sha1: sha1.clone(),
                            fingerprint: fp,
                        },
                    );
                    (sha1, fp)
                }
            };
            hashed.push((item, sha1, fp));
        }

        // 2. What is still unknown (or the unknown that has already expired).
        let now = now_secs() as u64;
        let pending = |cache: &Cache, sha1: &str| match cache.known.get(sha1) {
            None => true,
            Some(k) => {
                k.origin.is_none() && now.saturating_sub(k.checked_at) >= UNKNOWN_TTL.as_secs()
            }
        };
        let mut result = Identification::default();
        let mut asked: Vec<String> = Vec::new();
        let to_ask: Vec<String> = {
            let mut v: Vec<String> = hashed
                .iter()
                .filter(|(_, h, _)| pending(&cache, h))
                .map(|(_, h, _)| h.clone())
                .collect();
            v.sort();
            v.dedup();
            v
        };
        if !to_ask.is_empty() {
            if !online || self.core.http().is_offline() {
                result.offline = true;
            } else {
                match self.ask_modrinth(&to_ask).await {
                    Ok(found) => {
                        for sha1 in &to_ask {
                            let origin = found.get(sha1).cloned();
                            cache.known.insert(
                                sha1.clone(),
                                KnownEntry {
                                    origin,
                                    checked_at: now,
                                },
                            );
                        }
                        asked = to_ask.clone();
                    }
                    Err(e) => {
                        result.offline = true;
                        result
                            .warnings
                            .push(format!("could not query Modrinth: {e}"));
                    }
                }
                if use_cf && !result.offline {
                    let missing: Vec<(String, u32)> = hashed
                        .iter()
                        .filter(|(_, h, _)| {
                            asked.contains(h)
                                && cache.known.get(h).is_some_and(|k| k.origin.is_none())
                        })
                        .filter_map(|(_, h, fp)| fp.map(|fp| (h.clone(), fp)))
                        .collect();
                    if let Err(e) = self.ask_curseforge(&missing, &mut cache, now).await {
                        result
                            .warnings
                            .push(format!("could not query CurseForge: {e}"));
                    }
                }
            }
        }

        // 3. Result: cache, and if not, what `content.json` says.
        for (item, sha1, _) in hashed {
            let known = cache.known.get(&sha1).and_then(|k| k.origin.clone());
            let cached = !asked.contains(&sha1);
            let origin = known.or_else(|| tracked_origin(&item, &sha1));
            result.files.push(IdentifiedFile {
                kind: item.kind,
                file: item.file,
                enabled: item.enabled,
                sha1,
                origin,
                cached,
            });
        }

        // Only the hashes of files that still exist (also those of other instances) and what
        // is known about those hashes are saved.
        let alive: Vec<String> = result
            .files
            .iter()
            .filter_map(|f| {
                disk_path(&game_dir, f.kind, &f.file, f.enabled)
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .collect();
        let prefix = game_dir.to_string_lossy().into_owned();
        cache.hashes.retain(|k, _| {
            if k.starts_with(&prefix) {
                alive.contains(k)
            } else {
                Path::new(k).exists()
            }
        });
        let used: HashSet<&str> = cache.hashes.values().map(|h| h.sha1.as_str()).collect();
        cache.known.retain(|sha1, _| used.contains(sha1.as_str()));
        cache.schema = CACHE_SCHEMA;
        write_json(&cache_path, &cache).await?;
        Ok(result)
    }

    async fn ask_modrinth(&self, hashes: &[String]) -> Result<HashMap<String, Origin>> {
        let versions = self.modrinth.versions_by_hashes(hashes).await?;
        let mut ids: Vec<String> = versions.values().map(|v| v.project_id.clone()).collect();
        ids.sort();
        ids.dedup();
        // The name is an extra: if it fails, it is identified anyway.
        let names: HashMap<String, String> = match self.modrinth.projects(&ids).await {
            Ok(p) => p.into_iter().map(|p| (p.id, p.title)).collect(),
            Err(e) => {
                tracing::debug!(error = %e, "no Modrinth project names");
                HashMap::new()
            }
        };
        Ok(versions
            .iter()
            .map(|(sha1, v)| {
                let mut o = Origin::from_version(v);
                o.project_name = names.get(&v.project_id).cloned();
                (sha1.clone(), o)
            })
            .collect())
    }

    async fn ask_curseforge(
        &self,
        missing: &[(String, u32)],
        cache: &mut Cache,
        now: u64,
    ) -> Result<()> {
        if missing.is_empty() {
            return Ok(());
        }
        let fps: Vec<u32> = missing.iter().map(|(_, fp)| *fp).collect();
        let found = self.curseforge.files_by_fingerprints(&fps).await?;
        let mut ids: Vec<String> = found.values().map(|v| v.project_id.clone()).collect();
        ids.sort();
        ids.dedup();
        let names: HashMap<String, String> = match self.curseforge.projects(&ids).await {
            Ok(p) => p.into_iter().map(|p| (p.id, p.title)).collect(),
            Err(_) => HashMap::new(),
        };
        for (sha1, fp) in missing {
            if let Some(v) = found.get(fp) {
                let mut o = Origin::from_version(v);
                o.project_name = names.get(&v.project_id).cloned();
                cache.known.insert(
                    sha1.clone(),
                    KnownEntry {
                        origin: Some(o),
                        checked_at: now,
                    },
                );
            }
        }
        Ok(())
    }
}

/// Provenance that Shard already recorded on install (without MC versions).
/// It is only valid if the file has not changed since then.
fn tracked_origin(item: &InstalledContent, sha1: &str) -> Option<Origin> {
    if item
        .sha1
        .as_deref()
        .is_some_and(|s| !s.eq_ignore_ascii_case(sha1))
    {
        return None;
    }
    let source = Source::parse(&item.source)?;
    Some(Origin {
        source,
        project_id: item.project_id.clone()?,
        project_name: item.project_name.clone(),
        version_id: item.version_id.clone().unwrap_or_default(),
        version_number: item.version_number.clone().unwrap_or_default(),
        mc_versions: Vec::new(),
        loaders: Vec::new(),
    })
}

#[cfg(test)]
mod props;
