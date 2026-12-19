//! Contenido de Bedrock desde CurseForge (docs/bedrock.md, «Contenido»): buscar, ver las
//! versiones de un proyecto e instalarlo con la clave del usuario. Es el cliente de Java con
//! otro `gameId` ([`BEDROCK_GAME_ID`]); la instalación es la de un archivo (`content.rs`).
//!
//! - Nada de la API se guarda en disco (condiciones de uso de CurseForge, 3.1(e)): el archivo
//!   se baja a una carpeta temporal que se borra siempre.
//! - Si la API no da `downloadUrl`, el autor no deja bajarlo desde otras apps: no se arma la
//!   URL del CDN a mano, se da la página del proyecto para bajarlo e importarlo.

use serde::{Deserialize, Serialize};

use super::content::{ImportReport, Staging, is_archive};
use super::host::Host;
use crate::content::curseforge::{BEDROCK_GAME_ID, CfProject, CurseForge};
use crate::content::{
    Content, ContentVersion, Page, ProjectHit, SortOrder, Source, VersionFile, pick_best,
};
use crate::download::{DownloadTask, download_one};
use crate::fsutil::blocking;
use crate::instance::Instance;
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

/// Clases de CurseForge que Shard ofrece en Bedrock. Scripts (6940) y Skins (6925), no por
/// ahora.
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

/// Una búsqueda de Bedrock: sin versión ni loader, que CurseForge no usa para Bedrock.
#[derive(Debug, Clone, Default)]
pub struct BedrockQuery {
    pub class: BedrockClass,
    pub text: String,
    pub sort: SortOrder,
    pub offset: u32,
    pub limit: u32,
}

/// Un proyecto de Bedrock: la ficha común (con `kind: null`) más su clase y su página.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BedrockProject {
    #[serde(flatten)]
    pub project: ProjectHit,
    /// `addon`, `texture` o `world`; `None` si es de una clase que Shard no ofrece.
    #[serde(rename = "type")]
    pub class: Option<BedrockClass>,
    /// Página del proyecto en CurseForge.
    pub website_url: Option<String>,
}

/// Un proyecto instalado (o, con `dry_run`, el que se instalaría).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectInstall {
    pub project_id: String,
    pub project_name: String,
    pub version_id: String,
    pub version_number: String,
    pub filename: String,
    /// SHA-1 de la API con el que se comprobó la descarga.
    pub sha1: Option<String>,
    /// Lo que dejó la instalación del archivo (vacío con `dry_run`).
    #[serde(flatten)]
    pub report: ImportReport,
}

/// Resultado de `shard content install` en una instancia Bedrock (docs/cli-json.md).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BedrockInstall {
    pub instance_id: String,
    pub dry_run: bool,
    pub projects: Vec<ProjectInstall>,
    pub warnings: Vec<String>,
}

/// Lo que se va a bajar de un proyecto, ya comprobado.
struct Planned {
    project: CfProject,
    version: ContentVersion,
    file: VersionFile,
}

/// El proyecto, si es de Bedrock; si es de otro juego, `invalid_input`.
async fn bedrock_project(cf: &CurseForge, project: &str) -> Result<CfProject> {
    let p = cf.project_info(project).await?;
    if p.game_id != Some(BEDROCK_GAME_ID) {
        return Err(Error::InvalidInput(format!(
            "{} (CurseForge project {}) is not Minecraft Bedrock content. Search with \
             `shard content search <text> --edition bedrock`.",
            p.hit.title, p.hit.id
        )));
    }
    Ok(p)
}

/// Un archivo que la instalación de Bedrock sabe abrir (por su extensión).
fn installable(v: &ContentVersion) -> bool {
    v.primary_file().is_some_and(|f| is_archive(&f.filename))
}

impl Content {
    /// El cliente de CurseForge de estas URLs y esta clave, para Bedrock.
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

    /// Archivos de un proyecto de Bedrock que se pueden instalar: disponibles y con extensión
    /// de Bedrock, el más nuevo primero. Los que el autor no deja bajar desde otras apps salen
    /// con `url` vacía y `fallback_url: true`.
    pub async fn bedrock_versions(&self, project: &str) -> Result<Vec<ContentVersion>> {
        let cf = self.bedrock_curseforge();
        let p = bedrock_project(&cf, project).await?;
        let mut versions = cf.available_files(&p.hit.id).await?;
        versions.retain(installable);
        Ok(versions)
    }

    /// El archivo de un proyecto que se instalaría, comprobado sin bajar nada.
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

    /// Baja el archivo a una carpeta temporal (comprobando el SHA-1 de la API, si lo da), lo
    /// instala y borra la carpeta, también si algo falla.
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

    /// Instala proyectos de CurseForge en una instancia Bedrock, uno tras otro. Antes de bajar
    /// nada comprueba todos (que sean de Bedrock, que tengan un archivo instalable y que el
    /// autor deje bajarlo). Con `world`, deja los packs activos en ese mundo. Con `dry_run`
    /// solo devuelve qué archivo se bajaría de cada uno.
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
        // Sin red todavía: que el motor tenga dónde instalar y que el juego esté cerrado.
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

    /// Instala proyectos de CurseForge en una instancia Bedrock (ver
    /// [`Content::bedrock_install_with`]). Con el juego abierto falla (`instance_running`) si
    /// Shard puede saberlo.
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
