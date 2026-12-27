//! Client for the Modrinth API (<https://docs.modrinth.com>).
//! The base URL is injectable so it can be tested against a mock server.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use tokio::sync::Semaphore;

use super::types::{
    ContentKind, ContentQuery, ContentVersion, Dependency, DependencyKind, NON_MOD_LOADERS, Page,
    ProjectHit, ReleaseType, Source, VersionFile, loader_names,
};
use super::{build_url, post_json};
use crate::Result;
use crate::net::Http;

pub const DEFAULT_BASE: &str = "https://api.modrinth.com/v2";

const TTL_SEARCH: Duration = Duration::from_secs(5 * 60);
const TTL_PROJECT: Duration = Duration::from_secs(30 * 60);
const TTL_VERSIONS: Duration = Duration::from_secs(2 * 60);
const TTL_VERSION: Duration = Duration::from_secs(24 * 3600);
/// Maximum number of results per page that the API accepts.
const MAX_LIMIT: u32 = 100;
/// Batch requests (projects and SHA-1) that the core has in flight at once against
/// the same base URL: the per-tab limit that Modrinth asks of anyone requesting in
/// parallel.
pub(crate) const MAX_EN_PARALELO: usize = 4;

#[derive(Debug, Clone)]
pub struct Modrinth {
    http: Http,
    base: String,
    /// Shared by all clients of the same `Core` and the same base URL
    /// (see `Core::turnos_modrinth`): the tab opens icons and new versions with
    /// different `core.content()` instances, and between the two they do not go over
    /// `MAX_EN_PARALELO`.
    turnos: Arc<Semaphore>,
}

impl Modrinth {
    pub fn new(http: Http, base: impl Into<String>, turnos: Arc<Semaphore>) -> Self {
        Self {
            http,
            base: base.into().trim_end_matches('/').to_owned(),
            turnos,
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// `GET /search` with `facets` (type, Minecraft version and loader).
    pub async fn search(&self, q: &ContentQuery) -> Result<Page<ProjectHit>> {
        let limit = if q.limit == 0 {
            20
        } else {
            q.limit.min(MAX_LIMIT)
        };
        let url = build_url(
            &self.base,
            &["search"],
            &[
                ("query", q.text.clone()),
                ("facets", facets(q)),
                ("index", q.sort.modrinth_index().to_owned()),
                ("offset", q.offset.to_string()),
                ("limit", limit.to_string()),
            ],
        )?;
        let raw: RawSearch = self.http.get_json_cached(&url, TTL_SEARCH).await?;
        Ok(Page {
            items: raw.hits.into_iter().map(|h| h.into_hit(q.kind)).collect(),
            offset: raw.offset,
            limit: raw.limit,
            total: raw.total_hits,
        })
    }

    /// `GET /project/{id|slug}`.
    pub async fn project(&self, id: &str) -> Result<ProjectHit> {
        let url = build_url(&self.base, &["project", id], &[])?;
        let raw: RawProject = self.http.get_json_cached(&url, TTL_PROJECT).await?;
        Ok(raw.into_hit())
    }

    /// `GET /projects?ids=[…]`.
    pub async fn projects(&self, ids: &[String]) -> Result<Vec<ProjectHit>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let url = build_url(
            &self.base,
            &["projects"],
            &[("ids", json!(ids).to_string())],
        )?;
        let _turno = self.turnos.acquire().await;
        let raw: Vec<RawProject> = self.http.get_json_cached(&url, TTL_PROJECT).await?;
        Ok(raw.into_iter().map(RawProject::into_hit).collect())
    }

    /// `GET /projects` for `ids` in chunks of `trozo`, all at once (with the limit of
    /// `MAX_EN_PARALELO`). One result per chunk, in the order of `ids`: if one fails,
    /// the others are still valid.
    pub async fn projects_en_trozos(
        &self,
        ids: &[String],
        trozo: usize,
    ) -> Vec<Result<Vec<ProjectHit>>> {
        let pedidos: Vec<Pin<Box<dyn Future<Output = _> + Send + '_>>> = ids
            .chunks(trozo.max(1))
            .map(|ids| Box::pin(self.projects(ids)) as _)
            .collect();
        todas(pedidos).await
    }

    /// `GET /project/{id}/version?loaders=[…]&game_versions=[…]` (newest first).
    pub async fn project_versions(
        &self,
        project: &str,
        mc: Option<&str>,
        loaders: &[String],
    ) -> Result<Vec<ContentVersion>> {
        let mut params = vec![("include_changelog", "false".to_owned())];
        if !loaders.is_empty() {
            params.push(("loaders", json!(loaders).to_string()));
        }
        if let Some(mc) = mc {
            params.push(("game_versions", json!([mc]).to_string()));
        }
        let url = build_url(&self.base, &["project", project, "version"], &params)?;
        let raw: Vec<RawVersion> = self.http.get_json_cached(&url, TTL_VERSIONS).await?;
        Ok(raw.into_iter().map(RawVersion::into_version).collect())
    }

    /// `GET /version/{id}`.
    pub async fn version(&self, id: &str) -> Result<ContentVersion> {
        let url = build_url(&self.base, &["version", id], &[])?;
        let raw: RawVersion = self.http.get_json_cached(&url, TTL_VERSION).await?;
        Ok(raw.into_version())
    }

    /// `POST /version_files`: the version of each SHA-1 that Modrinth knows.
    pub async fn versions_by_hashes(
        &self,
        hashes: &[String],
    ) -> Result<HashMap<String, ContentVersion>> {
        if hashes.is_empty() {
            return Ok(HashMap::new());
        }
        let url = build_url(&self.base, &["version_files"], &[])?;
        let body = json!({ "hashes": hashes, "algorithm": "sha1" });
        let _turno = self.turnos.acquire().await;
        let raw: HashMap<String, RawVersion> = post_json(&self.http, &url, &body, None).await?;
        Ok(into_versions(raw))
    }

    /// `POST /version_files/update`: the newest compatible version for each SHA-1.
    pub async fn latest_by_hashes(
        &self,
        hashes: &[String],
        loaders: &[String],
        game_versions: &[String],
    ) -> Result<HashMap<String, ContentVersion>> {
        if hashes.is_empty() {
            return Ok(HashMap::new());
        }
        let url = build_url(&self.base, &["version_files", "update"], &[])?;
        let body = json!({
            "hashes": hashes,
            "algorithm": "sha1",
            "loaders": loaders,
            "game_versions": game_versions,
        });
        let _turno = self.turnos.acquire().await;
        let raw: HashMap<String, RawVersion> = post_json(&self.http, &url, &body, None).await?;
        Ok(into_versions(raw))
    }
}

/// Waits for all the requests at once and returns their results in the order they
/// came in. No tasks or dependencies: they are all advanced from the same task,
/// which is enough for network requests.
async fn todas<T>(mut pedidos: Vec<Pin<Box<dyn Future<Output = T> + Send + '_>>>) -> Vec<T> {
    let mut hechos: Vec<Option<T>> = pedidos.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pendiente = false;
        for (pedido, hecho) in pedidos.iter_mut().zip(hechos.iter_mut()) {
            if hecho.is_none() {
                match pedido.as_mut().poll(cx) {
                    Poll::Ready(v) => *hecho = Some(v),
                    Poll::Pending => pendiente = true,
                }
            }
        }
        if pendiente {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    hechos.into_iter().flatten().collect()
}

fn into_versions(raw: HashMap<String, RawVersion>) -> HashMap<String, ContentVersion> {
    raw.into_iter()
        .map(|(hash, v)| (hash.to_ascii_lowercase(), v.into_version()))
        .collect()
}

/// Search filters: `[[A],[B]]` is A and B; the inner groups are "or".
pub fn facets(q: &ContentQuery) -> String {
    let mut groups: Vec<Vec<String>> =
        vec![vec![format!("project_type:{}", q.kind.modrinth_type())]];
    if let Some(mc) = &q.mc {
        groups.push(vec![format!("versions:{mc}")]);
    }
    if q.kind.uses_loader()
        && let Some(loader) = q.loader
    {
        let names = loader_names(loader, q.mc.as_deref().unwrap_or_default());
        if !names.is_empty() {
            groups.push(names.iter().map(|n| format!("categories:{n}")).collect());
        }
    }
    json!(groups).to_string()
}

#[derive(Deserialize)]
struct RawSearch {
    #[serde(default)]
    hits: Vec<RawHit>,
    #[serde(default)]
    offset: u32,
    #[serde(default)]
    limit: u32,
    #[serde(default)]
    total_hits: u32,
}

#[derive(Deserialize)]
struct RawHit {
    project_id: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    project_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    follows: u64,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    date_modified: Option<String>,
}

impl RawHit {
    /// `asked`: the type of the search. The API calls datapacks `mod`, also when it filters by them.
    fn into_hit(self, asked: ContentKind) -> ProjectHit {
        ProjectHit {
            source: Source::Modrinth,
            id: self.project_id,
            slug: self.slug,
            kind: match asked {
                ContentKind::Datapack => Some(asked),
                _ => ContentKind::parse(&self.project_type),
            },
            datapack: is_datapack(&self.categories),
            title: self.title,
            description: self.description,
            author: self.author,
            icon_url: self.icon_url.filter(|u| !u.is_empty()),
            downloads: self.downloads,
            follows: self.follows,
            categories: self.categories,
            date_modified: self.date_modified,
        }
    }
}

#[derive(Deserialize)]
struct RawProject {
    id: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    project_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    followers: u64,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    updated: Option<String>,
}

impl RawProject {
    /// The API calls datapacks `mod`: it is one if no mod loader runs it.
    fn into_hit(self) -> ProjectHit {
        let datapack = is_datapack(&self.loaders);
        let mod_loader = |l: &String| !NON_MOD_LOADERS.contains(&l.as_str());
        ProjectHit {
            source: Source::Modrinth,
            id: self.id,
            slug: self.slug,
            kind: match ContentKind::parse(&self.project_type) {
                Some(ContentKind::Mod) if datapack && !self.loaders.iter().any(mod_loader) => {
                    Some(ContentKind::Datapack)
                }
                kind => kind,
            },
            datapack,
            title: self.title,
            description: self.description,
            author: None,
            icon_url: self.icon_url.filter(|u| !u.is_empty()),
            downloads: self.downloads,
            follows: self.followers,
            categories: self.categories,
            date_modified: self.updated,
        }
    }
}

/// The API lists datapacks as one more loader.
pub(super) fn is_datapack(loaders: &[String]) -> bool {
    loaders.iter().any(|l| l == "datapack")
}

#[derive(Deserialize)]
struct RawVersion {
    id: String,
    project_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version_number: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    version_type: String,
    #[serde(default)]
    date_published: String,
    #[serde(default)]
    files: Vec<RawFile>,
    #[serde(default)]
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize)]
struct RawFile {
    #[serde(default)]
    hashes: HashMap<String, String>,
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct RawDependency {
    #[serde(default)]
    version_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    dependency_type: String,
}

impl RawVersion {
    fn into_version(self) -> ContentVersion {
        ContentVersion {
            source: Source::Modrinth,
            id: self.id,
            project_id: self.project_id,
            name: self.name,
            version_number: self.version_number,
            mc_versions: self.game_versions,
            loaders: self.loaders,
            release: match self.version_type.as_str() {
                "beta" => ReleaseType::Beta,
                "alpha" => ReleaseType::Alpha,
                _ => ReleaseType::Release,
            },
            date_published: self.date_published,
            files: self
                .files
                .into_iter()
                .map(|f| VersionFile {
                    sha1: f.hashes.get("sha1").map(|h| h.to_ascii_lowercase()),
                    filename: f.filename,
                    url: f.url,
                    sha256: None,
                    size: f.size,
                    primary: f.primary,
                    fallback_url: false,
                })
                .collect(),
            dependencies: self
                .dependencies
                .into_iter()
                .map(|d| Dependency {
                    project_id: d.project_id,
                    version_id: d.version_id,
                    kind: match d.dependency_type.as_str() {
                        "required" => DependencyKind::Required,
                        "incompatible" => DependencyKind::Incompatible,
                        "embedded" => DependencyKind::Embedded,
                        _ => DependencyKind::Optional,
                    },
                })
                .collect(),
        }
    }
}

/// What cannot be missing from a version of any API: the files and dependencies it
/// carried, and a primary file if there is one.
#[cfg(any(test, fuzzing))]
pub(crate) fn comprobar_version(v: &ContentVersion, archivos: usize, dependencias: usize) {
    assert_eq!(v.files.len(), archivos);
    assert_eq!(v.dependencies.len(), dependencias);
    assert_eq!(v.primary_file().is_some(), archivos > 0);
    for f in &v.files {
        assert!(f.sha1.as_ref().is_none_or(|h| *h == h.to_ascii_lowercase()));
    }
}

/// `fuzz_json_red`: the responses of the Modrinth API (search, project, version and
/// their lists and maps by hash) and what the core extracts from them.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    use crate::json_red::leer;

    if let Some(r) = leer::<RawSearch>(bytes, "Modrinth search") {
        for h in r.hits {
            let hit = h.into_hit(ContentKind::Mod);
            assert!(hit.icon_url.as_deref() != Some(""));
        }
    }
    if let Some(r) = leer::<RawProject>(bytes, "Modrinth project") {
        assert!(r.into_hit().icon_url.as_deref() != Some(""));
    }
    if let Some(r) = leer::<Vec<RawProject>>(bytes, "Modrinth projects") {
        assert!(
            r.into_iter()
                .all(|p| p.into_hit().icon_url.as_deref() != Some(""))
        );
    }
    if let Some(r) = leer::<RawVersion>(bytes, "Modrinth version") {
        let (a, d) = (r.files.len(), r.dependencies.len());
        comprobar_version(&r.into_version(), a, d);
    }
    if let Some(r) = leer::<Vec<RawVersion>>(bytes, "Modrinth versions") {
        for v in r {
            let (a, d) = (v.files.len(), v.dependencies.len());
            comprobar_version(&v.into_version(), a, d);
        }
    }
    if let Some(r) = leer::<HashMap<String, RawVersion>>(bytes, "Modrinth versions by hash") {
        let n = r.len();
        let por_hash = into_versions(r);
        assert!(por_hash.len() <= n);
        assert!(por_hash.keys().all(|h| *h == h.to_ascii_lowercase()));
    }
}
