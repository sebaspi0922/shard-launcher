//! Client of the official CurseForge API. The key is supplied by the user and lives in the
//! keyring (`<APP_ID>.curseforge`, user `api-key`); it is never written to JSON or logs.

use serde::Deserialize;
use serde_json::json;

use super::types::{
    ContentKind, ContentQuery, ContentVersion, Dependency, DependencyKind, Page, ProjectHit,
    ReleaseType, SortOrder, Source, VersionFile, loader_names,
};
use super::{build_url, get_json_keyed, post_json};
use crate::launcher::Core;
use crate::paths::APP_ID;
use crate::{Error, Result};

pub const DEFAULT_BASE: &str = "https://api.curseforge.com/v1";
/// `gameId` de Minecraft (Java).
pub const GAME_ID: u32 = 432;
/// `gameId` de Minecraft Bedrock.
pub const BEDROCK_GAME_ID: u32 = 78022;
const KEY_USER: &str = "api-key";
const PAGE_SIZE: u32 = 50;
/// The API rejects a page that goes past this position.
const MAX_INDEX: usize = 10_000;
/// Maximum ids per bulk request.
const BULK_CHUNK: usize = 400;

fn key_service() -> String {
    format!("{APP_ID}.curseforge")
}

impl Core {
    /// Saves the CurseForge key in the keyring.
    pub async fn set_curseforge_key(&self, key: &str) -> Result<()> {
        let key = key.trim();
        if key.is_empty() {
            return Err(Error::InvalidInput("the key cannot be empty".into()));
        }
        self.secret_set(key_service(), KEY_USER.into(), key.into())
            .await
    }

    pub async fn clear_curseforge_key(&self) -> Result<()> {
        self.secret_delete(key_service(), KEY_USER.into()).await
    }

    pub async fn has_curseforge_key(&self) -> Result<bool> {
        Ok(self
            .secret_get(key_service(), KEY_USER.into())
            .await?
            .is_some_and(|k| !k.trim().is_empty()))
    }
}

#[derive(Clone)]
pub struct CurseForge {
    core: Core,
    base: String,
    /// Game of the searches and the fingerprints: [`GAME_ID`] or [`BEDROCK_GAME_ID`].
    game_id: u32,
}

/// A project with what the common sheet does not store: which game and class it is from and
/// its page.
#[derive(Debug, Clone)]
pub(crate) struct CfProject {
    pub hit: ProjectHit,
    pub game_id: Option<u32>,
    pub class_id: Option<u32>,
    /// `links.websiteUrl`: where you download by hand what the author does not allow downloading
    /// through the API.
    pub website_url: Option<String>,
}

/// CurseForge `modLoaderType` for a loader name.
pub fn loader_type(name: &str) -> Option<u32> {
    match name {
        "forge" => Some(1),
        "fabric" => Some(4),
        "quilt" => Some(5),
        "neoforge" => Some(6),
        _ => None,
    }
}

/// Download URL when the API does not give one (author without distribution permission).
pub fn fallback_url(file_id: u64, file_name: &str) -> String {
    format!(
        "https://edge.forgecdn.net/files/{}/{}/{}",
        file_id / 1000,
        file_id % 1000,
        file_name
    )
}

impl CurseForge {
    pub fn new(core: Core, base: impl Into<String>) -> Self {
        Self {
            core,
            base: base.into().trim_end_matches('/').to_owned(),
            game_id: GAME_ID,
        }
    }

    /// The same client (base and key) for another CurseForge game.
    pub fn for_game(mut self, game_id: u32) -> Self {
        self.game_id = game_id;
        self
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn game_id(&self) -> u32 {
        self.game_id
    }

    async fn api_key(&self) -> Result<String> {
        self.core
            .secret_get(key_service(), KEY_USER.into())
            .await?
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .ok_or(Error::CurseForgeKeyMissing)
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        segments: &[&str],
        params: &[(&str, String)],
    ) -> Result<T> {
        let key = self.api_key().await?;
        let url = build_url(&self.base, segments, params)?;
        get_json_keyed(self.core.http(), &url, &key).await
    }

    async fn post<T: serde::de::DeserializeOwned>(
        &self,
        segments: &[&str],
        body: &serde_json::Value,
    ) -> Result<T> {
        let key = self.api_key().await?;
        let url = build_url(&self.base, segments, &[])?;
        post_json(self.core.http(), &url, body, Some(&key)).await
    }

    /// Common parameters of `GET /mods/search` and the page size that is requested.
    fn search_params(
        &self,
        class_id: u32,
        text: &str,
        sort: SortOrder,
        offset: u32,
        limit: u32,
    ) -> (Vec<(&'static str, String)>, u32) {
        let limit = if limit == 0 { 20 } else { limit.min(PAGE_SIZE) };
        let params = vec![
            ("gameId", self.game_id.to_string()),
            ("classId", class_id.to_string()),
            ("searchFilter", text.to_owned()),
            ("sortField", sort.curseforge_field().to_string()),
            ("sortOrder", "desc".to_owned()),
            ("index", offset.to_string()),
            ("pageSize", limit.to_string()),
        ];
        (params, limit)
    }

    async fn search_raw(&self, params: &[(&str, String)], limit: u32) -> Result<Page<RawMod>> {
        let raw: RawList<RawMod> = self.get(&["mods", "search"], params).await?;
        let pagination = raw.pagination.unwrap_or_default();
        Ok(Page {
            items: raw.data,
            offset: pagination.index,
            limit: if pagination.page_size == 0 {
                limit
            } else {
                pagination.page_size
            },
            total: pagination.total_count,
        })
    }

    /// `GET /mods/search`.
    pub async fn search(&self, q: &ContentQuery) -> Result<Page<ProjectHit>> {
        let (mut params, limit) = self.search_params(
            q.kind.curseforge_class(),
            &q.text,
            q.sort,
            q.offset,
            q.limit,
        );
        if let Some(mc) = &q.mc {
            params.push(("gameVersion", mc.clone()));
        }
        if q.kind.uses_loader()
            && let Some(loader) = q.loader
        {
            let types: Vec<u32> = loader_names(loader, q.mc.as_deref().unwrap_or_default())
                .into_iter()
                .filter_map(loader_type)
                .collect();
            match types[..] {
                [] => {}
                [t] => params.push(("modLoaderType", t.to_string())),
                _ => params.push(("modLoaderTypes", json!(types).to_string())),
            }
        }
        let page = self.search_raw(&params, limit).await?;
        Ok(Page {
            items: page.items.into_iter().map(RawMod::into_hit).collect(),
            offset: page.offset,
            limit: page.limit,
            total: page.total,
        })
    }

    /// `GET /mods/search` in a class, with no version or loader filter.
    pub(crate) async fn search_class(
        &self,
        class_id: u32,
        text: &str,
        sort: SortOrder,
        offset: u32,
        limit: u32,
    ) -> Result<Page<CfProject>> {
        let (params, limit) = self.search_params(class_id, text, sort, offset, limit);
        let page = self.search_raw(&params, limit).await?;
        Ok(Page {
            items: page.items.into_iter().map(RawMod::into_project).collect(),
            offset: page.offset,
            limit: page.limit,
            total: page.total,
        })
    }

    /// `GET /mods/{id}`; if `project` is not numeric it is looked up by slug.
    pub async fn project(&self, project: &str) -> Result<ProjectHit> {
        Ok(self.project_info(project, ContentKind::Mod).await?.hit)
    }

    /// Like [`CurseForge::project`], with the game, the class and the project's page. Of the ones
    /// that share a slug, the one of type `wanted` first.
    pub(crate) async fn project_info(
        &self,
        project: &str,
        wanted: ContentKind,
    ) -> Result<CfProject> {
        if project.bytes().all(|b| b.is_ascii_digit()) && !project.is_empty() {
            let raw: RawOne<RawMod> = self.get(&["mods", project], &[]).await?;
            return Ok(raw.data.into_project());
        }
        let params = [
            ("gameId", self.game_id.to_string()),
            ("slug", project.to_owned()),
        ];
        let raw: RawList<RawMod> = self.get(&["mods", "search"], &params).await?;
        // Projects of different classes can share a slug (a mod and a Bukkit plugin): after
        // `wanted`, the mod and then any other type that is managed.
        raw.data
            .into_iter()
            .map(RawMod::into_project)
            .min_by_key(|p| match p.hit.kind {
                Some(k) if k == wanted => 0,
                Some(ContentKind::Mod) => 1,
                Some(_) => 2,
                None => 3,
            })
            .ok_or_else(|| Error::InvalidInput(format!("project {project:?} does not exist")))
    }

    /// `POST /mods` (information on several projects).
    pub async fn projects(&self, ids: &[String]) -> Result<Vec<ProjectHit>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(BULK_CHUNK) {
            let ids: Vec<u64> = chunk.iter().filter_map(|i| i.parse().ok()).collect();
            let raw: RawList<RawMod> = self
                .post(&["mods"], &json!({ "modIds": ids, "filterPcOnly": true }))
                .await?;
            out.extend(raw.data.into_iter().map(RawMod::into_hit));
        }
        Ok(out)
    }

    /// `GET /mods/{id}/files`, all its pages.
    async fn files(&self, mod_id: &str, filters: &[(&str, String)]) -> Result<Vec<RawFile>> {
        let mut files = Vec::new();
        loop {
            let mut params = vec![
                ("index", files.len().to_string()),
                ("pageSize", PAGE_SIZE.to_string()),
            ];
            params.extend_from_slice(filters);
            let raw: RawList<RawFile> = self.get(&["mods", mod_id, "files"], &params).await?;
            let total = raw.pagination.map_or(0, |p| p.total_count as usize);
            let last = raw.data.is_empty();
            files.extend(raw.data);
            if last || files.len() >= total || files.len() + PAGE_SIZE as usize > MAX_INDEX {
                return Ok(files);
            }
        }
    }

    /// The files of the project (newest first). With several loaders they are requested
    /// separately and merged without repeats.
    pub async fn project_versions(
        &self,
        mod_id: &str,
        mc: Option<&str>,
        loaders: &[String],
    ) -> Result<Vec<ContentVersion>> {
        let types: Vec<Option<u32>> = if loaders.is_empty() {
            vec![None]
        } else {
            let t: Vec<_> = loaders.iter().filter_map(|l| loader_type(l)).collect();
            if t.is_empty() {
                return Ok(Vec::new());
            }
            t.into_iter().map(Some).collect()
        };
        let mut out: Vec<ContentVersion> = Vec::new();
        for t in types {
            let mut filters = Vec::new();
            if let Some(mc) = mc {
                filters.push(("gameVersion", mc.to_owned()));
            }
            if let Some(t) = t {
                filters.push(("modLoaderType", t.to_string()));
            }
            for f in self.files(mod_id, &filters).await? {
                if !out.iter().any(|v| v.id == f.id.to_string()) {
                    out.push(f.into_version());
                }
            }
        }
        out.sort_by(|a, b| b.date_published.cmp(&a.date_published));
        Ok(out)
    }

    /// `GET /mods/{modId}/files/{fileId}`.
    pub async fn version(&self, mod_id: &str, file_id: &str) -> Result<ContentVersion> {
        let raw: RawOne<RawFile> = self.get(&["mods", mod_id, "files", file_id], &[]).await?;
        Ok(raw.data.into_version())
    }

    /// The project's files, without filters: those that can be downloaded
    /// (`isAvailable`), newest first. Without `downloadUrl` the CDN one is not invented: `url`
    /// stays empty.
    pub(crate) async fn available_files(&self, mod_id: &str) -> Result<Vec<ContentVersion>> {
        let mut out: Vec<ContentVersion> = self
            .files(mod_id, &[])
            .await?
            .into_iter()
            .filter(|f| f.is_available)
            .map(RawFile::into_api_version)
            .collect();
        out.sort_by(|a, b| b.date_published.cmp(&a.date_published));
        Ok(out)
    }

    /// `GET /mods/{modId}/files/{fileId}` like [`CurseForge::available_files`]: `None` if the
    /// file is not available.
    pub(crate) async fn available_file(
        &self,
        mod_id: &str,
        file_id: &str,
    ) -> Result<Option<ContentVersion>> {
        let raw: RawOne<RawFile> = self.get(&["mods", mod_id, "files", file_id], &[]).await?;
        Ok(raw.data.is_available.then(|| raw.data.into_api_version()))
    }

    /// `POST /fingerprints/432`: the file for each fingerprint that CurseForge knows exactly
    /// (see [`fingerprint`]).
    pub async fn files_by_fingerprints(
        &self,
        fingerprints: &[u32],
    ) -> Result<std::collections::HashMap<u32, ContentVersion>> {
        let mut out = std::collections::HashMap::new();
        for chunk in fingerprints.chunks(BULK_CHUNK) {
            let raw: RawOne<RawFingerprints> = self
                .post(
                    &["fingerprints", &self.game_id.to_string()],
                    &json!({ "fingerprints": chunk }),
                )
                .await?;
            for m in raw.data.exact_matches {
                let fp = m.file.file_fingerprint;
                out.insert(fp, m.file.file.into_version());
            }
        }
        Ok(out)
    }

    /// `POST /mods/files` (archivos por id).
    pub async fn files_bulk(&self, ids: &[u64]) -> Result<Vec<ContentVersion>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(BULK_CHUNK) {
            let raw: RawList<RawFile> = self
                .post(&["mods", "files"], &json!({ "fileIds": chunk }))
                .await?;
            out.extend(raw.data.into_iter().map(RawFile::into_version));
        }
        Ok(out)
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawFingerprints {
    #[serde(default)]
    exact_matches: Vec<RawFingerprintMatch>,
}

#[derive(Deserialize)]
struct RawFingerprintMatch {
    file: RawFingerprintFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFingerprintFile {
    file_fingerprint: u32,
    #[serde(flatten)]
    file: RawFile,
}

/// CurseForge fingerprint of a file: MurmurHash2 (seed 1) of its content without the
/// whitespace bytes (tab, newline, carriage return and space).
pub fn fingerprint(data: &[u8]) -> u32 {
    let mut r = std::io::Cursor::new(data);
    fingerprint_reader(&mut r).expect("reading from memory cannot fail")
}

/// [`fingerprint`] reading in chunks: two passes (the length without whitespace goes at the
/// start of the hash) and never the whole file in memory.
pub fn fingerprint_reader<R: std::io::Read + std::io::Seek>(r: &mut R) -> std::io::Result<u32> {
    let start = r.stream_position()?;
    let mut len = 0u32;
    for_each_chunk(r, |c| {
        len = len.wrapping_add(c.iter().filter(|b| !is_space(**b)).count() as u32)
    })?;
    r.seek(std::io::SeekFrom::Start(start))?;
    let mut m = Murmur2::new(1, len);
    for_each_chunk(r, |c| {
        for b in c.iter().copied().filter(|b| !is_space(*b)) {
            m.push(b);
        }
    })?;
    Ok(m.finish())
}

fn is_space(b: u8) -> bool {
    matches!(b, 9 | 10 | 13 | 32)
}

fn for_each_chunk<R: std::io::Read>(r: &mut R, mut f: impl FnMut(&[u8])) -> std::io::Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => f(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

const M: u32 = 0x5bd1_e995;

/// MurmurHash2 byte a byte.
struct Murmur2 {
    h: u32,
    tail: [u8; 4],
    n: usize,
}

impl Murmur2 {
    fn new(seed: u32, len: u32) -> Self {
        Self {
            h: seed ^ len,
            tail: [0; 4],
            n: 0,
        }
    }

    fn push(&mut self, b: u8) {
        self.tail[self.n] = b;
        self.n += 1;
        if self.n == 4 {
            let mut k = u32::from_le_bytes(self.tail);
            k = k.wrapping_mul(M);
            k ^= k >> 24;
            k = k.wrapping_mul(M);
            self.h = self.h.wrapping_mul(M) ^ k;
            self.n = 0;
        }
    }

    fn finish(self) -> u32 {
        let mut h = self.h;
        if self.n > 0 {
            for (i, b) in self.tail[..self.n].iter().enumerate() {
                h ^= (*b as u32) << (8 * i);
            }
            h = h.wrapping_mul(M);
        }
        h ^= h >> 13;
        h = h.wrapping_mul(M);
        h ^ (h >> 15)
    }
}

#[derive(Deserialize)]
struct RawOne<T> {
    data: T,
}

#[derive(Deserialize)]
struct RawList<T> {
    #[serde(default = "Vec::new")]
    data: Vec<T>,
    #[serde(default)]
    pagination: Option<RawPagination>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawPagination {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    page_size: u32,
    #[serde(default)]
    total_count: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMod {
    id: u64,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    authors: Vec<RawNamed>,
    #[serde(default)]
    logo: Option<RawLogo>,
    #[serde(default)]
    download_count: f64,
    #[serde(default)]
    thumbs_up_count: u64,
    #[serde(default)]
    class_id: Option<u32>,
    #[serde(default)]
    categories: Vec<RawNamed>,
    #[serde(default)]
    date_modified: Option<String>,
    #[serde(default)]
    game_id: Option<u32>,
    #[serde(default)]
    links: Option<RawLinks>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLinks {
    #[serde(default)]
    website_url: Option<String>,
}

#[derive(Deserialize)]
struct RawNamed {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct RawLogo {
    #[serde(default)]
    url: String,
}

impl RawMod {
    fn into_project(self) -> CfProject {
        CfProject {
            game_id: self.game_id,
            class_id: self.class_id,
            website_url: self
                .links
                .as_ref()
                .and_then(|l| l.website_url.clone())
                .filter(|u| !u.is_empty()),
            hit: self.into_hit(),
        }
    }

    fn into_hit(self) -> ProjectHit {
        ProjectHit {
            source: Source::CurseForge,
            id: self.id.to_string(),
            slug: self.slug,
            kind: self.class_id.and_then(ContentKind::from_curseforge_class),
            title: self.name,
            description: self.summary,
            author: self.authors.into_iter().next().map(|a| a.name),
            icon_url: self.logo.map(|l| l.url).filter(|u| !u.is_empty()),
            downloads: self.download_count.max(0.0) as u64,
            follows: self.thumbs_up_count,
            categories: self.categories.into_iter().map(|c| c.name).collect(),
            date_modified: self.date_modified,
            datapack: false,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    id: u64,
    mod_id: u64,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    file_name: String,
    #[serde(default = "default_release")]
    release_type: u32,
    #[serde(default)]
    file_date: String,
    #[serde(default)]
    file_length: u64,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    hashes: Vec<RawHash>,
    #[serde(default)]
    dependencies: Vec<RawDependency>,
    #[serde(default = "default_available")]
    is_available: bool,
}

fn default_release() -> u32 {
    1
}

fn default_available() -> bool {
    true
}

#[derive(Deserialize)]
struct RawHash {
    #[serde(default)]
    value: String,
    #[serde(default)]
    algo: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDependency {
    mod_id: u64,
    #[serde(default)]
    relation_type: u32,
}

impl RawFile {
    fn into_version(self) -> ContentVersion {
        let fallback = fallback_url(self.id, &self.file_name);
        self.into_version_or(fallback)
    }

    /// Like [`RawFile::into_version`], without a CDN URL when the API gives no `downloadUrl`:
    /// the author does not allow downloading it from other apps (empty `url`,
    /// `fallback_url: true`).
    fn into_api_version(self) -> ContentVersion {
        self.into_version_or(String::new())
    }

    fn into_version_or(self, fallback: String) -> ContentVersion {
        let (url, fallback) = match self.download_url.filter(|u| !u.is_empty()) {
            Some(u) => (u, false),
            None => (fallback, true),
        };
        let sha1 = self
            .hashes
            .iter()
            .find(|h| h.algo == 1)
            .map(|h| h.value.to_ascii_lowercase());
        let mut mc_versions = Vec::new();
        let mut loaders = Vec::new();
        for gv in &self.game_versions {
            if gv.starts_with(|c: char| c.is_ascii_digit()) {
                mc_versions.push(gv.clone());
            } else {
                let lower = gv.to_ascii_lowercase();
                if loader_type(&lower).is_some() {
                    loaders.push(lower);
                }
            }
        }
        ContentVersion {
            source: Source::CurseForge,
            id: self.id.to_string(),
            project_id: self.mod_id.to_string(),
            name: self.display_name.clone(),
            version_number: self.display_name,
            mc_versions,
            loaders,
            release: match self.release_type {
                2 => ReleaseType::Beta,
                3 => ReleaseType::Alpha,
                _ => ReleaseType::Release,
            },
            date_published: self.file_date,
            files: vec![VersionFile {
                filename: self.file_name,
                url,
                sha1,
                sha256: None,
                size: self.file_length,
                primary: true,
                fallback_url: fallback,
            }],
            dependencies: self
                .dependencies
                .into_iter()
                .map(|d| Dependency {
                    project_id: Some(d.mod_id.to_string()),
                    version_id: None,
                    kind: match d.relation_type {
                        3 => DependencyKind::Required,
                        5 => DependencyKind::Incompatible,
                        1 | 6 => DependencyKind::Embedded,
                        _ => DependencyKind::Optional,
                    },
                })
                .collect(),
        }
    }
}

/// `fuzz_json_red`: the responses of the CurseForge API (projects, files, fingerprints) and
/// what the core extracts from them. The fallback URL, if it can be read, is still from the
/// CurseForge CDN whatever the file name is.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    use super::modrinth::comprobar_version;
    use crate::json_red::{acotado, leer};

    fn version(f: RawFile, bytes: &[u8]) {
        let sin_url = f.download_url.as_deref().is_none_or(str::is_empty);
        let dependencias = f.dependencies.len();
        let v = f.into_version();
        comprobar_version(&v, 1, dependencias);
        let archivo = v.primary_file().expect("one file");
        assert_eq!(archivo.fallback_url, sin_url);
        acotado(&archivo.url, bytes, "CurseForge URL");
        if sin_url && let Ok(u) = url::Url::parse(&archivo.url) {
            assert_eq!(u.host_str(), Some("edge.forgecdn.net"), "{:?}", archivo.url);
        }
    }

    if let Some(r) = leer::<RawList<RawMod>>(bytes, "CurseForge mods") {
        assert!(
            r.data
                .into_iter()
                .all(|m| m.into_hit().icon_url.as_deref() != Some(""))
        );
    }
    if let Some(r) = leer::<RawOne<RawMod>>(bytes, "CurseForge mod") {
        assert!(r.data.into_hit().icon_url.as_deref() != Some(""));
    }
    if let Some(r) = leer::<RawList<RawFile>>(bytes, "CurseForge files") {
        for f in r.data {
            version(f, bytes);
        }
    }
    if let Some(r) = leer::<RawOne<RawFile>>(bytes, "CurseForge file") {
        version(r.data, bytes);
    }
    if let Some(r) = leer::<RawOne<RawFingerprints>>(bytes, "CurseForge fingerprints") {
        for m in r.data.exact_matches {
            version(m.file.file, bytes);
        }
    }
}
