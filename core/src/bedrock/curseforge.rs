//! Bedrock content from CurseForge (docs/bedrock.md, «Contenido»): search, see a project's
//! versions and install it with the user's key. It is the Java client with another `gameId`
//! ([`BEDROCK_GAME_ID`]); the installation is that of a file (`content.rs`).
//!
//! - Nothing from the API is stored on disk (CurseForge terms of use, 3.1(e)): the file is
//!   downloaded to a temporary folder that is always deleted.
//! - If the API gives no `downloadUrl`, the author does not allow downloading it from other
//!   apps: the CDN URL is not built by hand, the project page is given so it can be
//!   downloaded and imported.

use serde::{Deserialize, Serialize};

use super::content::{ImportReport, Staging, is_archive};
use super::host::Host;
use crate::content::curseforge::{BEDROCK_GAME_ID, CfProject, CurseForge};
use crate::content::{
    Content, ContentKind, ContentVersion, Page, ProjectHit, SortOrder, Source, VersionFile,
    pick_best,
};
use crate::download::{DownloadTask, download_one};
use crate::fsutil::blocking;
use crate::instance::Instance;
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

/// CurseForge classes that Shard offers in Bedrock. Scripts (6940) and Skins (6925), not for
/// now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BedrockClass {
    /// Add-ons: behavior y resource packs.
    #[default]
    Addon,
    /// Texturas (resource packs).
    Texture,
    /// Mapas y mundos.
    World,
}

impl BedrockClass {
    pub const ALL: [BedrockClass; 3] = [
        BedrockClass::Addon,
        BedrockClass::Texture,
        BedrockClass::World,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            BedrockClass::Addon => "addon",
            BedrockClass::Texture => "texture",
            BedrockClass::World => "world",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "addon" | "addons" => BedrockClass::Addon,
            "texture" | "textures" | "texturepack" | "texturepacks" => BedrockClass::Texture,
            "world" | "worlds" | "map" | "maps" => BedrockClass::World,
            _ => return None,
        })
    }

    /// `classId` de CurseForge (de `/v1/categories?gameId=78022&classesOnly=true`).
    pub fn curseforge_class(self) -> u32 {
        match self {
            BedrockClass::Addon => 4984,
            BedrockClass::Texture => 6929,
            BedrockClass::World => 6913,
        }
    }

    pub fn from_curseforge_class(class: u32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|c| c.curseforge_class() == class)
    }
}

/// A Bedrock search: no version or loader, which CurseForge does not use for Bedrock.
#[derive(Debug, Clone, Default)]
pub struct BedrockQuery {
    pub class: BedrockClass,
    pub text: String,
    pub sort: SortOrder,
    pub offset: u32,
    pub limit: u32,
}

/// A Bedrock project: the common sheet (with `kind: null`) plus its class and its page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BedrockProject {
    #[serde(flatten)]
    pub project: ProjectHit,
    /// `addon`, `texture` or `world`; `None` if it is of a class that Shard does not offer.
    #[serde(rename = "type")]
    pub class: Option<BedrockClass>,
    /// Project page on CurseForge.
    pub website_url: Option<String>,
}

/// An installed project (or, with `dry_run`, the one that would be installed).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectInstall {
    pub project_id: String,
    pub project_name: String,
    pub version_id: String,
    pub version_number: String,
    pub filename: String,
    /// SHA-1 from the API against which the download was checked.
    pub sha1: Option<String>,
    /// What the installation of the file left (empty with `dry_run`).
    #[serde(flatten)]
    pub report: ImportReport,
}

/// Result of `shard content install` on a Bedrock instance (docs/cli-json.md).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BedrockInstall {
    pub instance_id: String,
    pub dry_run: bool,
    pub projects: Vec<ProjectInstall>,
    pub warnings: Vec<String>,
}

/// What is going to be downloaded from a project, already checked.
struct Planned {
    project: CfProject,
    version: ContentVersion,
    file: VersionFile,
}

/// The project, if it is a Bedrock one; if it is from another game, `invalid_input`.
async fn bedrock_project(cf: &CurseForge, project: &str) -> Result<CfProject> {
    let p = cf.project_info(project, ContentKind::Mod).await?;
    if p.game_id != Some(BEDROCK_GAME_ID) {
        return Err(Error::InvalidInput(format!(
            "{} (CurseForge project {}) is not Minecraft Bedrock content. Search with \
             `shard content search <text> --edition bedrock`.",
            p.hit.title, p.hit.id
        )));
    }
    Ok(p)
}

/// A file that the Bedrock installation knows how to open (by its extension).
fn installable(v: &ContentVersion) -> bool {
    v.primary_file().is_some_and(|f| is_archive(&f.filename))
}

impl Content {
    /// The CurseForge client for these URLs and this key, for Bedrock.
    fn bedrock_curseforge(&self) -> CurseForge {
        self.curseforge.clone().for_game(BEDROCK_GAME_ID)
    }

    /// Busca add-ons, texturas o mundos de Bedrock en CurseForge (necesita la clave).
    pub async fn bedrock_search(&self, q: &BedrockQuery) -> Result<Page<BedrockProject>> {
        let page = self
            .bedrock_curseforge()
            .search_class(
                q.class.curseforge_class(),
                &q.text,
                q.sort,
                q.offset,
                q.limit,
            )
            .await?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|p| BedrockProject {
                    class: p.class_id.and_then(BedrockClass::from_curseforge_class),
                    website_url: p.website_url,
                    project: p.hit,
                })
                .collect(),
            offset: page.offset,
            limit: page.limit,
            total: page.total,
        })
    }

    /// Files of a Bedrock project that can be installed: available and with a Bedrock
    /// extension, newest first. Those that the author does not allow downloading from other
    /// apps come out with an empty `url` and `fallback_url: true`.
    pub async fn bedrock_versions(&self, project: &str) -> Result<Vec<ContentVersion>> {
        let cf = self.bedrock_curseforge();
        let p = bedrock_project(&cf, project).await?;
        let mut versions = cf.available_files(&p.hit.id).await?;
        versions.retain(installable);
        Ok(versions)
    }

    /// The file of a project that would be installed, checked without downloading anything.
    async fn bedrock_plan(
        &self,
        cf: &CurseForge,
        project: &str,
        version: Option<&str>,
    ) -> Result<Planned> {
        let p = bedrock_project(cf, project).await?;
        let title = p.hit.title.clone();
        let v = match version {
            Some(id) => cf
                .available_file(&p.hit.id, id)
                .await?
                .filter(installable)
                .ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "File {id} of {title} cannot be installed: it is not available or is \
                         not a Bedrock file. List the ones that are with `shard content \
                         versions {} --edition bedrock`.",
                        p.hit.id
                    ))
                })?,
            None => {
                let mut all = cf.available_files(&p.hit.id).await?;
                all.retain(installable);
                pick_best(all).ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "{title} has no file Shard can install (.mcpack, .mcaddon, .mcworld, \
                         .mctemplate or .zip)."
                    ))
                })?
            }
        };
        let Some(file) = v.primary_file().cloned() else {
            return Err(Error::InvalidInput(format!("{title} has no files.")));
        };
        if file.url.is_empty() {
            let page = p
                .website_url
                .clone()
                .unwrap_or_else(|| format!("its CurseForge page (project {})", p.hit.id));
            return Err(Error::InvalidInput(format!(
                "The author of {title} does not allow downloads from other apps. Download {} \
                 from {page} and install it with `shard content import <instance> <file>`.",
                file.filename
            )));
        }
        single_segment(&file.filename)?;
        if self.check_origin(Source::CurseForge, &file.url).is_err() {
            return Err(Error::InvalidInput(format!(
                "{} is not downloaded: {} is not an https address on a CurseForge server.",
                file.filename, file.url
            )));
        }
        Ok(Planned {
            project: p,
            version: v,
            file,
        })
    }

    /// Downloads the file to a temporary folder (checking the API's SHA-1, if it gives one),
    /// installs it and deletes the folder, also if something fails.
    async fn bedrock_download_and_import(
        &self,
        host: &Host,
        instance: &Instance,
        file: &VersionFile,
        world: Option<&str>,
    ) -> Result<ImportReport> {
        let cache = self.core.paths().root().join("cache");
        let staging = blocking(move || Staging::new(&cache)).await?;
        let dest = staging.0.join(&file.filename);
        download_one(
            self.core.http(),
            &DownloadTask {
                url: file.url.clone(),
                dest: dest.clone(),
                sha1: file.sha1.clone(),
                size: (file.size > 0).then_some(file.size),
            },
        )
        .await?;
        self.core
            .bedrock_import_content_with(host, instance, &dest, world)
            .await
    }

    /// Installs CurseForge projects into a Bedrock instance, one after another. Before
    /// downloading anything it checks all of them (that they are Bedrock ones, that they have an
    /// installable file and that the author allows downloading it). With `world`, it leaves the
    /// packs active in that world. With `dry_run` it only returns which file would be downloaded
    /// for each one.
    pub(crate) async fn bedrock_install_with(
        &self,
        host: &Host,
        instance: &Instance,
        projects: &[&str],
        version: Option<&str>,
        world: Option<&str>,
        dry_run: bool,
    ) -> Result<BedrockInstall> {
        if projects.is_empty() {
            return Err(Error::InvalidInput("Give at least one project.".into()));
        }
        if version.is_some() && projects.len() > 1 {
            return Err(Error::InvalidInput(
                "A version id only works with a single project.".into(),
            ));
        }
        // No network yet: that the engine has somewhere to install and that the game is closed.
        self.core.bedrock_content_dirs(host, instance).await?;
        self.core.ensure_instance_stopped(&instance.id).await?;
        let cf = self.bedrock_curseforge();
        let mut planned = Vec::new();
        for project in projects {
            planned.push(self.bedrock_plan(&cf, project, version).await?);
        }
        let warnings = planned
            .iter()
            .filter(|p| p.file.sha1.is_none())
            .map(|p| {
                format!(
                    "{}: CurseForge gives no SHA-1, so the download is not verified.",
                    p.file.filename
                )
            })
            .collect();
        let mut out = Vec::new();
        for p in planned {
            let report = if dry_run {
                ImportReport::default()
            } else {
                self.bedrock_download_and_import(host, instance, &p.file, world)
                    .await?
            };
            out.push(ProjectInstall {
                project_id: p.project.hit.id,
                project_name: p.project.hit.title,
                version_id: p.version.id,
                version_number: p.version.version_number,
                filename: p.file.filename,
                sha1: p.file.sha1,
                report,
            });
        }
        Ok(BedrockInstall {
            instance_id: instance.id.clone(),
            dry_run,
            projects: out,
            warnings,
        })
    }
}

impl Core {
    /// Ver [`Content::bedrock_search`].
    pub async fn bedrock_search_content(&self, q: &BedrockQuery) -> Result<Page<BedrockProject>> {
        self.content().bedrock_search(q).await
    }

    /// Ver [`Content::bedrock_versions`].
    pub async fn bedrock_content_versions(&self, project: &str) -> Result<Vec<ContentVersion>> {
        self.content().bedrock_versions(project).await
    }

    /// Installs CurseForge projects into a Bedrock instance (see
    /// [`Content::bedrock_install_with`]). With the game open it fails (`instance_running`) if
    /// Shard can tell.
    pub async fn bedrock_install_content(
        &self,
        instance: &Instance,
        projects: &[&str],
        version: Option<&str>,
        world: Option<&str>,
        dry_run: bool,
    ) -> Result<BedrockInstall> {
        self.content()
            .bedrock_install_with(
                &self.bedrock_host(),
                instance,
                projects,
                version,
                world,
                dry_run,
            )
            .await
    }
}

#[cfg(test)]
#[path = "curseforge_tests.rs"]
mod tests;
