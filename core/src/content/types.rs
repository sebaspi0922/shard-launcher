//! Types common to Modrinth, CurseForge and the Horizon registry.

use serde::{Deserialize, Serialize};

use crate::instance::LoaderKind;

/// Platform a project comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Modrinth,
    CurseForge,
    /// Registro oficial de mods de Horizon (`content::horizon`).
    Horizon,
}

impl Source {
    /// Valor de `source` en `content.json`.
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Modrinth => "modrinth",
            Source::CurseForge => "curseforge",
            Source::Horizon => "horizon",
        }
    }

    /// Default source for an instance: the Horizon registry in Horizon instances
    /// (Modrinth does not have their mods), Modrinth in the rest.
    pub fn default_for(loader: LoaderKind) -> Self {
        match loader {
            LoaderKind::Horizon => Source::Horizon,
            _ => Source::Modrinth,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "modrinth" => Some(Source::Modrinth),
            "curseforge" => Some(Source::CurseForge),
            "horizon" => Some(Source::Horizon),
            _ => None,
        }
    }
}

/// Tipo de contenido.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContentKind {
    #[default]
    Mod,
    ResourcePack,
    Shader,
    Datapack,
    Modpack,
}

impl ContentKind {
    /// Valor de `type` en `content.json`.
    pub fn as_str(self) -> &'static str {
        match self {
            ContentKind::Mod => "mod",
            ContentKind::ResourcePack => "resourcepack",
            ContentKind::Shader => "shader",
            ContentKind::Datapack => "datapack",
            ContentKind::Modpack => "modpack",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "mod" | "mods" => ContentKind::Mod,
            "resourcepack" | "resourcepacks" => ContentKind::ResourcePack,
            "shader" | "shaders" | "shaderpack" | "shaderpacks" => ContentKind::Shader,
            "datapack" | "datapacks" => ContentKind::Datapack,
            "modpack" | "modpacks" => ContentKind::Modpack,
            _ => return None,
        })
    }

    /// Folder inside the game directory; datapacks live in each world.
    pub fn folder(self) -> Option<&'static str> {
        match self {
            ContentKind::Mod => Some("mods"),
            ContentKind::ResourcePack => Some("resourcepacks"),
            ContentKind::Shader => Some("shaderpacks"),
            ContentKind::Datapack | ContentKind::Modpack => None,
        }
    }

    /// Whether the instance's loader filters the compatible versions.
    pub fn uses_loader(self) -> bool {
        matches!(self, ContentKind::Mod | ContentKind::Modpack)
    }

    /// `project_type` de Modrinth.
    pub fn modrinth_type(self) -> &'static str {
        self.as_str()
    }

    /// `classId` de CurseForge.
    pub fn curseforge_class(self) -> u32 {
        match self {
            ContentKind::Mod => 6,
            ContentKind::ResourcePack => 12,
            ContentKind::Shader => 6552,
            ContentKind::Datapack => 6945,
            ContentKind::Modpack => 4471,
        }
    }

    pub fn from_curseforge_class(class: u32) -> Option<Self> {
        [
            ContentKind::Mod,
            ContentKind::ResourcePack,
            ContentKind::Shader,
            ContentKind::Datapack,
            ContentKind::Modpack,
        ]
        .into_iter()
        .find(|k| k.curseforge_class() == class)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortOrder {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

impl SortOrder {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "relevance" => SortOrder::Relevance,
            "downloads" => SortOrder::Downloads,
            "follows" => SortOrder::Follows,
            "newest" => SortOrder::Newest,
            "updated" => SortOrder::Updated,
            _ => return None,
        })
    }

    /// Value of `index` in the Modrinth search.
    pub fn modrinth_index(self) -> &'static str {
        match self {
            SortOrder::Relevance => "relevance",
            SortOrder::Downloads => "downloads",
            SortOrder::Follows => "follows",
            SortOrder::Newest => "newest",
            SortOrder::Updated => "updated",
        }
    }

    /// Valor de `sortField` en CurseForge.
    pub fn curseforge_field(self) -> u32 {
        match self {
            SortOrder::Relevance => 1,
            SortOrder::Downloads => 6,
            SortOrder::Follows => 2,
            SortOrder::Newest => 11,
            SortOrder::Updated => 3,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ContentQuery {
    pub source: Source,
    pub kind: ContentKind,
    pub text: String,
    pub mc: Option<String>,
    /// Only applies to the types that depend on the loader (mods and modpacks).
    pub loader: Option<LoaderKind>,
    pub offset: u32,
    pub limit: u32,
    pub sort: SortOrder,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub offset: u32,
    pub limit: u32,
    pub total: u32,
}

/// Project from a search or a project's page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectHit {
    pub source: Source,
    /// Project id (numeric in CurseForge).
    pub id: String,
    pub slug: String,
    /// `None` if it is a type that is not managed (plugins, etc.).
    pub kind: Option<ContentKind>,
    pub title: String,
    pub description: String,
    pub author: Option<String>,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub follows: u64,
    pub categories: Vec<String>,
    pub date_modified: Option<String>,
    /// Modrinth: some of its versions are a datapack. `kind` can be another one: a project can
    /// have both a mod and a datapack.
    #[serde(skip)]
    pub datapack: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseType {
    Release,
    Beta,
    Alpha,
}

impl ReleaseType {
    /// Higher is better: a release is preferred to a beta.
    pub fn rank(self) -> u8 {
        match self {
            ReleaseType::Release => 2,
            ReleaseType::Beta => 1,
            ReleaseType::Alpha => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VersionFile {
    pub filename: String,
    pub url: String,
    pub sha1: Option<String>,
    /// Only the Horizon registry (which gives no SHA-1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub size: u64,
    pub primary: bool,
    /// The URL was not given by the API (CurseForge without `downloadUrl`): it may fail.
    pub fallback_url: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DependencyKind {
    Required,
    Optional,
    Incompatible,
    Embedded,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Dependency {
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub kind: DependencyKind,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ContentVersion {
    pub source: Source,
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub version_number: String,
    pub mc_versions: Vec<String>,
    /// In lowercase: `fabric`, `forge`, `iris`…
    pub loaders: Vec<String>,
    pub release: ReleaseType,
    pub date_published: String,
    pub files: Vec<VersionFile>,
    pub dependencies: Vec<Dependency>,
}

impl ContentVersion {
    /// Primary file (or the first one that looks like a `.jar`/`.zip`).
    pub fn primary_file(&self) -> Option<&VersionFile> {
        self.files
            .iter()
            .find(|f| f.primary)
            .or_else(|| {
                self.files.iter().find(|f| {
                    let n = f.filename.to_ascii_lowercase();
                    n.ends_with(".jar") || n.ends_with(".zip")
                })
            })
            .or_else(|| self.files.first())
    }

    /// The file to install as `kind`. For a datapack it is the `.zip`, the only one that the game
    /// loads: the primary file of a version that is also a mod is its `.jar`. Horizon's registry
    /// gives a single file, with its own names.
    pub fn file_for(&self, kind: ContentKind) -> Option<&VersionFile> {
        if kind != ContentKind::Datapack || self.source == Source::Horizon {
            return self.primary_file();
        }
        let is_zip = |f: &&VersionFile| f.filename.to_ascii_lowercase().ends_with(".zip");
        self.primary_file()
            .filter(is_zip)
            .or_else(|| self.files.iter().find(is_zip))
    }

    pub fn required_dependencies(&self) -> impl Iterator<Item = &Dependency> {
        self.dependencies
            .iter()
            .filter(|d| d.kind == DependencyKind::Required)
    }
}

/// Modrinth/CurseForge loader names that an instance on Minecraft `mc` accepts.
/// Quilt also runs Fabric mods, and NeoForge the Forge ones on 1.20.1, where it was still a
/// fork of it.
pub fn loader_names(loader: LoaderKind, mc: &str) -> Vec<&'static str> {
    match loader {
        LoaderKind::Fabric => vec!["fabric"],
        LoaderKind::Quilt => vec!["quilt", "fabric"],
        LoaderKind::Forge => vec!["forge"],
        LoaderKind::NeoForge if mc == "1.20.1" => vec!["neoforge", "forge"],
        LoaderKind::NeoForge => vec!["neoforge"],
        _ => Vec::new(),
    }
}

pub(crate) fn is_for_neoforge(v: &ContentVersion) -> bool {
    v.loaders.iter().any(|l| l.eq_ignore_ascii_case("neoforge"))
}

/// Modrinth "loaders" of the types that do not depend on the game's loader.
pub const NON_MOD_LOADERS: &[&str] = &[
    "minecraft",
    "datapack",
    "iris",
    "optifine",
    "canvas",
    "vanilla",
];
