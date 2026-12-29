//! Modpacks: Modrinth `.mrpack` and CurseForge zip. They download the files with SHA-1 and
//! extract the `overrides` with zip-slip protection into a hidden folder, which is placed as an
//! instance when it is complete. If something fails, the folder is deleted.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use super::manage::{DISABLED_SUFFIX, classify};
use super::types::{ContentKind, Source};
use super::upgrade::record::{
    PackRecord, RECORD_FILE, UpgradeRecord, checked_sha1, files_in, sha1_of,
};
use super::{Content, ContentFile, ContentIndex, save_index};
use crate::download::{
    DownloadTask, Mirrors, Verify, download_all_with, download_one_with, sha1_file,
};
use crate::events::{Event, ProgressUnit, TaskGuard};
use crate::fsutil::{BorraAlSoltar, blocking, read_json, sync_tree, write_json};
use crate::install::next_task_id;
use crate::instance::{GameVersion, Instance, LoaderKind, one_line_name, slugify};
use crate::net::Validators;
use crate::notice::{self, Notice, Warnings};
use crate::paths::{safe_join, single_segment};
use crate::{Error, Result};

/// Servers from which `.mrpack` downloads are accepted.
pub const MRPACK_HOSTS: &[&str] = &[
    "cdn.modrinth.com",
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];
/// Domains from which downloads of a CurseForge modpack are accepted.
pub const CURSEFORGE_HOST_SUFFIXES: &[&str] = &["forgecdn.net", "curseforge.com"];
/// Server from which Modrinth serves the files of its versions.
pub const MODRINTH_FILE_HOSTS: &[&str] = &["cdn.modrinth.com"];

/// Maximum bytes read from `modrinth.index.json` / `manifest.json`.
const MAX_INDEX_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum uncompressed bytes of the `overrides` (against zip bombs).
const MAX_OVERRIDES_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct ModpackInstall {
    pub instance: Instance,
    pub files_total: usize,
    pub files_downloaded: usize,
    pub overrides_extracted: usize,
    #[serde(flatten)]
    pub warnings: Warnings,
}

/// Vista previa de `install_modpack` (`--dry-run`).
#[derive(Debug, Clone, Serialize)]
pub struct ModpackPreview {
    pub dry_run: bool,
    pub format: PackFormat,
    /// Name the instance would have (the id is decided on creation).
    pub name: String,
    pub game: GameVersion,
    pub files_total: usize,
    /// Paths inside the instance of the files that would be downloaded.
    pub files: Vec<String>,
    #[serde(flatten)]
    pub warnings: Warnings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackFormat {
    Modrinth,
    CurseForge,
}

/// Why a file is not downloaded: its server is not from the source or it is not https.
#[derive(Debug)]
pub(crate) struct OriginRejected {
    /// `Modrinth` o `CurseForge`.
    pub source: &'static str,
    /// `https://servidor`, o `invalid URL`.
    pub host: String,
}

impl std::fmt::Display for OriginRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the download is not over https from a {} server ({})",
            self.source, self.host
        )
    }
}

/// What an install downloads, with the other addresses of each file, and its `content.json`
/// entries by path.
type PackDownloads = (Vec<DownloadTask>, Mirrors, Vec<(String, ContentFile)>);

/// A modpack read and validated, before creating the instance.
struct PackPlan<T> {
    name: String,
    /// The one its author gave it; `name` can be the person's.
    pack_name: String,
    game: GameVersion,
    files: Vec<T>,
    warnings: Warnings,
}

/// Looks at which index the zip brings.
async fn detect_format(pack: &Path) -> Result<PackFormat> {
    let pack = pack.to_path_buf();
    let (is_mr, is_cf) = blocking(move || {
        let file = std::fs::File::open(&pack).map_err(|e| Error::io(&pack, e))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| {
            Error::InvalidInput(format!("{}: not a valid zip ({e})", pack.display()))
        })?;
        let is_mr = zip.by_name("modrinth.index.json").is_ok();
        let is_cf = zip.by_name("manifest.json").is_ok();
        Ok((is_mr, is_cf))
    })
    .await?;
    match (is_mr, is_cf) {
        (true, _) => Ok(PackFormat::Modrinth),
        (false, true) => Ok(PackFormat::CurseForge),
        _ => Err(Error::InvalidInput(
            "the file is not a modpack (modrinth.index.json or manifest.json is missing)".into(),
        )),
    }
}

#[derive(Deserialize)]
struct MrIndex {
    #[serde(rename = "formatVersion")]
    format_version: u32,
    game: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    files: Vec<MrFile>,
    #[serde(default)]
    dependencies: HashMap<String, String>,
}

#[derive(Deserialize)]
struct MrFile {
    path: String,
    #[serde(default)]
    hashes: HashMap<String, String>,
    #[serde(default)]
    env: Option<MrEnv>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default, rename = "fileSize")]
    file_size: Option<u64>,
}

#[derive(Deserialize)]
struct MrEnv {
    #[serde(default)]
    client: Option<String>,
}

#[derive(Deserialize)]
struct CfManifest {
    minecraft: CfMinecraft,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    files: Vec<CfFile>,
    #[serde(default)]
    overrides: Option<String>,
}

#[derive(Deserialize)]
struct CfMinecraft {
    version: String,
    #[serde(default, rename = "modLoaders")]
    mod_loaders: Vec<CfLoader>,
}

#[derive(Deserialize)]
struct CfLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize)]
struct CfFile {
    #[serde(rename = "projectID")]
    project_id: u64,
    #[serde(rename = "fileID")]
    file_id: u64,
    /// `false` if the author had it turned off when exporting the pack.
    #[serde(default = "default_true")]
    required: bool,
}

fn default_true() -> bool {
    true
}

/// Loader version without the Minecraft one in front: Forge and NeoForge 1.20.1 are published as
/// `<mc>-<loader>`, and some packs copy the whole name (`1.20.1-47.1.106` -> `47.1.106`).
pub(crate) fn loader_part(mc: &str, version: &str) -> String {
    let part = version.strip_prefix(mc).and_then(|v| v.strip_prefix('-'));
    part.unwrap_or(version).to_owned()
}

/// `dependencies` of a `.mrpack` -> Minecraft version and loader.
fn mrpack_game(deps: &HashMap<String, String>) -> Result<GameVersion> {
    let mc = deps
        .get("minecraft")
        .ok_or_else(|| {
            Error::InvalidInput("the modpack does not state the Minecraft version".into())
        })?
        .clone();
    let mut found = Vec::new();
    for (key, kind) in [
        ("fabric-loader", LoaderKind::Fabric),
        ("quilt-loader", LoaderKind::Quilt),
        ("forge", LoaderKind::Forge),
        ("neoforge", LoaderKind::NeoForge),
    ] {
        if let Some(v) = deps.get(key) {
            found.push((kind, v.clone()));
        }
    }
    if found.len() > 1 {
        return Err(Error::InvalidInput(
            "the modpack declares several loaders at once".into(),
        ));
    }
    Ok(match found.pop() {
        Some((loader, version)) => GameVersion {
            loader_version: Some(loader_part(&mc, &version)),
            mc,
            loader,
            extra: Default::default(),
        },
        None => GameVersion {
            mc,
            loader: LoaderKind::Vanilla,
            loader_version: None,
            extra: Default::default(),
        },
    })
}

/// `forge-47.2.0` -> (Forge, `47.2.0`).
pub(crate) fn parse_cf_loader(id: &str) -> Option<(LoaderKind, String)> {
    let (name, version) = id.split_once('-')?;
    let kind = match name.to_ascii_lowercase().as_str() {
        "forge" => LoaderKind::Forge,
        "neoforge" => LoaderKind::NeoForge,
        "fabric" => LoaderKind::Fabric,
        "quilt" => LoaderKind::Quilt,
        _ => return None,
    };
    Some((kind, version.to_owned()))
}

/// `minecraft` of a CurseForge manifest -> Minecraft version and loader (the primary one).
fn curseforge_game(minecraft: &CfMinecraft) -> GameVersion {
    let loader = minecraft
        .mod_loaders
        .iter()
        .find(|l| l.primary)
        .or_else(|| minecraft.mod_loaders.first())
        .and_then(|l| parse_cf_loader(&l.id));
    GameVersion {
        mc: minecraft.version.clone(),
        loader: loader.as_ref().map_or(LoaderKind::Vanilla, |(k, _)| *k),
        loader_version: loader.map(|(_, v)| loader_part(&minecraft.version, &v)),
        extra: Default::default(),
    }
}

/// That the path ends in a name and not in `/` or `.`: `mods/` or `mods/.` pass `safe_join`
/// but point to the folder, and downloading a file there leaves a file `mods` where the
/// folder should go.
fn nombra_un_archivo(path: &str) -> bool {
    !matches!(path.rsplit('/').next(), None | Some("" | "."))
}

/// The path of a file of the index, always with `/`. Some tools of Windows write `\`, and Prism
/// reads it like this too. The drives are refused on every system.
fn index_path(path: &str) -> Result<String> {
    let path = path.replace('\\', "/");
    let drive = |s: &str| matches!(s.as_bytes(), [d, b':', ..] if d.is_ascii_alphabetic());
    if safe_join(Path::new("/"), &path).is_err() || path.split('/').any(drive) {
        return Err(Error::InvalidPath(format!(
            "the modpack has an unsafe path: {path:?}"
        )));
    }
    if !nombra_un_archivo(&path) {
        return Err(Error::InvalidPath(format!(
            "the modpack has a path that is not a file: {path:?}"
        )));
    }
    let names: Vec<_> = path
        .split('/')
        .filter(|s| !matches!(*s, "" | "."))
        .collect();
    Ok(names.join("/"))
}

/// The files of the index that the client uses, once each: some packs list the same one twice. Two
/// different ones for one path are refused, because only one would stay.
fn index_files(files: Vec<MrFile>) -> Result<Vec<MrFile>> {
    let mut out: Vec<MrFile> = Vec::with_capacity(files.len());
    let mut places: HashMap<String, usize> = HashMap::new();
    for mut f in files {
        f.path = index_path(&f.path)?;
        let client = f.env.as_ref().and_then(|e| e.client.as_deref());
        if client == Some("unsupported") {
            continue;
        }
        match places.get(&f.path) {
            Some(&i) if out[i].hashes == f.hashes => out[i].downloads.append(&mut f.downloads),
            Some(_) => {
                return Err(Error::InvalidInput(format!(
                    "the modpack has two different files for the path {:?}",
                    f.path
                )));
            }
            None => {
                places.insert(f.path.clone(), out.len());
                out.push(f);
            }
        }
    }
    Ok(out)
}

/// Game path -> (type, name in `content.json`, active). An empty name (or world), `.` or one
/// with separators belongs to nobody: `None`.
pub(super) fn classify_path(path: &str) -> Option<(ContentKind, String, bool)> {
    let parts: Vec<&str> = path.split('/').collect();
    let (kind, prefix, name) = match parts.as_slice() {
        ["mods", name] => (ContentKind::Mod, None, *name),
        ["resourcepacks", name] => (ContentKind::ResourcePack, None, *name),
        ["shaderpacks", name] => (ContentKind::Shader, None, *name),
        ["saves", world, "datapacks", name] => (ContentKind::Datapack, Some(*world), *name),
        _ => return None,
    };
    let (base, enabled) = match name.strip_suffix(".disabled") {
        Some(b) => (b, false),
        None => (name, true),
    };
    if single_segment(base).is_err() || prefix.is_some_and(|w| single_segment(w).is_err()) {
        return None;
    }
    let file = match prefix {
        Some(w) => format!("{w}/{base}"),
        None => base.to_owned(),
    };
    Some((kind, file, enabled))
}

/// The id of the file in its address on CurseForge: `https://edge.forgecdn.net/files/<4>/<3>/<name>`,
/// with the id in two pieces, or `https://www.curseforge.com/api/v1/mods/<project>/files/<id>/…`.
pub(super) fn curseforge_file_id(url: &str) -> Option<u64> {
    let u = url::Url::parse(url).ok()?;
    let host = u.host_str()?;
    CURSEFORGE_HOST_SUFFIXES
        .iter()
        .find(|s| host == **s || host.ends_with(&format!(".{s}")))?;
    let segs: Vec<&str> = u.path_segments()?.collect();
    let at = segs.iter().position(|s| *s == "files")?;
    let first: u64 = segs.get(at + 1)?.parse().ok()?;
    if !host.ends_with("forgecdn.net") {
        return Some(first);
    }
    let rest: u64 = segs.get(at + 2)?.parse().ok().filter(|r| *r < 1000)?;
    first.checked_mul(1000)?.checked_add(rest)
}

/// Project and version of `https://cdn.modrinth.com/data/<proyecto>/versions/<versión>/<archivo>`.
/// Old files have the version's number there instead of its id (8 letters and digits): `None`.
fn modrinth_ids(url: &str) -> Option<(String, Option<String>)> {
    let u = url::Url::parse(url).ok()?;
    if u.host_str()? != "cdn.modrinth.com" {
        return None;
    }
    let segs: Vec<&str> = u.path_segments()?.collect();
    match segs.as_slice() {
        ["data", project, "versions", version, _, ..] => {
            let is_id = version.len() == 8 && version.bytes().all(|b| b.is_ascii_alphanumeric());
            Some(((*project).to_owned(), is_id.then(|| (*version).to_owned())))
        }
        _ => None,
    }
}

/// The name in the index of the pack; without one, that of its file.
fn pack_name(name: Option<String>, pack: &Path) -> String {
    let name = name
        .or_else(|| pack.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Modpack".into());
    one_line_name(&name)
}

/// What a pack puts in `game/`.
pub(super) struct PackContents {
    pub format: PackFormat,
    pub name: String,
    pub sha1: String,
    pub game: GameVersion,
    pub files: Vec<PackContent>,
    /// Folders of the zip with the files that are not downloaded.
    pub overrides: Vec<String>,
    pub warnings: Warnings,
}

pub(super) struct PackContent {
    /// In `game/`, with `/`.
    pub path: String,
    pub sha1: Option<String>,
    /// None: it is inside the zip.
    pub urls: Vec<String>,
    pub size: Option<u64>,
    pub entry: Option<ContentFile>,
}

fn mrpack_overrides() -> Vec<String> {
    vec!["overrides".to_owned(), "client-overrides".to_owned()]
}

fn mrpack_downloads(game_dir: &Path, planned: &[(String, MrFile)]) -> Result<PackDownloads> {
    let mut tasks = Vec::new();
    let mut mirrors = Mirrors::new();
    let mut entries: Vec<(String, ContentFile)> = Vec::new();
    for (path, f) in planned {
        let sha1 = f.hashes.get("sha1").cloned();
        let dest = safe_join(game_dir, path)?;
        mirrors.insert(dest.clone(), f.downloads[1..].to_vec());
        tasks.push(DownloadTask {
            url: f.downloads[0].clone(),
            dest,
            sha1: sha1.clone(),
            size: f.file_size,
        });
        if let Some((kind, file, enabled)) = classify_path(path) {
            // Any of them may be the one that works; Modrinth's says which mod it is.
            let known = f.downloads.iter().find(|u| modrinth_ids(u).is_some());
            let url = known.unwrap_or(&f.downloads[0]);
            let (project_id, version_id, source) = match modrinth_ids(url) {
                Some((p, v)) => (Some(p), v, Source::Modrinth.as_str()),
                None => (None, None, super::SOURCE_UNKNOWN),
            };
            entries.push((
                path.clone(),
                ContentFile {
                    kind: kind.as_str().into(),
                    file,
                    enabled,
                    source: source.into(),
                    project_id,
                    project_name: None,
                    version_id,
                    version_number: None,
                    sha1,
                    url: Some(url.clone()),
                    category: None,
                },
            ));
        }
    }
    Ok((tasks, mirrors, entries))
}

fn curseforge_downloads(
    game_dir: &Path,
    planned: &[(String, super::ContentVersion, super::ProjectHit)],
) -> Result<PackDownloads> {
    let mut tasks = Vec::new();
    let mut entries = Vec::new();
    for (rel, version, project) in planned {
        let file = version.primary_file().expect("checked before");
        tasks.push(DownloadTask {
            url: file.url.clone(),
            dest: safe_join(game_dir, rel)?,
            sha1: file.sha1.clone(),
            size: (file.size > 0).then_some(file.size),
        });
        if let Some((kind, name, enabled)) = classify_path(rel) {
            entries.push((
                rel.clone(),
                ContentFile {
                    kind: kind.as_str().into(),
                    file: name,
                    enabled,
                    source: Source::CurseForge.as_str().into(),
                    project_id: Some(project.id.clone()),
                    project_name: Some(project.title.clone()),
                    version_id: Some(version.id.clone()),
                    version_number: Some(version.version_number.clone()),
                    sha1: file.sha1.clone(),
                    url: Some(file.url.clone()),
                    category: None,
                },
            ));
        }
    }
    Ok((tasks, Mirrors::new(), entries))
}

fn read_zip_entry(archive: &Path, name: &str) -> Result<Vec<u8>> {
    let file = std::fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| {
        Error::InvalidInput(format!("{}: not a valid zip ({e})", archive.display()))
    })?;
    let entry = zip
        .by_name(name)
        .map_err(|_| Error::InvalidInput(format!("the modpack does not contain {name}")))?;
    let mut buf = Vec::new();
    entry
        .take(MAX_INDEX_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| Error::io(archive, e))?;
    if buf.len() as u64 > MAX_INDEX_BYTES {
        return Err(Error::InvalidInput(format!("{name} is too large")));
    }
    Ok(buf)
}

/// Files that the folder `prefix` of the zip leaves in the game, with `/`.
fn override_paths(archive: &Path, prefix: &str) -> Result<HashSet<String>> {
    let file = std::fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let zip = zip::ZipArchive::new(file)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", archive.display())))?;
    Ok(zip
        .file_names()
        .filter_map(|n| Some(n.ok()?.replace('\\', "/")))
        .filter_map(|n| Some(n.strip_prefix(prefix)?.strip_prefix('/')?.to_owned()))
        .collect())
}

/// Extracts `prefixes` (in order: later ones overwrite earlier ones) into `dest`. Returns
/// the relative paths written.
pub(crate) fn extract_overrides(
    archive: &Path,
    prefixes: &[String],
    dest: &Path,
) -> Result<Vec<String>> {
    let mut written = Vec::new();
    each_override(archive, prefixes, |rel, entry| {
        // Extra defense besides `enclosed_name`.
        let out = safe_join(dest, rel)?;
        if entry.is_dir() {
            return std::fs::create_dir_all(&out).map_err(|e| Error::io(&out, e));
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let mut f = std::fs::File::create(&out).map_err(|e| Error::io(&out, e))?;
        std::io::copy(entry, &mut f).map_err(|e| Error::io(&out, e))?;
        written.push(rel.to_owned());
        Ok(())
    })?;
    Ok(written)
}

/// The SHA-1 of what [`extract_overrides`] would write, by path.
fn override_hashes(archive: &Path, prefixes: &[String]) -> Result<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    each_override(archive, prefixes, |rel, entry| {
        safe_join(Path::new("/"), rel)?;
        if !entry.is_dir() {
            hashes.insert(
                rel.to_owned(),
                sha1_of(entry).map_err(|e| Error::io(archive, e))?,
            );
        }
        Ok(())
    })?;
    Ok(hashes)
}

/// Passes to `each` the entries of the zip under `prefixes`, one prefix after the other, with their
/// path in the game.
pub(super) fn each_override(
    archive: &Path,
    prefixes: &[String],
    mut each: impl FnMut(&str, &mut zip::read::ZipFile<'_, std::fs::File>) -> Result<()>,
) -> Result<()> {
    let file = std::fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", archive.display())))?;
    let mut total = 0u64;
    for prefix in prefixes {
        let prefix_path = Path::new(prefix.trim_matches('/'));
        for i in 0..zip.len() {
            let mut entry = zip
                .by_index(i)
                .map_err(|e| Error::InvalidInput(format!("{}: {e}", archive.display())))?;
            let Some(enclosed) = entry.enclosed_name() else {
                tracing::warn!("unsafe modpack entry ignored");
                continue;
            };
            let Ok(rel) = enclosed.strip_prefix(prefix_path) else {
                continue;
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            if !entry.is_dir() {
                total = total.saturating_add(entry.size());
            }
            if total > MAX_OVERRIDES_BYTES {
                return Err(Error::InvalidInput(
                    "the modpack overrides are too large".into(),
                ));
            }
            let rel = rel.to_string_lossy().replace('\\', "/");
            each(&rel, &mut entry)?;
        }
    }
    Ok(())
}

/// What a downloaded pack can spend in `cache/modpacks/` without being used.
const PACK_CACHE_TTL: Duration = Duration::from_secs(24 * 3600);

/// Un modpack en disco.
pub(super) struct FetchedPack {
    pub path: PathBuf,
    /// It comes from a URL (it is not a user path).
    cached: Option<CachedPack>,
    /// It was checked against a known SHA-1 (the one the API gives).
    verified: bool,
    /// Name of the URL's file (the cache one has its own extension).
    name: String,
}

/// The copy of a downloaded pack that only one install or preview uses: another one of the same
/// URL that ends first does not take it away. It is deleted when dropped.
struct CachedPack {
    own: BorraAlSoltar,
    /// Where a preview leaves it for the installation that usually follows.
    shared: PathBuf,
    /// To ask later whether the URL still serves this copy, if its server allows it.
    validators: Option<Validators>,
}

/// Where the [`Validators`] of the copy at `shared` are.
fn validators_path(shared: &Path) -> PathBuf {
    let mut path = shared.as_os_str().to_owned();
    path.push(".json");
    path.into()
}

impl FetchedPack {
    /// A URL without a known SHA-1 is downloaded without checking and a warning is given.
    fn aviso_sin_hash(&self) -> Option<Notice> {
        (self.cached.is_some() && !self.verified).then(|| notice::pack_no_hash(&self.name))
    }

    /// Leaves the cache copy for the next one that asks for the same URL.
    pub(super) async fn keep(self) {
        let Some(copy) = self.cached else { return };
        if std::fs::rename(&copy.own.0, &copy.shared).is_ok()
            && let Some(validators) = copy.validators
            && write_json(&validators_path(&copy.shared), &validators)
                .await
                .is_err()
        {
            // Without them an old copy would pass for the one that the URL serves.
            let _ = std::fs::remove_file(&copy.shared);
        }
    }
}

/// Deletes from the modpack cache what is older than `PACK_CACHE_TTL`.
async fn prune_pack_cache(dir: &Path) {
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let old = entry
            .metadata()
            .await
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > PACK_CACHE_TTL);
        if old {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

impl Content {
    fn host_allowed(&self, url: &str, exact: &[&str], suffixes: &[&str]) -> bool {
        let Ok(u) = url::Url::parse(url) else {
            return false;
        };
        let Some(host) = u.host_str().map(str::to_ascii_lowercase) else {
            return false;
        };
        if self
            .extra_hosts
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&host))
        {
            return matches!(u.scheme(), "http" | "https");
        }
        u.scheme() == "https"
            && (exact.contains(&host.as_str())
                || suffixes
                    .iter()
                    .any(|s| host == *s || host.ends_with(&format!(".{s}"))))
    }

    /// Whether a file from `source` can be downloaded from `url`: over https and from a server
    /// of that source. If not, the reason with the server, so the list can be extended if it
    /// turns out to be a legitimate one.
    pub(crate) fn check_origin(
        &self,
        source: Source,
        url: &str,
    ) -> std::result::Result<(), OriginRejected> {
        let (ok, fuente) = match source {
            Source::Modrinth => (self.host_allowed(url, MODRINTH_FILE_HOSTS, &[]), "Modrinth"),
            Source::CurseForge => (
                self.host_allowed(url, &[], CURSEFORGE_HOST_SUFFIXES),
                "CurseForge",
            ),
            // Only GitHub release assets (or the test servers).
            Source::Horizon => (
                self.host_allowed(url, &[], &[]) || super::horizon::github_release_asset(url),
                "Horizon",
            ),
        };
        if ok {
            return Ok(());
        }
        let donde = match url::Url::parse(url) {
            Ok(u) => match u.host_str() {
                Some(h) => format!("{}://{}", u.scheme(), h.to_ascii_lowercase()),
                None => format!("{}:", u.scheme()),
            },
            Err(_) => "invalid URL".into(),
        };
        Err(OriginRejected {
            source: fuente,
            host: donde,
        })
    }

    /// Brings the modpack to disk: a path is used as it is; a URL is downloaded to
    /// `<datos>/cache/modpacks/`, or taken from there if a preview left it. That copy has one name
    /// per URL and only one install gets it; the others download their own. What is older than
    /// `PACK_CACHE_TTL` in the cache is deleted. With `sha1` (the API's) what is downloaded is
    /// checked and so is the cache copy before reusing it; without it, the server is asked whether
    /// it still serves that copy, if it said how to know. A copy that does not match is discarded
    /// and downloaded again.
    pub(super) async fn fetch_pack(&self, source: &str, sha1: Option<&str>) -> Result<FetchedPack> {
        if source.starts_with("http://") || source.starts_with("https://") {
            let url = url::Url::parse(source)
                .map_err(|e| Error::InvalidInput(format!("invalid URL: {e}")))?;
            let raw = url
                .path_segments()
                .and_then(|mut s| s.next_back())
                .unwrap_or_default();
            // Only `%` means something in a path; a form also has `+`, `&` and `=`.
            let raw = raw
                .replace('+', "%2B")
                .replace('&', "%26")
                .replace('=', "%3D");
            let raw: String = url::form_urlencoded::parse(raw.as_bytes())
                .map(|(name, _)| name)
                .collect();
            let clean: String = raw
                .chars()
                .map(|c| {
                    // What Windows does not allow in a file name.
                    if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                        '_'
                    } else {
                        c
                    }
                })
                .collect();
            let name = if clean.is_empty() || clean.starts_with('.') {
                "modpack.zip".to_owned()
            } else {
                clean
            };
            let dir = self.core.paths().root().join("cache").join("modpacks");
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| Error::io(&dir, e))?;
            prune_pack_cache(&dir).await;
            let key = hex::encode(&Sha1::digest(source.as_bytes())[..8]);
            // Only the extension is internal: a pack without a name gives its file's to the instance.
            // Cut to fit in the 255 bytes a file name can have: `key` already makes it unique.
            let stem = name.rsplit_once('.').map_or(&*name, |(stem, _)| stem);
            let stem = &stem[..stem.floor_char_boundary(200)];
            let dest = dir.join(format!("{stem}.{key}"));
            let path = dest.with_extension(format!("{key}-{:08x}", fastrand::u32(..)));
            let own = BorraAlSoltar(path.clone());
            let sha1 = sha1.map(str::trim).filter(|h| !h.is_empty());
            let mut reused = std::fs::rename(&dest, &path).is_ok();
            let saved = validators_path(&dest);
            let mut validators: Option<Validators> = read_json(&saved).await.ok().flatten();
            let _ = tokio::fs::remove_file(&saved).await;
            if let Some(esperado) = sha1
                && reused
            {
                // The cache copy may not be the one the API describes.
                reused = sha1_file(&path)
                    .await
                    .is_ok_and(|h| h.eq_ignore_ascii_case(esperado));
            } else if let Some(copy) = &validators
                && reused
            {
                reused = self.core.http().still_serves(source, copy).await;
            }
            if !reused {
                validators = download_one_with(
                    self.core.http(),
                    &DownloadTask {
                        url: source.to_owned(),
                        dest: path.clone(),
                        sha1: sha1.map(str::to_owned),
                        size: None,
                    },
                    Verify::Full,
                )
                .await?;
            }
            Ok(FetchedPack {
                path,
                cached: Some(CachedPack {
                    own,
                    shared: dest,
                    validators,
                }),
                verified: sha1.is_some(),
                name,
            })
        } else {
            let path = PathBuf::from(source);
            if !tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_file()) {
                return Err(Error::InvalidInput(format!(
                    "file {} does not exist",
                    path.display()
                )));
            }
            Ok(FetchedPack {
                path,
                cached: None,
                verified: false,
                name: String::new(),
            })
        }
    }

    /// Installs a modpack (path or URL), detecting whether it is from Modrinth or CurseForge.
    pub async fn install_modpack(
        &self,
        source: &str,
        name: Option<String>,
    ) -> Result<ModpackInstall> {
        self.install_modpack_sha1(source, name, None).await
    }

    /// Like [`Self::install_modpack`], with the SHA-1 that the API gives for the file of a URL:
    /// if it does not match, it fails without creating the instance.
    pub async fn install_modpack_sha1(
        &self,
        source: &str,
        name: Option<String>,
        sha1: Option<&str>,
    ) -> Result<ModpackInstall> {
        let pack = self.fetch_pack(source, sha1).await?;
        let r = match detect_format(&pack.path).await {
            Ok(PackFormat::Modrinth) => self.install_mrpack_file(pack.path.clone(), name).await,
            Ok(PackFormat::CurseForge) => {
                let file_id = curseforge_file_id(source);
                self.install_curseforge_file(&pack.path, name, file_id)
                    .await
            }
            Err(e) => Err(e),
        };
        let aviso = pack.aviso_sin_hash();
        r.map(|mut out| {
            out.warnings.extend(aviso);
            out
        })
    }

    /// What `install_modpack` would do (instance, version, files and warnings) without creating
    /// or downloading anything except the pack itself if it is a URL.
    pub async fn preview_modpack(
        &self,
        source: &str,
        name: Option<String>,
    ) -> Result<ModpackPreview> {
        let fetched = self.fetch_pack(source, None).await?;
        let aviso = fetched.aviso_sin_hash();
        let pack = &fetched.path;
        let format = detect_format(pack).await?;
        let (name, game, mut warnings, files): (_, _, Warnings, Vec<String>) = match format {
            PackFormat::Modrinth => {
                let p = self.plan_mrpack(pack, name).await?;
                let files = p.files.iter().map(|(path, ..)| path.clone()).collect();
                (p.name, p.game, p.warnings, files)
            }
            PackFormat::CurseForge => {
                let (p, _) = self.plan_curseforge(pack, name).await?;
                let files = p.files.iter().map(|(path, ..)| path.clone()).collect();
                (p.name, p.game, p.warnings, files)
            }
        };
        self.check_new_instance(&name, &game).await?;
        warnings.extend(aviso);
        fetched.keep().await;
        Ok(ModpackPreview {
            dry_run: true,
            format,
            name,
            game,
            files_total: files.len(),
            files,
            warnings,
        })
    }

    /// What `create_instance` checks, before downloading anything. Returns the id it would get.
    async fn check_new_instance(&self, name: &str, game: &GameVersion) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::InvalidInput("the name cannot be empty".into()));
        }
        self.core.validate_game(game).await?;
        self.core.unique_instance_id(name).await
    }

    /// Skeleton common to both formats: builds the plan's instance in a hidden folder (`armar`
    /// gives the downloads and the `content.json` entries from the planned files) and places it
    /// when it is complete, so a half-made one is never listed, played or deleted. If something
    /// fails, the folder is deleted; if the app closes halfway, a later start deletes it.
    async fn run_pack_install<T>(
        &self,
        plan: PackPlan<T>,
        (format, curseforge_file): (PackFormat, Option<u64>),
        pack: &Path,
        override_prefixes: Vec<String>,
        armar: impl FnOnce(&Path, &[T]) -> Result<PackDownloads>,
    ) -> Result<ModpackInstall> {
        let PackPlan {
            name,
            pack_name,
            game,
            files: planned,
            warnings,
        } = plan;
        let planned_id = self.check_new_instance(&name, &game).await?;
        let name = name.trim();
        let base = slugify(name);
        let origin = PackRecord {
            format,
            name: pack_name,
            sha1: String::new(),
            curseforge_file,
            game: game.clone(),
            files: Vec::new(),
            extra: Default::default(),
        };
        let new = Instance::nueva(name, game);
        let staged = self.core.import_staging_dir().await?;
        let task_id = next_task_id();
        let task = TaskGuard::new(&self.core.inner.events, task_id);
        let filled = async {
            let game_dir = staged.join("game");
            tokio::fs::create_dir(&game_dir)
                .await
                .map_err(|e| Error::io(&game_dir, e))?;
            let downloads = armar(&game_dir, &planned)?;
            self.fill_pack(task_id, &staged, pack, downloads, override_prefixes, origin)
                .await
        }
        .await;
        let placed = match filled {
            Ok(counts) => {
                let core = self.core.clone();
                // In its own task: once the folder starts to move, dropping the install does not
                // leave an instance in place whose task closed as failed.
                tokio::spawn(async move {
                    let r = core.place_imported(&staged, &planned_id, &base, new).await;
                    if r.is_err() {
                        staged.discard().await;
                    }
                    task.finish(&r);
                    r
                })
                .await
                .unwrap_or_else(|e| Err(Error::InvalidInput(format!("place task: {e}"))))
                .map(|instance| (instance, counts))
            }
            Err(e) => {
                staged.discard().await;
                let r = Err(e);
                task.finish(&r);
                r
            }
        };
        let (instance, (files_downloaded, overrides_extracted)) = placed?;
        Ok(ModpackInstall {
            instance,
            files_total: planned.len(),
            files_downloaded,
            overrides_extracted,
            warnings,
        })
    }

    async fn install_mrpack_file(
        &self,
        pack: PathBuf,
        name: Option<String>,
    ) -> Result<ModpackInstall> {
        let plan = self.plan_mrpack(&pack, name).await?;
        let origin = (PackFormat::Modrinth, None);
        self.run_pack_install(plan, origin, &pack, mrpack_overrides(), mrpack_downloads)
            .await
    }

    /// Installs a CurseForge modpack (zip with `manifest.json`). It needs the API key.
    pub async fn install_curseforge_pack(
        &self,
        path: &Path,
        name: Option<String>,
    ) -> Result<ModpackInstall> {
        self.install_curseforge_file(path, name, None).await
    }

    /// `file_id`: which file of CurseForge it is, if known.
    async fn install_curseforge_file(
        &self,
        path: &Path,
        name: Option<String>,
        file_id: Option<u64>,
    ) -> Result<ModpackInstall> {
        let (plan, overrides_dir) = self.plan_curseforge(path, name).await?;
        let origin = (PackFormat::CurseForge, file_id);
        self.run_pack_install(
            plan,
            origin,
            path,
            vec![overrides_dir],
            curseforge_downloads,
        )
        .await
    }

    /// What the pack at `path` puts in an instance, for the upgrade of one that already exists.
    pub(super) async fn pack_contents(&self, path: &Path) -> Result<PackContents> {
        // Only to know the path of each file inside `game/`.
        let root = Path::new("/");
        let format = detect_format(path).await?;
        let (name, game, warnings, overrides, (tasks, mut mirrors, entries)) = match format {
            PackFormat::Modrinth => {
                let p = self.plan_mrpack(path, None).await?;
                let downloads = mrpack_downloads(root, &p.files)?;
                (p.name, p.game, p.warnings, mrpack_overrides(), downloads)
            }
            PackFormat::CurseForge => {
                let (p, dir) = self.plan_curseforge(path, None).await?;
                let downloads = curseforge_downloads(root, &p.files)?;
                (p.name, p.game, p.warnings, vec![dir], downloads)
            }
        };
        let mut entries: HashMap<String, ContentFile> = entries.into_iter().collect();
        let mut files: Vec<PackContent> = Vec::with_capacity(tasks.len());
        for task in tasks {
            let rel = task.dest.strip_prefix(root).unwrap_or(&task.dest);
            let path = rel.to_string_lossy().replace('\\', "/");
            let sha1 = match task.sha1 {
                Some(h) => Some(checked_sha1(&h).ok_or_else(|| {
                    Error::InvalidInput(format!("{path}: the modpack has an invalid SHA-1"))
                })?),
                None => None,
            };
            let mut urls = vec![task.url];
            urls.extend(mirrors.remove(&task.dest).unwrap_or_default());
            files.push(PackContent {
                entry: entries.remove(&path),
                path,
                sha1,
                urls,
                size: task.size,
            });
        }
        let pack = path.to_owned();
        let prefixes = overrides.clone();
        let inside = blocking(move || override_hashes(&pack, &prefixes)).await?;
        files.retain(|f| !inside.contains_key(&f.path));
        files.extend(inside.into_iter().map(|(path, sha1)| PackContent {
            path,
            sha1: Some(sha1),
            urls: Vec::new(),
            size: None,
            entry: None,
        }));
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(PackContents {
            format,
            name,
            sha1: sha1_file(path).await?,
            game,
            files,
            overrides,
            warnings,
        })
    }

    /// Reads and validates a `.mrpack` without creating anything. The files keep only their
    /// allowed addresses, at least one.
    async fn plan_mrpack(
        &self,
        pack: &Path,
        name: Option<String>,
    ) -> Result<PackPlan<(String, MrFile)>> {
        let raw = {
            let pack = pack.to_path_buf();
            blocking(move || read_zip_entry(&pack, "modrinth.index.json")).await?
        };
        let index: MrIndex =
            serde_json::from_slice(&raw).map_err(|e| Error::json("modrinth.index.json", e))?;
        if index.format_version != 1 {
            return Err(Error::InvalidInput(format!(
                "formatVersion {} not supported (only 1)",
                index.format_version
            )));
        }
        if index.game != "minecraft" {
            return Err(Error::InvalidInput(format!(
                "the modpack is for '{}', not for Minecraft",
                index.game
            )));
        }
        let game = mrpack_game(&index.dependencies)?;

        // Everything is validated before creating anything.
        let mut warnings = Warnings::default();
        let mut planned: Vec<(String, MrFile)> = Vec::new();
        for mut f in index_files(index.files)? {
            if !f.hashes.contains_key("sha1") {
                return Err(Error::InvalidInput(format!(
                    "{}: the modpack has no SHA-1",
                    f.path
                )));
            }
            f.downloads
                .retain(|u| self.host_allowed(u, MRPACK_HOSTS, &[]));
            if f.downloads.is_empty() {
                warnings.push(notice::pack_file_no_allowed_url(&f.path));
                continue;
            }
            planned.push((f.path.clone(), f));
        }

        let pack_name = pack_name(index.name, pack);
        Ok(PackPlan {
            name: name.map_or_else(|| pack_name.clone(), |n| one_line_name(&n)),
            pack_name,
            game,
            files: planned,
            warnings,
        })
    }

    /// Reads and resolves a CurseForge modpack without creating anything. It also returns the
    /// overrides folder.
    async fn plan_curseforge(
        &self,
        path: &Path,
        name: Option<String>,
    ) -> Result<(
        PackPlan<(String, super::ContentVersion, super::ProjectHit)>,
        String,
    )> {
        let pack = path.to_path_buf();
        let raw = {
            let pack = pack.clone();
            blocking(move || read_zip_entry(&pack, "manifest.json")).await?
        };
        let manifest: CfManifest =
            serde_json::from_slice(&raw).map_err(|e| Error::json("manifest.json", e))?;
        let game = curseforge_game(&manifest.minecraft);
        let overrides_dir = manifest
            .overrides
            .clone()
            .unwrap_or_else(|| "overrides".into());
        single_segment(&overrides_dir).map_err(|_| {
            Error::InvalidPath(format!("invalid overrides folder: {overrides_dir:?}"))
        })?;

        // Resolve files and projects before creating the instance.
        let mut warnings = Warnings::default();
        let mut planned: Vec<(String, super::ContentVersion, super::ProjectHit)> = Vec::new();
        // An optional file that is also in the overrides keeps its name, so that the copy of the
        // pack replaces it instead of being next to a turned off one.
        let in_overrides = if manifest.files.iter().any(|f| !f.required) {
            let (pack, dir) = (pack.clone(), overrides_dir.clone());
            blocking(move || override_paths(&pack, &dir)).await?
        } else {
            HashSet::new()
        };
        if !manifest.files.is_empty() {
            if !self.core.has_curseforge_key().await? {
                return Err(Error::CurseForgeKeyMissing);
            }
            let ids: Vec<u64> = manifest.files.iter().map(|f| f.file_id).collect();
            let versions: HashMap<String, super::ContentVersion> = self
                .curseforge
                .files_bulk(&ids)
                .await?
                .into_iter()
                .map(|v| (v.id.clone(), v))
                .collect();
            let mut mod_ids: Vec<String> = manifest
                .files
                .iter()
                .map(|f| f.project_id.to_string())
                .collect();
            mod_ids.sort();
            mod_ids.dedup();
            let projects: HashMap<String, super::ProjectHit> = self
                .curseforge
                .projects(&mod_ids)
                .await?
                .into_iter()
                .map(|p| (p.id.clone(), p))
                .collect();
            for f in &manifest.files {
                let Some(version) = versions.get(&f.file_id.to_string()) else {
                    let gone = notice::pack_file_gone(f.file_id, f.project_id);
                    if f.required {
                        return Err(Error::InvalidInput(gone.message));
                    }
                    warnings.push(gone);
                    continue;
                };
                let project = projects
                    .get(&f.project_id.to_string())
                    .cloned()
                    .unwrap_or_else(|| super::ProjectHit {
                        source: Source::CurseForge,
                        id: f.project_id.to_string(),
                        slug: String::new(),
                        kind: Some(ContentKind::Mod),
                        title: version.name.clone(),
                        description: String::new(),
                        author: None,
                        icon_url: None,
                        downloads: 0,
                        follows: 0,
                        categories: Vec::new(),
                        date_modified: None,
                        datapack: false,
                    });
                let Some(file) = version.primary_file() else {
                    warnings.push(notice::pack_file_missing(&project.title));
                    continue;
                };
                if single_segment(&file.filename).is_err() {
                    return Err(Error::InvalidPath(format!(
                        "invalid file name: {:?}",
                        file.filename
                    )));
                }
                let Some((kind, folder)) = project.kind.and_then(|k| Some((k, k.folder()?))) else {
                    warnings.push(notice::pack_kind_no_folder(&project.title));
                    continue;
                };
                if let Err(o) = self.check_origin(Source::CurseForge, &file.url) {
                    warnings.push(notice::pack_file_origin_rejected(
                        &file.filename,
                        o.source,
                        o.host,
                    ));
                    continue;
                }
                if file.fallback_url {
                    warnings.push(notice::pack_file_fallback_url(&file.filename));
                }
                if file.sha1.is_none() {
                    warnings.push(notice::pack_file_no_hash(&file.filename));
                }
                let mut rel = format!("{folder}/{}", file.filename);
                // The author had it turned off. Only what the list shows: anything else could not
                // be turned on again from Shard.
                if !f.required
                    && matches!(
                        classify(kind, &file.filename, false, false),
                        Some((_, true))
                    )
                    && !in_overrides.contains(&rel)
                {
                    rel.push_str(DISABLED_SUFFIX);
                }
                planned.push((rel, version.clone(), project));
            }
            // The same file twice in the manifest, once as required: that one counts.
            let paths: HashSet<String> = planned.iter().map(|(rel, ..)| rel.clone()).collect();
            planned.retain(|(rel, ..)| {
                rel.strip_suffix(DISABLED_SUFFIX)
                    .is_none_or(|on| !paths.contains(on))
            });
        }

        let pack_name = pack_name(manifest.name, path);
        Ok((
            PackPlan {
                name: name.map_or_else(|| pack_name.clone(), |n| one_line_name(&n)),
                pack_name,
                game,
                files: planned,
                warnings,
            },
            overrides_dir,
        ))
    }

    /// Downloads, extracts the overrides and writes `content.json` in `staged`. Returns the
    /// files downloaded and the overrides extracted.
    async fn fill_pack(
        &self,
        task_id: u64,
        staged: &Path,
        pack: &Path,
        (tasks, mirrors, entries): PackDownloads,
        override_prefixes: Vec<String>,
        mut origin: PackRecord,
    ) -> Result<(usize, usize)> {
        let events = self.core.inner.events.clone();
        let concurrency = self.core.settings().await.max_concurrent_downloads;
        let downloaded = download_all_with(
            self.core.http(),
            tasks,
            mirrors,
            concurrency,
            // Popular packs declare a wrong size with the right hash.
            Verify::Hash,
            move |done, total| {
                events.emit(Event::Progress {
                    task_id,
                    owner: None,
                    stage: "modpack".into(),
                    done,
                    total,
                    unit: ProgressUnit::Files,
                });
            },
        )
        .await?;

        let written = {
            let pack = pack.to_path_buf();
            let game_dir = staged.join("game");
            blocking(move || extract_overrides(&pack, &override_prefixes, &game_dir)).await?
        };
        let overwritten: HashSet<&str> = written.iter().map(String::as_str).collect();
        // An override that overwrites a downloaded file invalidates its provenance.
        let entries: Vec<(String, ContentFile)> = entries
            .into_iter()
            .filter(|(path, _)| !overwritten.contains(path.as_str()))
            .collect();
        let projects = entries
            .iter()
            .filter_map(|(path, e)| Some((path.clone(), (e.source.clone(), e.project_id.clone()?))))
            .collect();
        let files = entries.into_iter().map(|(_, e)| e).collect();
        let index = ContentIndex { schema: 1, files };
        save_index(&staged.join("content.json"), &index).await?;
        // What the pack left, to update it later without taking anything from the person.
        origin.sha1 = sha1_file(pack).await?;
        origin.files = {
            let game_dir = staged.join("game");
            blocking(move || files_in(&game_dir, &projects)).await?
        };
        write_json(&staged.join(RECORD_FILE), &UpgradeRecord::new(Some(origin))).await?;
        // Its `instance.json` says that the instance is complete: after a power cut too.
        let game_dir = staged.join("game");
        blocking(move || sync_tree(&game_dir)).await?;
        Ok((downloaded, written.len()))
    }
}

/// `fuzz_json_red`: a `modrinth.index.json`. What `plan_mrpack` does with it without
/// network: the Minecraft version and the loader, and for each file the path (which
/// `safe_join` keeps inside the instance) and its `content.json` entry.
#[cfg(any(test, fuzzing))]
pub(crate) fn mrpack_para_fuzz(bytes: &[u8]) {
    use crate::json_red::{acotado, leer, unida_en_base};

    let Some(index) = leer::<MrIndex>(bytes, "modrinth.index.json") else {
        return;
    };
    let _ = index.name.as_deref();
    match mrpack_game(&index.dependencies) {
        Ok(g) => {
            assert_eq!(Some(&g.mc), index.dependencies.get("minecraft"));
            crate::loader::check_game(&g).ok();
        }
        Err(e) => acotado(&e.to_string(), bytes, "mrpack"),
    }
    let Ok(files) = index_files(index.files) else {
        return;
    };
    let mut places = HashSet::new();
    for f in &files {
        assert!(safe_join(Path::new("/"), &f.path).is_ok(), "{:?}", f.path);
        assert!(
            !f.path.contains('\\') && f.path.split('/').all(|s| !matches!(s, "" | "." | "..")),
            "{:?}",
            f.path
        );
        assert!(places.insert(&f.path), "{:?} is there twice", f.path);
        unida_en_base(Path::new("/"), &f.path);
        comprobar_entrada(&f.path);
        for u in &f.downloads {
            let _ = modrinth_ids(u);
        }
        let _ = (
            f.hashes.len(),
            f.file_size,
            f.env.as_ref().map(|e| e.client.as_deref()),
        );
    }
}

/// `fuzz_json_red`: a CurseForge `manifest.json`. The loader comes from the first primary
/// one, the overrides folder is only valid if it is a name and the ids are numbers.
#[cfg(any(test, fuzzing))]
pub(crate) fn curseforge_para_fuzz(bytes: &[u8]) {
    use crate::json_red::leer;

    let Some(m) = leer::<CfManifest>(bytes, "manifest.json") else {
        return;
    };
    for l in &m.minecraft.mod_loaders {
        if let Some((_, version)) = parse_cf_loader(&l.id) {
            assert!(l.id.ends_with(&version), "made-up loader version");
        }
        let _ = l.primary;
    }
    if let Some(o) = &m.overrides
        && single_segment(o).is_ok()
    {
        assert!(
            !o.is_empty() && !o.contains(['/', '\\']),
            "overrides aceptado: {o:?}"
        );
    }
    for f in &m.files {
        let _ = (f.project_id, f.file_id, f.required);
    }
}

/// What is recorded in `content.json` for a modpack file: a type, a name without folders
/// (except `mundo/nombre` in datapacks) and never empty.
#[cfg(any(test, fuzzing))]
fn comprobar_entrada(path: &str) {
    if safe_join(Path::new("/"), path).is_err() {
        return;
    }
    if let Some((kind, file, _)) = classify_path(path) {
        assert!(!file.is_empty(), "{path:?} da una entrada sin nombre");
        let esperado = if kind == ContentKind::Datapack { 2 } else { 1 };
        assert_eq!(file.split('/').count(), esperado, "{path:?} -> {file:?}");
        assert!(
            file.split('/')
                .all(|s| !s.is_empty() && s != ".." && s != ".")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        #![proptest_config(crate::proptest_util::config(512))]

        /// Whatever the separators, what is accepted stays inside the folder, is written in one way
        /// only and is the same file that `safe_join` gives.
        #[test]
        fn a_path_of_the_index_stays_inside(path in crate::proptest_util::tricky_path()) {
            if let Ok(clean) = index_path(&path) {
                assert!(!clean.contains('\\'), "{path:?} -> {clean:?}");
                assert!(clean.split('/').all(|s| !matches!(s, "" | "." | "..")), "{path:?} -> {clean:?}");
                assert_eq!(index_path(&clean).unwrap(), clean);
                let base = Path::new("/base");
                let joined = safe_join(base, &clean).unwrap();
                assert!(joined.starts_with(base) && joined != base);
                assert_eq!(joined, safe_join(base, &path.replace('\\', "/")).unwrap());
            }
        }
    }

    #[test]
    fn ids_de_modrinth_desde_la_url_del_cdn() {
        assert_eq!(
            modrinth_ids("https://cdn.modrinth.com/data/AANobbMI/versions/ABCD1234/sodium.jar"),
            Some(("AANobbMI".into(), Some("ABCD1234".into())))
        );
        assert_eq!(modrinth_ids("https://github.com/x/y/z.jar"), None);
        assert_eq!(modrinth_ids("https://cdn.modrinth.com/otra/ruta.jar"), None);
        assert_eq!(modrinth_ids("no es una url"), None);
    }

    /// The first one is of version `kKonWfiD`: its number, saved as an id, is a version that does
    /// not exist.
    #[test]
    fn a_version_number_in_the_cdn_url_is_not_a_version_id() {
        for (url, project) in [
            (
                "https://cdn.modrinth.com/data/1KVo5zza/versions/1.12.3/Fabulously%20Optimized-1.12.3.mrpack",
                "1KVo5zza",
            ),
            (
                "https://cdn.modrinth.com/data/P7dR8mSH/versions/0.42.0%2B1.16/fabric-api-0.42.0%2B1.16.jar",
                "P7dR8mSH",
            ),
        ] {
            assert_eq!(modrinth_ids(url), Some((project.into(), None)), "{url}");
        }
    }

    #[test]
    fn clasifica_rutas_del_juego() {
        use ContentKind::*;
        assert_eq!(
            classify_path("mods/a.jar"),
            Some((Mod, "a.jar".into(), true))
        );
        assert_eq!(
            classify_path("mods/a.jar.disabled"),
            Some((Mod, "a.jar".into(), false))
        );
        assert_eq!(
            classify_path("shaderpacks/s.zip"),
            Some((Shader, "s.zip".into(), true))
        );
        assert_eq!(
            classify_path("saves/Mundo/datapacks/d.zip"),
            Some((Datapack, "Mundo/d.zip".into(), true))
        );
        assert_eq!(classify_path("config/a.toml"), None);
        assert_eq!(classify_path("mods/sub/a.jar"), None);
        // Without a name (or without a world) there is no `content.json` entry.
        for mala in [
            "mods/",
            "mods/.",
            "mods/.disabled",
            "saves//datapacks/d.zip",
            "saves/w/datapacks/",
            "saves/w/datapacks/.disabled",
        ] {
            assert_eq!(classify_path(mala), None, "{mala:?}");
        }
    }

    #[test]
    fn rutas_que_nombran_una_carpeta() {
        for ok in ["mods/a.jar", "config/a.toml", "a", "mods/a.jar.disabled"] {
            assert!(nombra_un_archivo(ok), "{ok:?}");
        }
        for mala in ["", "mods/", "mods/.", ".", "./", "saves/w/", "mods//"] {
            assert!(!nombra_un_archivo(mala), "{mala:?}");
        }
    }

    #[test]
    fn loader_del_mrpack() {
        let deps = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<HashMap<_, _>>()
        };
        let g = mrpack_game(&deps(&[("minecraft", "1.20.1"), ("neoforge", "21.1.1")])).unwrap();
        assert_eq!(
            (g.loader, g.loader_version.as_deref()),
            (LoaderKind::NeoForge, Some("21.1.1"))
        );
        let g = mrpack_game(&deps(&[("minecraft", "1.20.1"), ("quilt-loader", "0.26")])).unwrap();
        assert_eq!(g.loader, LoaderKind::Quilt);
        let g = mrpack_game(&deps(&[("minecraft", "1.8.9")])).unwrap();
        assert_eq!(g.loader, LoaderKind::Vanilla);
        // Forge and NeoForge 1.20.1 are published as `<mc>-<loader>`, and some packs copy it whole.
        for key in ["forge", "neoforge"] {
            let g =
                mrpack_game(&deps(&[("minecraft", "1.20.1"), (key, "1.20.1-47.1.106")])).unwrap();
            assert_eq!(g.loader_version.as_deref(), Some("47.1.106"), "{key}");
        }
        assert!(mrpack_game(&deps(&[("fabric-loader", "1")])).is_err());
        assert!(
            mrpack_game(&deps(&[
                ("minecraft", "1"),
                ("forge", "1"),
                ("neoforge", "1")
            ]))
            .is_err()
        );
    }

    #[test]
    fn loader_del_manifest_de_curseforge() {
        assert_eq!(
            parse_cf_loader("forge-47.2.0"),
            Some((LoaderKind::Forge, "47.2.0".into()))
        );
        // How CurseForge writes NeoForge 1.20.1.
        let g = curseforge_game(&CfMinecraft {
            version: "1.20.1".into(),
            mod_loaders: vec![CfLoader {
                id: "neoforge-1.20.1-47.1.106".into(),
                primary: true,
            }],
        });
        assert_eq!(
            (g.loader, g.loader_version.as_deref()),
            (LoaderKind::NeoForge, Some("47.1.106"))
        );
        assert_eq!(
            parse_cf_loader("fabric-0.15.11"),
            Some((LoaderKind::Fabric, "0.15.11".into()))
        );
        assert_eq!(parse_cf_loader("raro-1"), None);
    }
}

#[cfg(test)]
mod props {
    use std::io::Write;

    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, json_object_with, tricky_path, weird_string};

    /// Everything under `dir` (without following links).
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            out.push(p.clone());
            if e.file_type().unwrap().is_dir() {
                walk(&p, out);
            }
        }
    }

    proptest! {
        #![proptest_config(config(256))]

        #[test]
        fn rutas_y_loaders_cualquiera(s in prop_oneof![weird_string(), tricky_path()]) {
            let _ = classify_path(&s);
            let _ = parse_cf_loader(&s);
            let _ = modrinth_ids(&s);
            let _ = modrinth_ids(&format!("https://cdn.modrinth.com/data/{s}"));
        }

        #[test]
        fn indices_con_valores_raros(
            index in json_object_with(&["formatVersion", "game", "name", "files", "dependencies"]),
            manifest in json_object_with(&["minecraft", "name", "files", "overrides"]),
            deps in prop::collection::hash_map(
                prop::sample::select(&["minecraft", "fabric-loader", "quilt-loader", "forge", "neoforge", "otro"][..])
                    .prop_map(str::to_owned),
                weird_string(),
                0..4,
            ),
        ) {
            let _ = serde_json::from_value::<MrIndex>(index);
            let _ = serde_json::from_value::<CfManifest>(manifest);
            if let Ok(g) = mrpack_game(&deps) {
                prop_assert_eq!(Some(&g.mc), deps.get("minecraft"));
            }
        }
    }

    proptest! {
        #![proptest_config(config(64))]

        /// Zip-slip: no overrides entry is written outside the game, with any entry name and any
        /// prefix.
        #[test]
        fn overrides_no_salen_del_destino(
            names in prop::collection::btree_set(
                prop_oneof![
                    3 => tricky_path().prop_map(|p| format!("overrides/{p}")),
                    1 => tricky_path(),
                ],
                1..8,
            ),
            dirs in prop::collection::vec(any::<bool>(), 8),
            prefix in prop_oneof![3 => Just("overrides".to_owned()), 1 => tricky_path()],
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let pack = tmp.path().join("pack.zip");
            {
                let mut zip = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
                let opts = zip::write::SimpleFileOptions::default();
                for (name, dir) in names.iter().zip(&dirs) {
                    if *dir {
                        let _ = zip.add_directory(name.as_str(), opts);
                    } else if zip.start_file(name.as_str(), opts).is_ok() {
                        zip.write_all(b"x").unwrap();
                    }
                }
                zip.finish().unwrap();
            }
            let dest = tmp.path().join("inst").join("game");
            std::fs::create_dir_all(&dest).unwrap();
            if let Ok(written) = extract_overrides(&pack, &[prefix], &dest) {
                for rel in &written {
                    prop_assert!(safe_join(&dest, rel).is_ok(), "{rel:?}");
                }
            }
            let mut all = Vec::new();
            walk(tmp.path(), &mut all);
            for p in all {
                prop_assert!(
                    p == pack || p == dest || p.starts_with(&dest) || dest.starts_with(&p),
                    "fuera del destino: {}",
                    p.display()
                );
            }
        }
    }
}
