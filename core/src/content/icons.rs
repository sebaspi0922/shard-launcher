//! Icons of what is installed in an instance.
//!
//! The jars do not carry the project's icon, so it is resolved online: by `project_id` if
//! `content.json` knows it (Modrinth, CurseForge and the Horizon registry) and, if not, by
//! the file's SHA-1 against Modrinth (`POST /version_files` → `GET /projects`). The result
//! by SHA-1 is saved in `<datos>/cache/content-icons.json` so the query is not repeated on
//! every open. Everything is "best effort": without network or without a CurseForge key
//! there is simply no icon and the interface uses the one for its type.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::manage::{InstalledContent, disk_path};
use super::{Content, Source};
use crate::Result;
use crate::fsutil::{now_secs, read_json, write_json};

/// How long a SHA-1 with an icon is valid (projects almost never change it).
const TTL_FOUND: i64 = 7 * 24 * 3600;
/// How long a SHA-1 that Modrinth does not know is valid (it may be uploaded later).
const TTL_MISSING: i64 = 24 * 3600;
/// Maximum ids per `GET /projects` (the URL carries the whole list).
const PROJECTS_CHUNK: usize = 50;
/// The SHA-1 of larger files is not computed (huge resource packs).
const MAX_HASHED_BYTES: u64 = 128 * 1024 * 1024;

/// Icono resuelto de un archivo de contenido.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ContentIcon {
    pub kind: super::types::ContentKind,
    /// Same `file` as in `InstalledContent`.
    pub file: String,
    pub icon_url: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct IconCache {
    /// Lowercase SHA-1 → icon (or `None` if Modrinth does not know it).
    #[serde(default)]
    hashes: HashMap<String, CachedIcon>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedIcon {
    icon: Option<String>,
    at: i64,
}

impl CachedIcon {
    fn fresh(&self, now: i64) -> bool {
        let ttl = if self.icon.is_some() {
            TTL_FOUND
        } else {
            TTL_MISSING
        };
        now.saturating_sub(self.at) < ttl
    }
}

impl Content {
    /// Icons of what is installed in the instance. Files without an icon (folders, those no
    /// source recognizes) do not appear in the result.
    pub async fn icons(&self, instance: &str) -> Result<Vec<ContentIcon>> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let list = self.list_disk(&inst.id).await?;

        let cache_path = self
            .core
            .paths()
            .root()
            .join("cache")
            .join("content-icons.json");
        let mut cache: IconCache = read_json(&cache_path)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let now = now_secs();

        // Which project (or which SHA-1) corresponds to each file.
        let mut modrinth_ids: HashSet<String> = HashSet::new();
        let mut curseforge_ids: HashSet<String> = HashSet::new();
        let mut by_project: Vec<(&InstalledContent, Source, String)> = Vec::new();
        // With its SHA-1 from `content.json`, or `None` if the file has to be read.
        let mut candidatos: Vec<(&InstalledContent, Option<String>)> = Vec::new();
        let mut rutas: Vec<PathBuf> = Vec::new();
        for item in list.iter().filter(|c| !c.is_dir) {
            match (item.source.as_str(), item.project_id.as_deref()) {
                ("modrinth", Some(id)) => {
                    modrinth_ids.insert(id.to_owned());
                    by_project.push((item, Source::Modrinth, id.to_owned()));
                }
                ("curseforge", Some(id)) => {
                    curseforge_ids.insert(id.to_owned());
                    by_project.push((item, Source::CurseForge, id.to_owned()));
                }
                ("horizon", Some(id)) => {
                    by_project.push((item, Source::Horizon, id.to_owned()));
                }
                _ => match &item.sha1 {
                    Some(h) => candidatos.push((item, Some(h.to_ascii_lowercase()))),
                    None if item.size > MAX_HASHED_BYTES => {}
                    None => {
                        // Neither the one whose path cannot be told, as the unreadable ones below.
                        if let Ok(p) = disk_path(&game_dir, item.kind, &item.file, item.enabled) {
                            rutas.push(p);
                            candidatos.push((item, None));
                        }
                    }
                },
            }
        }
        // Jars that cannot be read are skipped, as before.
        let mut leidos = self.core.sha1_cached(&rutas).await.into_iter();
        let by_hash: Vec<(&InstalledContent, String)> = candidatos
            .into_iter()
            .filter_map(|(item, hash)| match hash {
                Some(h) => Some((item, h)),
                None => leidos.next()?.ok().map(|h| (item, h)),
            })
            .collect();

        // The SHA-1s that are not in the cache (or expired) are asked of Modrinth.
        let stale: Vec<String> = by_hash
            .iter()
            .map(|(_, h)| h.clone())
            .filter(|h| !cache.hashes.get(h).is_some_and(|c| c.fresh(now)))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let mut hash_project: HashMap<String, String> = HashMap::new();
        let mut hashes_ok = stale.is_empty();
        if !stale.is_empty() {
            match self.modrinth.versions_by_hashes(&stale).await {
                Ok(versions) => {
                    hashes_ok = true;
                    for (hash, v) in versions {
                        modrinth_ids.insert(v.project_id.clone());
                        hash_project.insert(hash, v.project_id);
                    }
                }
                Err(e) => tracing::warn!(error = %e, "could not resolve the icons by SHA-1"),
            }
        }

        let mut modrinth_icons: HashMap<String, String> = HashMap::new();
        let mut ids: Vec<String> = modrinth_ids.into_iter().collect();
        ids.sort();
        let mut modrinth_ok = true;
        // All the chunks at once: requesting them one after another added one round trip per chunk.
        for resultado in self.modrinth.projects_en_trozos(&ids, PROJECTS_CHUNK).await {
            match resultado {
                Ok(projects) => {
                    for p in projects {
                        if let Some(url) = p.icon_url {
                            modrinth_icons.insert(p.id, url);
                        }
                    }
                }
                Err(e) => {
                    modrinth_ok = false;
                    tracing::warn!(error = %e, "could not read the Modrinth icons");
                }
            }
        }

        let mut curseforge_icons: HashMap<String, String> = HashMap::new();
        if !curseforge_ids.is_empty() {
            let ids: Vec<String> = curseforge_ids.into_iter().collect();
            match self.curseforge.projects(&ids).await {
                Ok(projects) => {
                    for p in projects {
                        if let Some(url) = p.icon_url {
                            curseforge_icons.insert(p.id, url);
                        }
                    }
                }
                Err(e) => tracing::debug!(error = %e, "no CurseForge icons"),
            }
        }

        let mut horizon_icons: HashMap<String, String> = HashMap::new();
        if by_project.iter().any(|(_, s, _)| *s == Source::Horizon) {
            match self.horizon_index().await {
                Ok(index) => {
                    for p in &index.projects {
                        if let Some(url) = &p.icon {
                            horizon_icons.insert(p.id.clone(), url.clone());
                        }
                    }
                }
                Err(e) => tracing::debug!(error = %e, "no icons from the Horizon registry"),
            }
        }

        // Saves in the cache what could really be found out (not network failures, which will be
        // retried next time).
        let mut dirty = false;
        if hashes_ok {
            for hash in &stale {
                let icon = match hash_project.get(hash) {
                    Some(pid) if modrinth_ok => modrinth_icons.get(pid).cloned(),
                    Some(_) => continue,
                    None => None,
                };
                cache
                    .hashes
                    .insert(hash.clone(), CachedIcon { icon, at: now });
                dirty = true;
            }
        }
        if dirty {
            cache.hashes.retain(|_, c| c.fresh(now));
            if let Err(e) = write_json(&cache_path, &cache).await {
                tracing::warn!(error = %e, "could not save the icon cache");
            }
        }

        let mut out = Vec::new();
        for (item, source, pid) in by_project {
            let icons = match source {
                Source::Modrinth => &modrinth_icons,
                Source::CurseForge => &curseforge_icons,
                Source::Horizon => &horizon_icons,
            };
            if let Some(url) = icons.get(&pid) {
                out.push(ContentIcon {
                    kind: item.kind,
                    file: item.file.clone(),
                    icon_url: url.clone(),
                });
            }
        }
        for (item, hash) in by_hash {
            let url = cache
                .hashes
                .get(&hash)
                .and_then(|c| c.icon.clone())
                .or_else(|| {
                    hash_project
                        .get(&hash)
                        .and_then(|pid| modrinth_icons.get(pid).cloned())
                });
            if let Some(icon_url) = url {
                out.push(ContentIcon {
                    kind: item.kind,
                    file: item.file.clone(),
                    icon_url,
                });
            }
        }
        out.sort_by(|a, b| (a.kind.as_str(), &a.file).cmp(&(b.kind.as_str(), &b.file)));
        Ok(out)
    }
}
