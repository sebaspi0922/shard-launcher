//! Instance content: mods, resource packs, shaders and datapacks from Modrinth, CurseForge
//! and the Horizon registry, provenance record (`content.json`) and modpacks.
//! Design in `docs/arquitectura.md`.

pub mod curseforge;
mod dependencia_puesta;
mod hashes;
pub(crate) mod horizon;
mod icons;
mod install;
mod manage;
pub(crate) use manage::disabled_path;
pub mod modpack;
pub mod modrinth;
pub mod types;
pub(crate) mod upgrade;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::Semaphore;

pub(crate) use hashes::HashCache;
pub use icons::ContentIcon;
pub use install::{
    IdentifiedContent, IdentifyReport, InstallOutcome, InstalledItem, SkippedItem, UpdateAvailable,
    UpdatedContent, UpdatesReport,
};
pub use manage::InstalledContent;
pub(crate) use manage::disk_path;
pub use modpack::{ModpackInstall, ModpackPreview, PackFormat};
pub use types::{
    ContentKind, ContentQuery, ContentVersion, Dependency, DependencyKind, Page, ProjectHit,
    ReleaseType, SortOrder, Source, VersionFile,
};
pub use upgrade::{
    PackState, PackUpgrade, SettingsUpgrade, UpgradeAction, UpgradeItem, UpgradePlan,
    UpgradeReason, UpgradeReport, can_upgrade,
};

use crate::fsutil::{now_secs, read_json, write_json};
use crate::instance::LoaderKind;
use crate::launcher::Core;
use crate::net::{Http, check_status};
use crate::{Error, Result};
use curseforge::CurseForge;
use modrinth::Modrinth;

/// Value of `source` for what is not known to come from anywhere.
pub const SOURCE_UNKNOWN: &str = "unknown";
const INDEX_SCHEMA: u32 = 1;

/// Content file of an instance (`content.json`).
///
/// For datapacks, `file` is `<mundo>/<archivo>` (they live in `saves/<mundo>/datapacks/`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContentFile {
    /// `mod`, `resourcepack`, `shader`, `datapack`…
    #[serde(rename = "type")]
    pub kind: String,
    /// Name of the file without the `.disabled` suffix.
    pub file: String,
    pub enabled: bool,
    /// `modrinth`, `curseforge`, `horizon` o `unknown`.
    pub source: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    pub version_number: Option<String>,
    pub sha1: Option<String>,
    pub url: Option<String>,
    pub category: Option<String>,
}

/// `instances/<id>/content.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContentIndex {
    pub schema: u32,
    pub files: Vec<ContentFile>,
}

impl Default for ContentIndex {
    fn default() -> Self {
        Self {
            schema: INDEX_SCHEMA,
            files: Vec::new(),
        }
    }
}

impl ContentIndex {
    pub fn find(&self, kind: &str, file: &str) -> Option<&ContentFile> {
        self.files.iter().find(|f| f.kind == kind && f.file == file)
    }

    /// Adds the entry or replaces the one with the same type and file.
    pub fn upsert(&mut self, entry: ContentFile) {
        match self
            .files
            .iter_mut()
            .find(|f| f.kind == entry.kind && f.file == entry.file)
        {
            Some(slot) => *slot = entry,
            None => self.files.push(entry),
        }
    }

    pub fn remove(&mut self, kind: &str, file: &str) -> Option<ContentFile> {
        let pos = self
            .files
            .iter()
            .position(|f| f.kind == kind && f.file == file)?;
        Some(self.files.remove(pos))
    }

    /// The entries of that project, whether or not their files are on disk.
    pub fn files_of<'a>(
        &'a self,
        source: &'a str,
        project_id: &'a str,
    ) -> impl Iterator<Item = &'a ContentFile> {
        self.files
            .iter()
            .filter(move |f| f.source == source && f.project_id.as_deref() == Some(project_id))
    }
}

/// Reads `content.json`; if it does not exist, or is damaged, an empty index: what is lost is
/// where each file came from, not the files.
pub async fn load_index(path: &Path) -> Result<ContentIndex> {
    match read_json(path).await {
        Err(Error::Json { .. }) => {
            tracing::warn!(path = %path.display(), "unreadable content.json; ignored");
            Ok(ContentIndex::default())
        }
        index => Ok(index?.unwrap_or_default()),
    }
}

/// Before writing over a damaged `content.json`, it is set aside like a damaged `backups.json`.
/// Only with the turn to write: a reader could take away the one just saved.
async fn set_aside_if_damaged(path: &Path) {
    if matches!(
        read_json::<ContentIndex>(path).await,
        Err(Error::Json { .. })
    ) {
        let aside = path.with_extension(format!("json.corrupto-{}", now_secs()));
        let _ = tokio::fs::rename(path, &aside).await;
    }
}

pub async fn save_index(path: &Path, index: &ContentIndex) -> Result<()> {
    let mut index = index.clone();
    index.schema = INDEX_SCHEMA;
    write_json(path, &index).await
}

/// Serializes the read-modify cycles of any `content.json`.
static INDEX_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Reads, modifies and saves the `content.json` of an instance atomically with respect to other
/// operations of this process and of others.
pub(crate) async fn update_index<T>(
    content: &Content,
    instance_id: &str,
    f: impl FnOnce(&mut ContentIndex) -> Result<T>,
) -> Result<T> {
    let path = content.index_path(instance_id)?;
    let _guard = INDEX_LOCK.lock().await;
    let _turn = content.core.save_turn("content").await;
    // Deleted meanwhile: saving would create its folder again.
    content.core.get_instance(instance_id).await?;
    let mut index = load_index(&path).await?;
    let out = f(&mut index)?;
    set_aside_if_damaged(&path).await;
    save_index(&path, &index).await?;
    Ok(out)
}

/// Builds `base/seg1/seg2?clave=valor…` encoding each part.
pub(crate) fn build_url(
    base: &str,
    segments: &[&str],
    params: &[(&str, String)],
) -> Result<String> {
    let mut url = url::Url::parse(base)
        .map_err(|e| Error::InvalidInput(format!("invalid base URL {base:?}: {e}")))?;
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| Error::InvalidInput(format!("invalid base URL: {base:?}")))?;
        segs.pop_if_empty();
        segs.extend(segments);
    }
    if !params.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
    }
    Ok(url.to_string())
}

/// GET of a JSON with the `x-api-key` header (no cache: it carries credentials).
pub(crate) async fn get_json_keyed<T: DeserializeOwned>(
    http: &Http,
    url: &str,
    key: &str,
) -> Result<T> {
    if http.is_offline() {
        return Err(Error::Offline { url: url.into() });
    }
    let resp = http.send(|c| c.get(url).header("x-api-key", key)).await?;
    let text = crate::net::leer_texto(check_status(resp)?).await?;
    serde_json::from_str(&text).map_err(|e| Error::json(url, e))
}

/// POST with a JSON body and JSON response; `key` adds `x-api-key`.
pub(crate) async fn post_json<T: DeserializeOwned>(
    http: &Http,
    url: &str,
    body: &serde_json::Value,
    key: Option<&str>,
) -> Result<T> {
    if http.is_offline() {
        return Err(Error::Offline { url: url.into() });
    }
    let resp = http
        .send(|c| {
            let req = c.post(url).json(body);
            match key {
                Some(k) => req.header("x-api-key", k),
                None => req,
            }
        })
        .await?;
    let text = crate::net::leer_texto(check_status(resp)?).await?;
    serde_json::from_str(&text).map_err(|e| Error::json(url, e))
}

/// Base URLs of the APIs (changeable for tests).
#[derive(Debug, Clone)]
pub struct ContentEndpoints {
    pub modrinth: String,
    pub curseforge: String,
}

impl Default for ContentEndpoints {
    fn default() -> Self {
        Self {
            modrinth: modrinth::DEFAULT_BASE.into(),
            curseforge: curseforge::DEFAULT_BASE.into(),
        }
    }
}

/// Handle for content management: `core.content()`.
#[derive(Clone)]
pub struct Content {
    pub(crate) core: Core,
    pub(crate) modrinth: Modrinth,
    pub(crate) curseforge: CurseForge,
    /// Extra servers allowed (also over http) when downloading content and modpack files
    /// (tests).
    pub(crate) extra_hosts: Vec<String>,
}

impl Core {
    pub fn content(&self) -> Content {
        Content::new(self.clone(), ContentEndpoints::default())
    }

    /// The turns of batched requests to the Modrinth at `base`: they are the same for all the
    /// `Content` of this core, so the cap is not multiplied by each `core.content()`.
    fn turnos_modrinth(&self, base: &str) -> Arc<Semaphore> {
        let mut turnos = self.inner.turnos_modrinth.lock().unwrap();
        turnos
            .entry(base.trim_end_matches('/').to_owned())
            .or_insert_with(|| Arc::new(Semaphore::new(modrinth::MAX_EN_PARALELO)))
            .clone()
    }
}

impl Content {
    pub fn new(core: Core, endpoints: ContentEndpoints) -> Self {
        Self {
            modrinth: Modrinth::new(
                core.http().clone(),
                &endpoints.modrinth,
                core.turnos_modrinth(&endpoints.modrinth),
            ),
            curseforge: CurseForge::new(core.clone(), endpoints.curseforge),
            core,
            extra_hosts: Vec::new(),
        }
    }

    /// Changes the Modrinth and CurseForge base URLs.
    pub fn with_endpoints(self, endpoints: ContentEndpoints) -> Self {
        Self {
            extra_hosts: self.extra_hosts,
            ..Self::new(self.core, endpoints)
        }
    }

    /// Allows downloading content and modpack files from these hosts too (besides the fixed
    /// list). Meant for tests with a local server.
    pub fn with_extra_download_hosts(mut self, hosts: Vec<String>) -> Self {
        self.extra_hosts = hosts;
        self
    }

    pub fn modrinth(&self) -> &Modrinth {
        &self.modrinth
    }

    pub fn curseforge(&self) -> &CurseForge {
        &self.curseforge
    }

    pub(crate) fn index_path(&self, instance_id: &str) -> Result<PathBuf> {
        Ok(self.core.instance_dir(instance_id)?.join("content.json"))
    }

    /// Searches projects. In the Horizon registry, without an instance: see
    /// [`Content::search_horizon`].
    pub async fn search(&self, q: &ContentQuery) -> Result<Page<ProjectHit>> {
        match q.source {
            Source::Modrinth => self.modrinth.search(q).await,
            Source::CurseForge => self.curseforge.search(q).await,
            Source::Horizon => self.search_horizon(q, None).await,
        }
    }

    /// Ficha de un proyecto (id o slug).
    pub async fn project(&self, source: Source, project: &str) -> Result<ProjectHit> {
        match source {
            Source::Modrinth => self.modrinth.project(project).await,
            Source::CurseForge => self.curseforge.project(project).await,
            Source::Horizon => self.horizon_project(project).await,
        }
    }

    /// Varios proyectos por id.
    pub async fn projects(&self, source: Source, ids: &[String]) -> Result<Vec<ProjectHit>> {
        match source {
            Source::Modrinth => self.modrinth.projects(ids).await,
            Source::CurseForge => self.curseforge.projects(ids).await,
            Source::Horizon => {
                let mut out = Vec::with_capacity(ids.len());
                for id in ids {
                    out.push(self.horizon_project(id).await?);
                }
                Ok(out)
            }
        }
    }

    /// Versions compatible with `mc` and `loader` (newest first).
    /// The loader is only applied if passed: the caller decides whether the content type depends
    /// on it (resource packs and shaders do not). In the Horizon registry, without an instance:
    /// see [`Content::versions_horizon`].
    pub async fn versions(
        &self,
        source: Source,
        project: &str,
        mc: Option<&str>,
        loader: Option<LoaderKind>,
    ) -> Result<Vec<ContentVersion>> {
        if source == Source::Horizon {
            return self.versions_horizon(project, None, mc).await;
        }
        let loaders: Vec<String> = loader
            .map(|l| {
                types::loader_names(l, mc.unwrap_or_default())
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let mut versions = match source {
            Source::Modrinth => {
                self.modrinth
                    .project_versions(project, mc, &loaders)
                    .await?
            }
            Source::CurseForge => {
                // Its files are only listed by the numeric id.
                let id = if project.bytes().all(|b| b.is_ascii_digit()) {
                    project.to_owned()
                } else {
                    self.curseforge.project(project).await?.id
                };
                self.curseforge.project_versions(&id, mc, &loaders).await?
            }
            Source::Horizon => unreachable!("handled above"),
        };
        versions.retain(|v| is_compatible(v, mc, &loaders));
        // NeoForge 1.20.1 never went past Forge 47.1: what is made for it goes before what is only
        // for Forge, which may ask for a later one.
        if loader == Some(LoaderKind::NeoForge) && versions.iter().any(types::is_for_neoforge) {
            versions.retain(types::is_for_neoforge);
        }
        versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
        Ok(versions)
    }

    /// A specific version. CurseForge also needs the project.
    pub async fn version(
        &self,
        source: Source,
        project: &str,
        version: &str,
    ) -> Result<ContentVersion> {
        match source {
            Source::Modrinth => self.modrinth.version(version).await,
            Source::CurseForge => self.curseforge.version(project, version).await,
            Source::Horizon => self.horizon_version(project, version).await,
        }
    }
}

/// Does the version work for that Minecraft and any of those loaders? What the API does not
/// declare (empty lists) is accepted.
pub(crate) fn is_compatible(v: &ContentVersion, mc: Option<&str>, loaders: &[String]) -> bool {
    let mc_ok = match mc {
        Some(mc) => v.mc_versions.is_empty() || v.mc_versions.iter().any(|x| x == mc),
        None => true,
    };
    let loader_ok = loaders.is_empty()
        || v.loaders.is_empty()
        || v.loaders
            .iter()
            .any(|l| loaders.iter().any(|w| w.eq_ignore_ascii_case(l)));
    mc_ok && loader_ok
}

/// The best version: a release before a beta, and the newest first. It is the one installed
/// if none is requested (the UI uses it to know beforehand which file it would download).
pub fn pick_best(versions: Vec<ContentVersion>) -> Option<ContentVersion> {
    versions.into_iter().max_by(|a, b| {
        a.release
            .rank()
            .cmp(&b.release.rank())
            .then_with(|| a.date_published.cmp(&b.date_published))
    })
}

/// What to offer when updating `instalada`: `ultima` (what Modrinth gives as newest) if its
/// channel is the same or more stable; if not, the newest of `todas` with such a channel
/// that is also later than the installed one, if that one `fits` the instance: after changing
/// Minecraft, the newest that fits may be older. It never goes down a channel (release > beta >
/// alpha).
pub(crate) fn elegir_actualizacion(
    instalada: &ContentVersion,
    fits: bool,
    ultima: ContentVersion,
    todas: Vec<ContentVersion>,
) -> Option<ContentVersion> {
    let minimo = instalada.release.rank();
    if ultima.release.rank() >= minimo {
        return Some(ultima);
    }
    todas
        .into_iter()
        .filter(|v| {
            v.release.rank() >= minimo
                && v.id != instalada.id
                && (!fits || v.date_published > instalada.date_published)
        })
        .max_by(|a, b| a.date_published.cmp(&b.date_published))
}

// Facade with flat names for the CLI and the Flutter bridge.
impl Core {
    pub async fn search_content(&self, q: &ContentQuery) -> Result<Page<ProjectHit>> {
        self.content().search(q).await
    }

    pub async fn content_versions(
        &self,
        source: Source,
        project: &str,
        mc: Option<&str>,
        loader: Option<LoaderKind>,
    ) -> Result<Vec<ContentVersion>> {
        self.content().versions(source, project, mc, loader).await
    }

    pub async fn install_content(
        &self,
        instance: &str,
        source: Source,
        project: &str,
        version: Option<&str>,
        world: Option<&str>,
    ) -> Result<InstallOutcome> {
        self.content()
            .install(instance, source, project, version, world)
            .await
    }

    pub async fn list_content(&self, instance: &str) -> Result<Vec<InstalledContent>> {
        self.content().list(instance).await
    }

    /// Icons (best effort) of what is installed: see `Content::icons`.
    pub async fn content_icons(&self, instance: &str) -> Result<Vec<ContentIcon>> {
        self.content().icons(instance).await
    }

    pub async fn find_content(&self, instance: &str, file: &str) -> Result<InstalledContent> {
        self.content().find(instance, file).await
    }

    /// Fails if there is nothing that `remove_content` would delete for `file`.
    pub async fn check_content_to_remove(&self, instance: &str, file: &str) -> Result<()> {
        self.content().find_to_remove(instance, file).await?;
        Ok(())
    }

    pub async fn set_content_enabled(
        &self,
        instance: &str,
        file: &str,
        enabled: bool,
    ) -> Result<InstalledContent> {
        self.content().set_enabled(instance, file, enabled).await
    }

    pub async fn remove_content(&self, instance: &str, file: &str) -> Result<InstalledContent> {
        self.content().remove(instance, file).await
    }

    pub async fn check_content_updates(&self, instance: &str) -> Result<Vec<UpdateAvailable>> {
        self.content().check_updates(instance).await
    }

    /// Updates a file with a backup first (see `Content::update`).
    pub async fn update_content(
        &self,
        instance: &str,
        file: &str,
    ) -> Result<Option<UpdatedContent>> {
        self.content().update(instance, file).await
    }

    /// Like `update_content`, for several `files` with a single backup (see
    /// `Content::update_files`).
    pub async fn update_content_files(
        &self,
        instance: &str,
        files: &[String],
    ) -> Result<Vec<Result<Option<UpdatedContent>>>> {
        self.content().update_files(instance, files).await
    }

    /// Changes an installed file to another version of its project, with a backup first, and
    /// says which dependencies it added (see `Content::change_version`).
    pub async fn change_content_version(
        &self,
        instance: &str,
        file: &str,
        version: &str,
    ) -> Result<(UpdatedContent, Vec<InstalledItem>)> {
        self.content().change_version(instance, file, version).await
    }

    pub async fn identify_content(&self, instance: &str) -> Result<IdentifyReport> {
        self.content().identify(instance).await
    }

    /// Instala un modpack detectando su formato (`.mrpack` o zip de CurseForge).
    pub async fn install_modpack(
        &self,
        source: &str,
        name: Option<String>,
    ) -> Result<ModpackInstall> {
        self.content().install_modpack(source, name).await
    }

    /// Like [`Core::install_modpack`], with the SHA-1 that the API gives for the file.
    pub async fn install_modpack_sha1(
        &self,
        source: &str,
        name: Option<String>,
        sha1: Option<&str>,
    ) -> Result<ModpackInstall> {
        self.content()
            .install_modpack_sha1(source, name, sha1)
            .await
    }
}
