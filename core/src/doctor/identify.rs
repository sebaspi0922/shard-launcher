//! Identificación por hash del contenido de una instancia (mods, resource packs
//! y shaders): SHA-1 contra Modrinth (`POST /version_files`, en lote) y, si hay
//! clave, la huella de CurseForge. Todo queda en una caché local, así que sin
//! red se sigue sabiendo lo que ya se identificó una vez.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::content::curseforge::fingerprint_reader;
use crate::content::{Content, ContentKind, ContentVersion, InstalledContent, Source, disk_path};
use crate::fsutil::{read_json, write_json};
use crate::{Error, Result};

const CACHE_SCHEMA: u32 = 1;
/// Un archivo que nadie reconoció se vuelve a preguntar pasado este tiempo.
const UNKNOWN_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

/// De qué proyecto y versión es un archivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub source: Source,
    pub project_id: String,
    pub project_name: Option<String>,
    pub version_id: String,
    pub version_number: String,
    /// Versiones de Minecraft que declara la plataforma (no siempre fiables).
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
    /// Nombre sin `.disabled`.
    pub file: String,
    pub enabled: bool,
    pub sha1: String,
    /// `None` si ni Modrinth ni CurseForge lo conocen (o aún no se preguntó).
    pub origin: Option<Origin>,
    /// La respuesta salió de la caché, no de la red.
    pub cached: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Identification {
    pub files: Vec<IdentifiedFile>,
    /// No se pudo preguntar a la red (sin conexión o modo offline): lo no
    /// cacheado queda sin identificar.
    pub offline: bool,
    pub warnings: Vec<String>,
}

impl Identification {
    /// El archivo (sin `.disabled`) de un proyecto, si está.
    pub fn by_file(&self, file: &str) -> Option<&IdentifiedFile> {
        let file = file.strip_suffix(".disabled").unwrap_or(file);
        self.files.iter().find(|f| f.file == file)
    }
}

/// `cache/doctor-identity.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    schema: u32,
    /// Ruta absoluta → hash del archivo, válido mientras no cambien tamaño y fecha.
    #[serde(default)]
    hashes: BTreeMap<String, HashEntry>,
    /// SHA-1 → lo que se sabe de él.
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
    /// Segundos desde 1970 de la última consulta.
    checked_at: u64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// SHA-1 del archivo y, si se pide, su huella de CurseForge.
async fn hash_file(path: &Path, want_fingerprint: bool) -> Result<(String, Option<u32>)> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let io = |e| Error::io(&path, e);
        let mut f = std::fs::File::open(&path).map_err(io)?;
        hash_reader(&mut f, want_fingerprint).map_err(io)
    })
    .await
    .map_err(|e| Error::InvalidInput(format!("tarea interrumpida: {e}")))?
}

/// SHA-1 de lo que queda por leer y, si se pide, su huella de CurseForge, siempre
/// en trozos de 64 KiB (nunca el contenido entero en memoria).
fn hash_reader<R: Read + Seek>(
    r: &mut R,
    want_fingerprint: bool,
) -> std::io::Result<(String, Option<u32>)> {
    let start = r.stream_position()?;
    let mut sha1 = Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => sha1.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let fp = if want_fingerprint {
        r.seek(std::io::SeekFrom::Start(start))?;
        Some(fingerprint_reader(r)?)
    } else {
        None
    };
    Ok((hex::encode(sha1.finalize()), fp))
}

fn mtime_secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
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

    /// Identifica por hash los mods, resource packs y shaders de la instancia.
    /// Con `online = false` (o sin red) usa solo la caché.
    pub async fn identify_files(&self, instance: &str, online: bool) -> Result<Identification> {
        let inst = self.core.find_instance(instance).await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let items: Vec<InstalledContent> = self
            .list(&inst.id)
            .await?
            .into_iter()
            .filter(is_identifiable)
            .collect();

        let cache_path = self.identity_cache_path();
        let mut cache: Cache = read_json(&cache_path).await?.unwrap_or_default();
        let use_cf = online && self.core.has_curseforge_key().await.unwrap_or(false);

        // 1. Hash de cada archivo (reutiliza el de la caché si no cambió).
        let mut hashed: Vec<(InstalledContent, String, Option<u32>)> = Vec::new();
        for item in items {
            let path = disk_path(&game_dir, item.kind, &item.file, item.enabled)?;
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|e| Error::io(&path, e))?;
            let key = path.to_string_lossy().into_owned();
            let (size, mtime) = (meta.len(), mtime_secs(&meta));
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

        // 2. Lo que falta por saber (o lo desconocido que ya caducó).
        let now = now_secs();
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
                            .push(format!("no se pudo consultar Modrinth: {e}"));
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
                            .push(format!("no se pudo consultar CurseForge: {e}"));
                    }
                }
            }
        }

        // 3. Resultado: caché, y si no, lo que diga `content.json`.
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

        // Solo se guardan los hashes de archivos que siguen existiendo (también
        // los de otras instancias) y lo que se sabe de esos hashes.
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
        // El nombre es un extra: si falla, se identifica igual.
        let names: HashMap<String, String> = match self.modrinth.projects(&ids).await {
            Ok(p) => p.into_iter().map(|p| (p.id, p.title)).collect(),
            Err(e) => {
                tracing::debug!(error = %e, "sin nombres de proyecto de Modrinth");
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

/// Procedencia que ya anotó Shard al instalar (sin versiones de MC).
/// Solo vale si el archivo no cambió desde entonces.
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
