//! Official Horizon mod registry: the `index.json` published by horizon-rust/horizon-mods
//! (schema 1; format in `docs/modding/src/reference/registry-index.md` of Horizon). Shard
//! reads it, offers what a Horizon instance can load and installs each file checked: over
//! https from a GitHub release, with the index's size and SHA-256, the minisign signature if
//! the project has a key and, for `.hmod` files, with its `horizon-mod.toml` saying the same
//! as the index.
//!
//! What is offered:
//! - `mod` (content or wasm packages, `.hmod`) → `horizon-mods/<id>.hmod`, activated with the
//!   line `mod.<id>:true` in `horizon-mods.txt`.
//! - `shader` (`.hshader`) and `shaderpack` (zip with `shaders/`) → `shaderpacks/`; Horizon
//!   loads both from there.
//! - `resourcepack` → `resourcepacks/`; `datapack` → `saves/<mundo>/datapacks/`.
//!
//! What is not: `native-mod` (native code that runs with the player's permissions would have
//! to be built), `modpack` or unknown types; nor what is revoked, nor versions that ask for
//! capabilities other than `registries`, like the official launcher.
//!
//! The index is kept for a few minutes in the process's memory, not on disk.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use super::install::{InstallOutcome, InstalledItem, SkippedItem, UpdateAvailable};
use super::manage::{InstalledContent, content_path, existing_off};
use super::types::{
    ContentKind, ContentQuery, ContentVersion, Page, ProjectHit, ReleaseType, SortOrder, Source,
    VersionFile,
};
use super::{Content, ContentFile, load_index, update_index};
use crate::doctor::version::maven_cmp;
use crate::download::{Sha256File, download_sha256, part_path};
use crate::events::{Event, ProgressUnit, TaskGuard};
use crate::fsutil::{blocking, write_atomic};
use crate::horizon::BuildContent;
use crate::install::next_task_id;
use crate::instance::{Instance, LoaderKind};
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

/// Official `index.json`; the `horizon_mods_index_url` setting changes it.
pub const DEFAULT_INDEX_URL: &str = "https://horizon-rust.github.io/horizon-mods/index.json";
/// Schema that Shard understands: a higher one changes the meaning of some field.
const SCHEMA: u32 = 1;
/// How long the read index is valid (the registry is regenerated once a day).
const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
/// The largest file the registry accepts.
pub const MAX_FILE: u64 = 64 << 20;
/// Folder of the `.hmod` files, next to `options.txt`.
pub(crate) const MODS_DIR: &str = "horizon-mods";
/// Which mods are active (`mod.<id>:true`), next to `options.txt`.
pub(crate) const MOD_LIST: &str = "horizon-mods.txt";
/// Un `horizon-mod.toml` mayor no es un manifiesto.
const MAX_MANIFEST: u64 = 64 * 1024;
/// The only capabilities that are installed (those of the official launcher).
const CAPABILITIES: &[&str] = &["registries"];

/// The last index read and where from.
pub struct IndexCache {
    url: String,
    at: Instant,
    index: Arc<Index>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Index {
    pub projects: Vec<Project>,
    pub revoked: Vec<Revoked>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Project {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub icon: Option<String>,
    /// Minisign public key: with it, each version is signed.
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub stars: u64,
    #[serde(default)]
    pub updated: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Newest first.
    #[serde(default, deserialize_with = "lenient")]
    pub versions: Vec<Version>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Version {
    pub version: String,
    #[serde(default)]
    pub published: String,
    /// Line of the content API (mods and `.hshader`); for packs, their format.
    #[serde(default)]
    pub api: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// The mods it needs (only the required ones).
    #[serde(default, deserialize_with = "lenient")]
    pub dependencies: Vec<Dependency>,
    /// Minecraft version.
    pub game: String,
    pub file: FileEntry,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Dependency {
    pub id: String,
    /// Range of versions (`^1`).
    pub version: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct FileEntry {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    /// Text of the `.minisig` (if the project has a key).
    #[serde(default)]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Revoked {
    pub id: String,
    /// Without a hash: all the project's versions.
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Deserialize)]
struct Head {
    schema: u32,
}

#[derive(Deserialize)]
struct RawIndex {
    #[serde(default, deserialize_with = "lenient")]
    projects: Vec<Project>,
    #[serde(default, deserialize_with = "lenient")]
    revoked: Vec<Revoked>,
}

/// A list in which what is not understood is skipped: like Horizon's reader, a malformed
/// project or version does not bring down the whole index.
fn lenient<'de, D, T>(d: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(raw
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect())
}

impl Index {
    /// Reads `index.json`. A schema higher than 1 is an error: it could change what a field
    /// means. Unknown fields are ignored.
    pub(crate) fn parse(text: &str, url: &str) -> Result<Self> {
        let head: Head = serde_json::from_str(text).map_err(|e| Error::json(url, e))?;
        if head.schema > SCHEMA {
            return Err(Error::InvalidInput(format!(
                "the Horizon mod registry at {url} uses index schema {}; this Shard reads schema {SCHEMA}: update Shard",
                head.schema
            )));
        }
        let raw: RawIndex = serde_json::from_str(text).map_err(|e| Error::json(url, e))?;
        Ok(Index {
            projects: raw.projects,
            revoked: raw.revoked,
        })
    }

    pub(crate) fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    /// Is the whole project (`sha256: None`) or that file revoked?
    fn revoked(&self, id: &str, sha256: Option<&str>) -> bool {
        self.revoked.iter().any(|r| {
            r.id == id
                && match (&r.sha256, sha256) {
                    (None, _) => true,
                    (Some(h), Some(s)) => h.eq_ignore_ascii_case(s),
                    (Some(_), None) => false,
                }
        })
    }
}

/// Shard content type of a registry `kind` that is offered.
pub(crate) fn content_kind(kind: &str) -> Option<ContentKind> {
    match kind {
        "mod" => Some(ContentKind::Mod),
        "shader" | "shaderpack" => Some(ContentKind::Shader),
        "resourcepack" => Some(ContentKind::ResourcePack),
        "datapack" => Some(ContentKind::Datapack),
        _ => None,
    }
}

/// What the instance loads: Minecraft and the content API lines of its build.
#[derive(Debug, Clone)]
pub(crate) struct Compat {
    pub game: Option<String>,
    pub mod_api: Vec<String>,
    pub shader_api: Vec<String>,
}

impl Compat {
    /// Without an instance (a standalone search): the fallback lines.
    fn without_build(game: Option<String>) -> Self {
        Self {
            game,
            mod_api: BuildContent::mod_api(None),
            shader_api: BuildContent::shader_api(None),
        }
    }
}

/// Why the whole project is not offered, if it is not offered.
fn project_refusal(index: &Index, p: &Project) -> Option<String> {
    let why = match p.kind.as_str() {
        "native-mod" => {
            "is a native mod: it compiles native code that runs with your permissions, and Shard does not install those".to_owned()
        }
        "modpack" => "is a Horizon modpack, which Shard does not install yet".to_owned(),
        k if content_kind(k).is_none() => format!("is of kind {k:?}, which Shard does not install"),
        _ if index.revoked(&p.id, None) => "was revoked from the Horizon registry".to_owned(),
        _ => return None,
    };
    Some(why)
}

/// Why a version is not offered to that instance, if it is not offered.
fn version_refusal(index: &Index, p: &Project, v: &Version, compat: &Compat) -> Option<String> {
    if index.revoked(&p.id, Some(&v.file.sha256)) {
        return Some("was revoked from the Horizon registry".into());
    }
    if let Some(extra) = v
        .capabilities
        .iter()
        .find(|c| !CAPABILITIES.contains(&c.as_str()))
    {
        return Some(format!(
            "asks for the capability {extra:?}; only \"registries\" is installed"
        ));
    }
    if let Some(game) = &compat.game
        && v.game != *game
    {
        return Some(format!("is for Minecraft {}, not {game}", v.game));
    }
    let lines = match p.kind.as_str() {
        "mod" => Some(&compat.mod_api),
        "shader" => Some(&compat.shader_api),
        _ => None,
    };
    if let Some(lines) = lines
        && !lines.contains(&v.api)
    {
        return Some(format!(
            "needs content API {}, and the instance's Horizon build loads {}",
            v.api,
            lines.join(", ")
        ));
    }
    match (&p.key, &v.file.signature) {
        (Some(_), None) => {
            return Some("has no signature, and its project signs every version".into());
        }
        // Like the official launcher: a signature without a key to check it against is neither
        // accepted nor ignored.
        (None, Some(_)) => {
            return Some("is signed, but its project has no key to check the signature".into());
        }
        _ => {}
    }
    if v.file.size > MAX_FILE {
        return Some("is larger than 64 MiB".into());
    }
    None
}

/// The newest version offered to that instance; if there is none, the reason why the newest
/// one is not offered.
fn newest_offered<'a>(
    index: &Index,
    p: &'a Project,
    compat: &Compat,
) -> std::result::Result<&'a Version, String> {
    p.versions
        .iter()
        .find(|v| version_refusal(index, p, v, compat).is_none())
        .ok_or_else(|| match p.versions.first() {
            Some(v) => format!(
                "has no version this instance can load (the newest, {}, {})",
                v.version,
                version_refusal(index, p, v, compat).unwrap_or_default()
            ),
            None => "has no versions".into(),
        })
}

fn hit(p: &Project) -> ProjectHit {
    ProjectHit {
        source: Source::Horizon,
        id: p.id.clone(),
        slug: p.id.clone(),
        kind: content_kind(&p.kind),
        title: if p.name.is_empty() {
            p.id.clone()
        } else {
            p.name.clone()
        },
        description: p.summary.clone(),
        author: (!p.authors.is_empty()).then(|| p.authors.join(", ")),
        icon_url: p.icon.clone(),
        downloads: p.downloads,
        follows: p.stars,
        categories: p.categories.clone(),
        date_modified: p.updated.clone(),
        datapack: false,
    }
}

/// A registry version as a content version. Its id is its number.
fn content_version(p: &Project, v: &Version) -> ContentVersion {
    ContentVersion {
        source: Source::Horizon,
        id: v.version.clone(),
        project_id: p.id.clone(),
        name: v.version.clone(),
        version_number: v.version.clone(),
        mc_versions: vec![v.game.clone()],
        loaders: vec!["horizon".into()],
        release: ReleaseType::Release,
        date_published: v.published.clone(),
        files: vec![VersionFile {
            filename: v.file.name.clone(),
            url: v.file.url.clone(),
            sha1: None,
            sha256: Some(v.file.sha256.to_ascii_lowercase()),
            size: v.file.size,
            primary: true,
            fallback_url: false,
        }],
        dependencies: Vec::new(),
    }
}

fn search(index: &Index, q: &ContentQuery, compat: &Compat) -> Page<ProjectHit> {
    let words: Vec<String> = q.text.split_whitespace().map(str::to_lowercase).collect();
    let mut found: Vec<&Project> = index
        .projects
        .iter()
        .filter(|p| content_kind(&p.kind) == Some(q.kind))
        .filter(|p| project_refusal(index, p).is_none())
        .filter(|p| newest_offered(index, p, compat).is_ok())
        .filter(|p| {
            let hay =
                format!("{} {} {} {}", p.id, p.name, p.summary, p.tags.join(" ")).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect();
    let in_name = |p: &Project| {
        let name = format!("{} {}", p.id, p.name).to_lowercase();
        !words.is_empty() && words.iter().all(|w| name.contains(w))
    };
    match q.sort {
        SortOrder::Relevance => {
            found.sort_by_key(|p| (!in_name(p), std::cmp::Reverse(p.downloads)))
        }
        SortOrder::Downloads => found.sort_by_key(|p| std::cmp::Reverse(p.downloads)),
        SortOrder::Follows => found.sort_by_key(|p| std::cmp::Reverse(p.stars)),
        SortOrder::Newest | SortOrder::Updated => {
            found.sort_by(|a, b| b.updated.cmp(&a.updated));
        }
    }
    let limit = if q.limit == 0 { 20 } else { q.limit };
    let total = u32::try_from(found.len()).unwrap_or(u32::MAX);
    let items = found
        .into_iter()
        .skip(q.offset as usize)
        .take(limit as usize)
        .map(hit)
        .collect();
    Page {
        items,
        offset: q.offset,
        limit,
        total,
    }
}

/// Name of the file in its folder: a mod is `<id>.hmod` (as the Horizon launcher leaves it);
/// the rest, the index name with its extension.
pub(crate) fn dest_name(kind: ContentKind, project_id: &str, file_name: &str) -> Result<String> {
    if kind == ContentKind::Mod {
        if !valid_mod_id(project_id) {
            return Err(Error::InvalidInput(format!(
                "{project_id:?} is not a valid Horizon mod id"
            )));
        }
        return Ok(format!("{project_id}.hmod"));
    }
    single_segment(file_name)?;
    let lower = file_name.to_ascii_lowercase();
    let ok = !file_name.starts_with('.')
        && match kind {
            ContentKind::Shader => lower.ends_with(".hshader") || lower.ends_with(".zip"),
            _ => lower.ends_with(".zip"),
        };
    if ok {
        Ok(file_name.to_owned())
    } else {
        Err(Error::InvalidInput(format!(
            "{file_name:?} is not a file name Shard installs for a {}",
            kind.as_str()
        )))
    }
}

/// Is it an asset of a GitHub release
/// (`https://github.com/<dueño>/<repo>/releases/download/<tag>/<archivo>`)?
/// It is the only thing the registry publishes and the only thing the official launcher
/// accepts; GitHub redirects to `*.githubusercontent.com`, which the core's network already
/// allows.
pub(crate) fn github_release_asset(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    if u.scheme() != "https"
        || u.host_str() != Some("github.com")
        || u.port().is_some()
        || u.query().is_some()
        || !u.username().is_empty()
    {
        return false;
    }
    let Some(segs) = u.path_segments() else {
        return false;
    };
    let segs: Vec<&str> = segs.collect();
    let plain = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'%'))
    };
    matches!(segs.as_slice(), [owner, repo, "releases", "download", tag, name]
        if [owner, repo, tag, name].iter().all(|s| plain(s)))
}

/// Is the mod active in this `horizon-mods.txt`? (format of `horizon_mod_package::mod_list`:
/// `clave:valor` lines; a content mod is off unless it says `mod.<id>:true`).
pub(crate) fn mod_on(text: &str, id: &str) -> bool {
    let key = format!("mod.{id}");
    text.lines()
        .filter_map(|l| l.split_once(':'))
        .any(|(k, v)| k.trim() == key && v.trim() == "true")
}

/// The text with the mod activated (a single `mod.<id>:true` line, in the place of the first
/// one there was) or with no line of its own. The other lines stay as they are, byte for
/// byte.
pub(crate) fn with_mod(text: &str, id: &str, on: bool) -> String {
    let key = format!("mod.{id}");
    let mut out = String::with_capacity(text.len() + key.len() + 6);
    let mut done = false;
    for line in text.split_inclusive('\n') {
        let mine = line.split_once(':').is_some_and(|(k, _)| k.trim() == key);
        if !mine {
            out.push_str(line);
        } else if on && !done {
            out.push_str(&key);
            out.push_str(":true\n");
            done = true;
        }
    }
    if on && !done {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&key);
        out.push_str(":true\n");
    }
    out
}

/// Is `id` a Horizon mod id (`[a-z0-9_]{1,64}`)?
pub(crate) fn valid_mod_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Id with which `horizon-mods.txt` turns on the `.hmod` `file` of `horizon-mods/`: that of
/// its `horizon-mod.toml`, like Horizon, and if it cannot be read, the name without `.hmod`.
/// `None` if neither is a valid id.
pub(crate) async fn hmod_mod_id(game_dir: &Path, file: &str) -> Option<String> {
    let stem = file.strip_suffix(".hmod")?.to_owned();
    let path = game_dir.join(MODS_DIR).join(file);
    let from_manifest = blocking(move || {
        read_manifest::<ManifestId>(&path)
            .map(|m| m.id)
            .map_err(Error::InvalidInput)
    })
    .await
    .ok();
    from_manifest
        .filter(|id| valid_mod_id(id))
        .or_else(|| valid_mod_id(&stem).then_some(stem))
}

/// Serializes the read-modify cycles of `horizon-mods.txt` in the process.
static MOD_LIST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn read_mod_list(game_dir: &Path) -> Result<String> {
    let path = game_dir.join(MOD_LIST);
    match tokio::fs::read_to_string(&path).await {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(Error::io(&path, e)),
    }
}

/// Turns a mod on or off in `horizon-mods.txt` (turning off is removing its line).
pub(crate) async fn set_mod(core: &Core, game_dir: &Path, id: &str, on: bool) -> Result<()> {
    let _guard = MOD_LIST_LOCK.lock().await;
    let _turn = core.save_turn("content").await;
    let text = read_mod_list(game_dir).await?;
    let new = with_mod(&text, id, on);
    if new == text {
        return Ok(());
    }
    write_atomic(&game_dir.join(MOD_LIST), new.as_bytes()).await
}

/// `horizon-mods.txt` as it is (`None` if it does not exist), to leave it the same if the
/// operation that changes it fails afterwards.
async fn mod_list_snapshot(game_dir: &Path) -> Result<Option<String>> {
    let path = game_dir.join(MOD_LIST);
    match tokio::fs::read_to_string(&path).await {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(&path, e)),
    }
}

/// Leaves `horizon-mods.txt` as in [`mod_list_snapshot`] (best effort: it is called when
/// something else already failed).
async fn restore_mod_list(core: &Core, game_dir: &Path, before: Option<String>) {
    let _guard = MOD_LIST_LOCK.lock().await;
    let _turn = core.save_turn("content").await;
    let path = game_dir.join(MOD_LIST);
    let restored = match before {
        Some(text) => write_atomic(&path, text.as_bytes()).await,
        None => tokio::fs::remove_file(&path)
            .await
            .or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(Error::io(&path, e)),
            }),
    };
    if let Err(e) = restored {
        tracing::warn!(error = %e, "could not restore horizon-mods.txt");
    }
}

/// What is checked on the already downloaded file (and with its SHA-256 and size already
/// checked): the signature, if the project has a key, and the manifest of a `.hmod`.
fn check_downloaded(path: &Path, p: &Project, v: &Version) -> Result<()> {
    if let Some(key) = &p.key {
        let what = format!("{} {}", p.id, v.version);
        let sig = v
            .file
            .signature
            .as_deref()
            .ok_or_else(|| Error::SignatureInvalid { what: what.clone() })?;
        if let Err(why) = verify_signature(path, key, sig) {
            tracing::warn!(project = %p.id, version = %v.version, %why, "Horizon signature rejected");
            return Err(Error::SignatureInvalid { what });
        }
    }
    if p.kind == "mod" {
        check_manifest(path, &p.id, &v.version, &v.api)?;
    }
    Ok(())
}

/// Minisign signature with the project's key. Only the prehash one (that of `minisign` since
/// 0.8), like the official launcher (`verify_stream`): an old signature, without prehash, is
/// rejected.
pub(crate) fn verify_signature(
    path: &Path,
    key: &str,
    sig: &str,
) -> std::result::Result<(), String> {
    use std::io::Read;
    let pk = minisign_verify::PublicKey::from_base64(key.trim()).map_err(|e| e.to_string())?;
    let sig = minisign_verify::Signature::decode(sig).map_err(|e| e.to_string())?;
    let mut verifier = pk.verify_stream(&sig).map_err(|e| e.to_string())?;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        verifier.update(&buf[..n]);
    }
    verifier.finalize().map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct ModManifest {
    id: String,
    version: String,
    api: String,
}

#[derive(Deserialize)]
struct ManifestId {
    id: String,
}

/// The `horizon-mod.toml` of a `.hmod`, read as `T`; the error says why not.
fn read_manifest<T: DeserializeOwned>(path: &Path) -> std::result::Result<T, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("not a valid .hmod ({e})"))?;
    let mut entry = zip
        .by_name("horizon-mod.toml")
        .map_err(|_| "it has no horizon-mod.toml".to_owned())?;
    if entry.size() > MAX_MANIFEST {
        return Err("its horizon-mod.toml is too large".into());
    }
    let mut text = String::new();
    entry
        .by_ref()
        .take(MAX_MANIFEST)
        .read_to_string(&mut text)
        .map_err(|e| format!("its horizon-mod.toml can't be read ({e})"))?;
    toml::from_str(&text).map_err(|e| format!("its horizon-mod.toml is invalid ({e})"))
}

/// The `.hmod`'s `horizon-mod.toml` says the same id, version and API as the index.
fn check_manifest(path: &Path, id: &str, version: &str, api: &str) -> Result<()> {
    let name = format!("{id}.hmod");
    let bad = |why: String| Error::InvalidInput(format!("{name}: {why}; not installed"));
    let m: ModManifest = read_manifest(path).map_err(bad)?;
    if m.id != id || m.version != version || m.api != api {
        return Err(bad(format!(
            "its horizon-mod.toml says id {:?}, version {:?}, api {:?}, and the registry lists {id:?}, {version:?}, {api:?}",
            m.id, m.version, m.api
        )));
    }
    Ok(())
}

async fn sha256_of(path: &Path) -> Result<String> {
    let path = path.to_path_buf();
    blocking(move || {
        use sha2::Digest;
        use std::io::Read;
        let mut f = std::fs::File::open(&path).map_err(|e| Error::io(&path, e))?;
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf).map_err(|e| Error::io(&path, e))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(hex::encode(h.finalize()))
    })
    .await
}

/// Is it a file with that SHA-256?
pub(super) async fn has_sha256(path: &Path, expected: &str) -> bool {
    path.is_file()
        && sha256_of(path)
            .await
            .is_ok_and(|h| h.eq_ignore_ascii_case(expected))
}

/// A file that is going to be installed.
struct Planned {
    kind: ContentKind,
    project: Project,
    version: Version,
    entry_file: String,
    dest: PathBuf,
    /// It is already on disk, identical: it is only recorded.
    present: bool,
}

impl Content {
    /// Index URL: the one from the setting or the official one.
    async fn horizon_index_url(&self) -> (String, bool) {
        match self.core.settings().await.horizon_mods_index_url {
            Some(u) => (u, true),
            None => (DEFAULT_INDEX_URL.to_owned(), false),
        }
    }

    /// The registry index (from memory if it was read recently).
    pub(crate) async fn horizon_index(&self) -> Result<Arc<Index>> {
        let (url, _) = self.horizon_index_url().await;
        {
            let cache = self.core.inner.horizon_index.lock().unwrap();
            if let Some(c) = cache.as_ref()
                && c.url == url
                && c.at.elapsed() < CACHE_TTL
            {
                return Ok(c.index.clone());
            }
        }
        if !https_or_loopback(&url) {
            return Err(Error::InvalidInput(format!(
                "the Horizon mod registry URL {url} (horizon_mods_index_url) must use https; plain http is only allowed on localhost"
            )));
        }
        let text = self.core.get_text(&url).await?;
        let index = Arc::new(Index::parse(&text, &url)?);
        *self.core.inner.horizon_index.lock().unwrap() = Some(IndexCache {
            url,
            at: Instant::now(),
            index: index.clone(),
        });
        Ok(index)
    }

    /// What the Horizon instance loads. If its saved build does not declare `content` (or is no
    /// longer on disk), the fallback lines ([`crate::horizon::api::FALLBACK_CONTENT_API`]).
    pub(crate) async fn horizon_compat(&self, inst: &Instance) -> Result<Compat> {
        if inst.game.loader != LoaderKind::Horizon {
            return Err(Error::InvalidInput(format!(
                "{} is not a Horizon instance: the Horizon registry only installs into Horizon instances",
                inst.id
            )));
        }
        let content = match &inst.game.loader_version {
            Some(tag) => self
                .core
                .horizon_build(tag)
                .await
                .ok()
                .and_then(|b| b.info.content),
            None => None,
        };
        Ok(Compat {
            game: Some(inst.game.mc.clone()),
            mod_api: BuildContent::mod_api(content.as_ref()),
            shader_api: BuildContent::shader_api(content.as_ref()),
        })
    }

    async fn compat_for(&self, instance: Option<&str>, mc: Option<&str>) -> Result<Compat> {
        match instance {
            Some(i) => {
                let inst = self.core.find_instance(i).await?;
                self.horizon_compat(&inst).await
            }
            None => Ok(Compat::without_build(mc.map(str::to_owned))),
        }
    }

    /// Searches the Horizon registry for what is offered: with `instance`, what that Horizon
    /// instance loads; without it, what matches `q.mc` and the fallback content API.
    pub async fn search_horizon(
        &self,
        q: &ContentQuery,
        instance: Option<&str>,
    ) -> Result<Page<ProjectHit>> {
        let compat = self.compat_for(instance, q.mc.as_deref()).await?;
        let index = self.horizon_index().await?;
        Ok(search(&index, q, &compat))
    }

    /// Sheet of a registry project.
    pub(crate) async fn horizon_project(&self, id: &str) -> Result<ProjectHit> {
        let index = self.horizon_index().await?;
        index
            .project(id)
            .map(hit)
            .ok_or_else(|| not_in_registry(id))
    }

    /// Versions that are offered (newest first), as in [`Content::search_horizon`].
    pub async fn versions_horizon(
        &self,
        project: &str,
        instance: Option<&str>,
        mc: Option<&str>,
    ) -> Result<Vec<ContentVersion>> {
        let compat = self.compat_for(instance, mc).await?;
        let index = self.horizon_index().await?;
        let p = index
            .project(project)
            .ok_or_else(|| not_in_registry(project))?;
        if let Some(why) = project_refusal(&index, p) {
            return Err(Error::InvalidInput(format!("{} {why}", p.id)));
        }
        Ok(p.versions
            .iter()
            .filter(|v| version_refusal(&index, p, v, &compat).is_none())
            .map(|v| content_version(p, v))
            .collect())
    }

    /// A registry version (offered or not).
    pub(crate) async fn horizon_version(
        &self,
        project: &str,
        version: &str,
    ) -> Result<ContentVersion> {
        let index = self.horizon_index().await?;
        let p = index
            .project(project)
            .ok_or_else(|| not_in_registry(project))?;
        p.versions
            .iter()
            .find(|v| v.version == version)
            .map(|v| content_version(p, v))
            .ok_or_else(|| version_not_in_registry(project, version))
    }

    /// Whether a registry file can be downloaded from `url`: a GitHub release asset (or, with
    /// an index of your own, from its own server, over https except on loopback).
    pub(crate) async fn check_horizon_origin(&self, name: &str, url: &str) -> Result<()> {
        let (index_url, custom) = self.horizon_index_url().await;
        if custom && https_or_loopback(url) && same_origin(&index_url, url) {
            return Ok(());
        }
        if self.check_origin(Source::Horizon, url).is_ok() {
            return Ok(());
        }
        Err(Error::InvalidInput(format!(
            "{name}: not downloaded, the registry's URL is not an https GitHub release asset ({url})"
        )))
    }

    /// Downloads the version to `tmp` and checks it whole; if something fails, it leaves nothing
    /// in `tmp`.
    pub(crate) async fn horizon_download(
        &self,
        project: &str,
        version: &str,
        tmp: &Path,
    ) -> Result<()> {
        let index = self.horizon_index().await?;
        let p = index
            .project(project)
            .ok_or_else(|| not_in_registry(project))?;
        let v = p
            .versions
            .iter()
            .find(|v| v.version == version)
            .ok_or_else(|| version_not_in_registry(project, version))?;
        self.fetch_verified(p, v, tmp, |_, _| {}).await
    }

    /// Downloads a file and puts it in its place.
    async fn fetch_planned(&self, p: &Planned) -> Result<()> {
        let tmp = part_path(&p.dest);
        self.fetch_verified(&p.project, &p.version, &tmp, |_, _| {})
            .await?;
        if let Err(e) = tokio::fs::rename(&tmp, &p.dest).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(Error::io(&p.dest, e));
        }
        Ok(())
    }

    async fn fetch_verified(
        &self,
        p: &Project,
        v: &Version,
        tmp: &Path,
        progress: impl Fn(u64, u64),
    ) -> Result<()> {
        let file = Sha256File {
            url: &v.file.url,
            sha256: &v.file.sha256,
            size: Some(v.file.size),
        };
        download_sha256(self.core.http(), &file, tmp, progress).await?;
        let (path, p2, v2) = (tmp.to_path_buf(), p.clone(), v.clone());
        let checked = blocking(move || check_downloaded(&path, &p2, &v2)).await;
        if checked.is_err() {
            let _ = tokio::fs::remove_file(tmp).await;
        }
        checked
    }

    /// Installs registry projects from Horizon into a Horizon instance (all or nothing; what is
    /// already installed is skipped). `version` pins the version of a single project. Datapacks
    /// need `world`.
    pub(crate) async fn install_horizon(
        &self,
        inst: &Instance,
        projects: &[&str],
        version: Option<&str>,
        world: Option<&str>,
        dry_run: bool,
    ) -> Result<InstallOutcome> {
        let compat = self.horizon_compat(inst).await?;
        let index = self.horizon_index().await?;
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let index_path = self.index_path(&inst.id)?;
        let installed = load_index(&index_path).await?;

        let mut planned: Vec<Planned> = Vec::new();
        let mut skipped = Vec::new();
        let mut warnings = Vec::new();
        for &id in projects {
            let p = index.project(id).ok_or_else(|| not_in_registry(id))?;
            if planned.iter().any(|x| x.project.id == p.id) {
                skipped.push(SkippedItem {
                    project_id: p.id.clone(),
                    project_name: Some(p.name.clone()),
                    reason: "already installed by this operation".into(),
                });
                continue;
            }
            if super::install::installed_on_disk(
                &game_dir, &installed, "horizon", &p.id, None, world,
            )
            .await
            {
                skipped.push(SkippedItem {
                    project_id: p.id.clone(),
                    project_name: Some(p.name.clone()),
                    reason: "already installed; to change version use the updates".into(),
                });
                continue;
            }
            if let Some(why) = project_refusal(&index, p) {
                return Err(Error::InvalidInput(format!("{} {why}", p.id)));
            }
            let kind = content_kind(&p.kind).expect("project_refusal checks it");
            let v = match version {
                Some(want) => {
                    let v = p
                        .versions
                        .iter()
                        .find(|v| v.version == want)
                        .ok_or_else(|| version_not_in_registry(&p.id, want))?;
                    if let Some(why) = version_refusal(&index, p, v, &compat) {
                        return Err(Error::InvalidInput(format!("{} {want} {why}", p.id)));
                    }
                    v
                }
                None => newest_offered(&index, p, &compat)
                    .map_err(|why| Error::InvalidInput(format!("{} {why}", p.id)))?,
            };
            let target_world = if kind == ContentKind::Datapack {
                let w = world.ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "{} is a data pack: pass the world it goes into (--world)",
                        p.id
                    ))
                })?;
                single_segment(w)?;
                if !game_dir.join("saves").join(w).is_dir() {
                    return Err(Error::InvalidInput(format!(
                        "there is no world {w:?} in the instance"
                    )));
                }
                Some(w)
            } else {
                None
            };
            let name = dest_name(kind, &p.id, &v.file.name)?;
            self.check_horizon_origin(&name, &v.file.url).await?;
            let entry_file = match target_world {
                Some(w) => format!("{w}/{name}"),
                None => name.clone(),
            };
            let dest = content_path(&game_dir, kind, &entry_file)?;
            if planned.iter().any(|x| x.dest == dest) {
                return Err(Error::InvalidInput(format!(
                    "two projects would install the same file: {entry_file}"
                )));
            }
            let present = match existing(kind, &dest).await {
                None => false,
                Some(path) if has_sha256(&path, &v.file.sha256).await => true,
                Some(path) => {
                    return Err(Error::AlreadyExists(format!(
                        "{} already exists and is a different file; remove it first (`shard content remove`)",
                        path.display()
                    )));
                }
            };
            if p.key.is_none() {
                warnings.push(format!(
                    "{}: its author does not sign it; only the registry's SHA-256 was checked",
                    p.id
                ));
            }
            planned.push(Planned {
                kind,
                project: p.clone(),
                version: v.clone(),
                entry_file,
                dest,
                present,
            });
        }

        let mods: Vec<(&str, &Version)> = planned
            .iter()
            .map(|p| (p.project.id.as_str(), &p.version))
            .collect();
        let missing = self.missing_mods(inst, &game_dir, &mods).await?;
        let missing_dependencies = missing.len();
        warnings.extend(missing);

        let result = |dry_run: bool, planned: &[Planned], skipped, warnings| InstallOutcome {
            instance_id: inst.id.clone(),
            dry_run,
            installed: planned
                .iter()
                .map(|p| InstalledItem {
                    kind: p.kind,
                    project_id: p.project.id.clone(),
                    project_name: hit(&p.project).title,
                    version_id: p.version.version.clone(),
                    version_number: p.version.version.clone(),
                    file: p.entry_file.clone(),
                    dependency: false,
                    already_present: p.present,
                })
                .collect(),
            skipped,
            warnings,
            missing_dependencies,
        };
        if dry_run || planned.is_empty() {
            return Ok(result(dry_run, &planned, skipped, warnings));
        }

        let task_id = next_task_id();
        let task = TaskGuard::new(&self.core.inner.events, task_id);
        let events = self.core.inner.events.clone();
        let total = planned.iter().filter(|p| !p.present).count() as u64;
        let mut fresh: Vec<&Planned> = Vec::new();
        // What was in `horizon-mods.txt` before turning on the new mods.
        let mut mods_before: Option<Option<String>> = None;
        let outcome: Result<()> = async {
            for p in planned.iter().filter(|p| !p.present) {
                events.emit(Event::Progress {
                    task_id,
                    owner: None,
                    stage: "content".into(),
                    done: fresh.len() as u64,
                    total,
                    unit: ProgressUnit::Files,
                });
                self.fetch_planned(p).await?;
                fresh.push(p);
            }
            // As in `install_queue`: another install that failed in the meantime deleted what this
            // one had not recorded yet.
            for p in &planned {
                if existing(p.kind, &p.dest).await.is_none() {
                    self.fetch_planned(p).await?;
                    fresh.push(p);
                }
            }
            if planned.iter().any(|p| p.kind == ContentKind::Mod) {
                mods_before = Some(mod_list_snapshot(&game_dir).await?);
            }
            for p in planned.iter().filter(|p| p.kind == ContentKind::Mod) {
                set_mod(&self.core, &game_dir, &p.project.id, true).await?;
            }
            let mut orphans = Vec::new();
            for p in &planned {
                orphans.extend(
                    super::install::orphan_entries(&game_dir, &installed, "horizon", &p.project.id)
                        .await,
                );
            }
            update_index(self, &inst.id, |idx| {
                for (kind, file) in &orphans {
                    idx.remove(kind, file);
                }
                for p in &planned {
                    idx.upsert(ContentFile {
                        kind: p.kind.as_str().into(),
                        file: p.entry_file.clone(),
                        enabled: true,
                        source: Source::Horizon.as_str().into(),
                        project_id: Some(p.project.id.clone()),
                        project_name: Some(hit(&p.project).title),
                        version_id: Some(p.version.version.clone()),
                        version_number: Some(p.version.version.clone()),
                        sha1: None,
                        url: Some(p.version.file.url.clone()),
                        category: None,
                    });
                }
                Ok(())
            })
            .await
        }
        .await;
        if outcome.is_err() {
            // As in `install_queue`: what another install recorded in the meantime is its file now.
            // An entry from before is not: its file was missing.
            let recorded = load_index(&index_path).await.unwrap_or_default();
            for p in &fresh {
                let entry = recorded.find(p.kind.as_str(), &p.entry_file);
                if entry.is_none() || entry == installed.find(p.kind.as_str(), &p.entry_file) {
                    let _ = tokio::fs::remove_file(&p.dest).await;
                }
            }
            if let Some(before) = mods_before {
                restore_mod_list(&self.core, &game_dir, before).await;
            }
            self.core.forget_recreated(&inst.id).await;
        }
        task.finish(&outcome);
        outcome?;
        Ok(result(false, &planned, skipped, warnings))
    }

    /// The [`Content::missing_mods`] of the version that a mod is about to be updated to. None if
    /// the mod is turned off: the game does not load it, so it needs nothing yet.
    pub(crate) async fn missing_mods_of_update(
        &self,
        inst: &Instance,
        update: &UpdateAvailable,
    ) -> Result<Vec<String>> {
        let game_dir = self.core.instance_game_dir(&inst.id)?;
        let id = update.project_id.as_str();
        if !mod_on(&read_mod_list(&game_dir).await?, id) {
            return Ok(Vec::new());
        }
        let index = self.horizon_index().await?;
        let new = index
            .project(id)
            .and_then(|p| p.versions.iter().find(|v| v.version == update.latest.id))
            .ok_or_else(|| version_not_in_registry(id, &update.latest.id))?;
        self.missing_mods(inst, &game_dir, &[(id, new)]).await
    }

    /// A warning for each required mod of `mods` that is neither in it nor turned on in
    /// `horizon-mods/` (also those put there by hand): without it, Horizon leaves out the mod that
    /// needs it.
    async fn missing_mods(
        &self,
        inst: &Instance,
        game_dir: &Path,
        mods: &[(&str, &Version)],
    ) -> Result<Vec<String>> {
        if mods.iter().all(|(_, v)| v.dependencies.is_empty()) {
            return Ok(Vec::new());
        }
        let mut there = Vec::new();
        for c in self.list_disk(&inst.id).await? {
            if c.kind == ContentKind::Mod {
                there.extend(hmod_mod_id(game_dir, &c.file).await);
            }
        }
        let list = read_mod_list(game_dir).await?;
        let mut missing = Vec::new();
        for (id, v) in mods {
            for d in &v.dependencies {
                let why = if mods.iter().any(|(id, _)| *id == d.id) {
                    continue;
                } else if !there.contains(&d.id) {
                    "not installed"
                } else if !mod_on(&list, &d.id) {
                    "disabled"
                } else {
                    continue;
                };
                missing.push(format!(
                    "{id} needs {} {}, which is {why}: without it, Horizon leaves {id} out of the game",
                    d.id, d.version
                ));
            }
        }
        Ok(missing)
    }

    /// Updates for what was installed from the registry: the newest version offered to the
    /// instance, if it is not the installed one or an earlier one.
    pub(crate) async fn horizon_updates(
        &self,
        inst: &Instance,
        items: &[InstalledContent],
    ) -> Result<Vec<UpdateAvailable>> {
        let ours: Vec<&InstalledContent> = items
            .iter()
            .filter(|i| i.source == Source::Horizon.as_str() && i.project_id.is_some())
            .collect();
        if ours.is_empty() || inst.game.loader != LoaderKind::Horizon {
            return Ok(Vec::new());
        }
        let compat = self.horizon_compat(inst).await?;
        let index = self.horizon_index().await?;
        let mut out = Vec::new();
        for item in ours {
            let pid = item.project_id.as_deref().expect("filtrado");
            let Some(p) = index.project(pid) else {
                continue;
            };
            if project_refusal(&index, p).is_some() {
                continue;
            }
            let Ok(newest) = newest_offered(&index, p, &compat) else {
                continue;
            };
            let pos = |want: &str| p.versions.iter().position(|v| v.version == want);
            // Newest first: the installed one has to go after the offered one. If the registry no
            // longer lists it, their numbers decide.
            let newer = item.version_number.as_deref().is_none_or(|current| {
                match (pos(current), pos(&newest.version)) {
                    (Some(old), Some(new)) => old > new,
                    _ => maven_cmp(&newest.version, current).is_gt(),
                }
            });
            if !newer {
                continue;
            }
            out.push(UpdateAvailable {
                kind: item.kind,
                file: item.file.clone(),
                enabled: item.enabled,
                project_id: p.id.clone(),
                project_name: item.project_name.clone(),
                current_version: item.version_number.clone(),
                latest: content_version(p, newest),
            });
        }
        Ok(out)
    }
}

/// The copy on disk at the destination (active or disabled).
async fn existing(kind: ContentKind, dest: &Path) -> Option<PathBuf> {
    if tokio::fs::try_exists(dest).await.unwrap_or(false) {
        return Some(dest.to_path_buf());
    }
    existing_off(kind, dest)
}

/// Can the index or its files be read from `url`? Only https, except on loopback
/// (`127.0.0.1`, `::1`, `localhost`: a local mirror or the tests), where there is no network
/// to cross. Without TLS, the index's SHA-256 protects nothing.
fn https_or_loopback(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    match u.scheme() {
        "https" => true,
        "http" => match u.host() {
            Some(url::Host::Domain(d)) => d == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

fn not_in_registry(id: &str) -> Error {
    Error::InvalidInput(format!("{id:?} is not in the Horizon mod registry"))
}

fn version_not_in_registry(id: &str, version: &str) -> Error {
    Error::VersionNotFound(format!("{id} {version} (not in the Horizon mod registry)"))
}
