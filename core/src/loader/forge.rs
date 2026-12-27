//! Forge and NeoForge: the official installer is downloaded and run with
//! `--installClient` on the data directory (D6). The ones that do not have that option
//! are installed by `forge_client`. Very old installers (with `versionInfo` in
//! `install_profile.json`) do not need Java: the profile and the universal jar are
//! placed by hand.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::LoaderVersion;
use super::forge_client::ClientInstall;
use crate::download::{DownloadTask, Verify, download_one, is_valid, maven_sha1, sha1_file};
use crate::file_lock::{stdin_with, take_turn};
use crate::fsutil::{blocking, write_atomic};
use crate::instance::LoaderKind;
use crate::launch::hide_console;
use crate::launcher::Core;
use crate::meta::library::Coordinate;
use crate::meta::rules::{Features, Platform};
use crate::net::check_status;
use crate::paths::{safe_join, single_segment};
use crate::{Error, Result};

const LIST_TTL: Duration = Duration::from_secs(30 * 60);
/// Only for an installer that hangs: it downloads its libraries on its own, and with a slow connection
/// they take long.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(60 * 60);

const FORGE_MAVEN: &str = "https://maven.minecraftforge.net";
const FORGE_PROMOTIONS: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases";

/// The most that is read from an installer JSON (the real ones take KiB).
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// And from the universal jar of the old installers (a few MiB).
const MAX_UNIVERSAL_BYTES: u64 = 256 * 1024 * 1024;

/// Minimal `launcher_profiles.json` that the installers require.
const PROFILES_STUB: &str = r#"{"profiles":{},"selectedProfile":null,"clientToken":"","authenticationDatabase":{},"launcherVersion":{"name":"shard","format":21},"settings":{},"version":3}"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Forge,
    NeoForge,
}

impl From<LoaderKind> for Flavor {
    fn from(kind: LoaderKind) -> Self {
        match kind {
            LoaderKind::NeoForge => Flavor::NeoForge,
            _ => Flavor::Forge,
        }
    }
}

impl Flavor {
    fn name(self) -> &'static str {
        match self {
            Flavor::Forge => "Forge",
            Flavor::NeoForge => "NeoForge",
        }
    }
}

fn forge_maven() -> &'static str {
    #[cfg(test)]
    if let Some(url) = MAVEN_DE_PRUEBA.with(std::cell::Cell::get) {
        return url;
    }
    FORGE_MAVEN
}

#[cfg(test)]
thread_local! {
    static MAVEN_DE_PRUEBA: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// For tests: the Forge Maven of this thread becomes `url` (a local server).
#[cfg(test)]
pub(super) fn maven_de_prueba(url: &str) {
    MAVEN_DE_PRUEBA.with(|m| m.set(Some(Box::leak(url.to_owned().into_boxed_str()))));
}

/// Where a loader lives for a specific Minecraft version.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    flavor: Flavor,
    mc: String,
    maven: &'static str,
    /// Group path with `/`.
    group: &'static str,
    artifact: &'static str,
    /// The artifact version is `<mc>-<loader>` (Forge and NeoForge 1.20.1) or just `<loader>`.
    mc_prefixed: bool,
}

impl Source {
    fn new(flavor: Flavor, mc: &str) -> Result<Self> {
        let mc = single_segment(mc)?.to_owned();
        Ok(match flavor {
            Flavor::Forge => Self {
                flavor,
                mc,
                maven: forge_maven(),
                group: "net/minecraftforge",
                artifact: "forge",
                mc_prefixed: true,
            },
            // NeoForge 1.20.1 was still a fork of Forge with its own artifact.
            Flavor::NeoForge if mc == "1.20.1" => Self {
                flavor,
                mc,
                maven: NEOFORGE_MAVEN,
                group: "net/neoforged",
                artifact: "forge",
                mc_prefixed: true,
            },
            Flavor::NeoForge => Self {
                flavor,
                mc,
                maven: NEOFORGE_MAVEN,
                group: "net/neoforged",
                artifact: "neoforge",
                mc_prefixed: false,
            },
        })
    }

    fn metadata_url(&self) -> String {
        format!(
            "{}/{}/{}/maven-metadata.xml",
            self.maven, self.group, self.artifact
        )
    }

    /// Maven artifact version for a loader version.
    fn full_version(&self, loader: &str) -> String {
        if self.mc_prefixed {
            format!("{}-{loader}", self.mc)
        } else {
            loader.to_owned()
        }
    }

    fn installer_name(&self, full: &str) -> String {
        format!("{}-{full}-installer.jar", self.artifact)
    }

    fn installer_url(&self, full: &str) -> String {
        format!(
            "{}/{}/{}/{full}/{}",
            self.maven,
            self.group,
            self.artifact,
            self.installer_name(full)
        )
    }
}

// ---------------------------------------------------------------------------
// Listado de versiones
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Promos {
    recommended: Option<String>,
    latest: Option<String>,
}

#[derive(Deserialize)]
struct PromotionsFile {
    #[serde(default)]
    promos: HashMap<String, String>,
}

fn promos_for(file: &PromotionsFile, mc: &str) -> Promos {
    Promos {
        recommended: file.promos.get(&format!("{mc}-recommended")).cloned(),
        latest: file.promos.get(&format!("{mc}-latest")).cloned(),
    }
}

/// Numeric part of a Forge/NeoForge version, without suffixes (`-1.7.10`, `-beta`).
fn core_of(version: &str) -> &str {
    version.split(['-', '+']).next().unwrap_or(version)
}

/// All the `<version>` entries of a `maven-metadata.xml` (without duplicates, in file order).
fn parse_maven_versions(xml: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"<version>\s*([^<\s]+)\s*</version>").expect("regex"));
    let mut seen = std::collections::HashSet::new();
    re.captures_iter(xml)
        .map(|c| c[1].to_owned())
        .filter(|v| seen.insert(v.clone()))
        .collect()
}

/// Sort key (higher = newer): core numbers and, when equal, the one without a suffix wins.
fn sort_key(version: &str) -> (Vec<u64>, Reverse<usize>) {
    let core = core_of(version);
    let nums = core
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect();
    (nums, Reverse(version.len() - core.len()))
}

/// Prefix of the NeoForge versions for a Minecraft version.
///
/// - `1.X.Y` → `X.Y.` (`1.21` → `21.0.`, `1.21.1` → `21.1.`).
/// - Year-based versions (`26.2`, `26.2.1`) → `26.2.0.` and `26.2.1.`: the scheme is
///   `<mc>.<build>`, with a patch of `0` if Minecraft does not have one.
///
/// `None` for snapshots, pre-releases and anything that does not fit.
pub(crate) fn neoforge_prefix(mc: &str) -> Option<String> {
    static LEGACY: OnceLock<Regex> = OnceLock::new();
    static YEAR: OnceLock<Regex> = OnceLock::new();
    let legacy = LEGACY.get_or_init(|| Regex::new(r"^1\.(\d+)(?:\.(\d+))?$").expect("regex"));
    let year = YEAR.get_or_init(|| Regex::new(r"^(\d+)\.(\d+)(?:\.(\d+))?$").expect("regex"));
    if let Some(c) = legacy.captures(mc) {
        let minor = c.get(2).map_or("0", |m| m.as_str());
        return Some(format!("{}.{minor}.", &c[1]));
    }
    let c = year.captures(mc)?;
    if &c[1] == "1" {
        return None;
    }
    let patch = c.get(3).map_or("0", |m| m.as_str());
    Some(format!("{}.{}.{patch}.", &c[1], &c[2]))
}

/// Loader versions for `src.mc` from those in the `maven-metadata.xml`, newest
/// first. Returns only the loader's own part.
fn filter_versions(src: &Source, all: &[String]) -> Vec<String> {
    let mut out: Vec<String> = if src.mc_prefixed {
        let prefix = format!("{}-", src.mc);
        all.iter()
            .filter_map(|v| v.strip_prefix(&prefix))
            // Before 7.8 (Minecraft 1.5.2) no Forge has an installer, and these do not either.
            .filter(|v| sort_key(v).0 >= vec![7, 8])
            .filter(|v| !["8.9.0.749", "8.9.0.751", "9.11.1.960"].contains(v))
            .map(str::to_owned)
            .collect()
    } else {
        let Some(prefix) = neoforge_prefix(&src.mc) else {
            return Vec::new();
        };
        all.iter()
            // `+snapshot-N`/`+pre-N`: builds for Minecraft snapshots.
            .filter(|v| v.starts_with(&prefix) && !v.contains('+'))
            .cloned()
            .collect()
    };
    out.sort_by_key(|v| Reverse(sort_key(v)));
    out
}

/// The versions of `src.mc` in a `maven-metadata.xml`, or `None` if it lists none. An empty list
/// is that there are builds, but none can be installed.
fn known_versions(src: &Source, xml: &str) -> Option<Vec<String>> {
    let all = parse_maven_versions(xml);
    let list = filter_versions(src, &all);
    let prefix = format!("{}-", src.mc);
    (!list.is_empty() || all.iter().any(|v| v.starts_with(&prefix))).then_some(list)
}

fn is_stable(flavor: Flavor, version: &str, promos: &Promos) -> bool {
    match flavor {
        Flavor::NeoForge => !version.contains(['-', '+']),
        Flavor::Forge => {
            let core = core_of(version);
            promos.recommended.as_deref() == Some(core) || promos.latest.as_deref() == Some(core)
        }
    }
}

/// List (newest first) and promotions of the loader, which can fail on their own (another server).
/// Error if there is no version at all.
async fn load(core: &Core, src: &Source) -> Result<(Vec<String>, Result<Promos>)> {
    if src.flavor == Flavor::NeoForge && !src.mc_prefixed && neoforge_prefix(&src.mc).is_none() {
        return Err(Error::VersionNotFound(format!(
            "{} with NeoForge (builds exist only for released versions)",
            src.mc
        )));
    }
    let xml = fetch_text_cached(core, &src.metadata_url()).await?;
    let list = filter_versions(src, &parse_maven_versions(&xml));
    if list.is_empty() {
        return Err(Error::VersionNotFound(format!(
            "{} with {}",
            src.mc,
            src.flavor.name()
        )));
    }
    let promos = if src.flavor == Flavor::Forge {
        core.http()
            .get_json_cached::<PromotionsFile>(FORGE_PROMOTIONS, LIST_TTL)
            .await
            .map(|file| promos_for(&file, &src.mc))
    } else {
        Ok(Promos::default())
    };
    Ok((list, promos))
}

pub async fn versions(core: &Core, flavor: Flavor, mc: &str) -> Result<Vec<LoaderVersion>> {
    let src = Source::new(flavor, mc)?;
    let (list, promos) = load(core, &src).await?;
    let promos = promos.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "no Forge promotions; none is marked stable");
        Promos::default()
    });
    Ok(list
        .into_iter()
        .map(|version| LoaderVersion {
            stable: is_stable(flavor, &version, &promos),
            version,
        })
        .collect())
}

/// Forge: the recommended one, otherwise the latest promoted, otherwise the newest.
/// NeoForge: the newest that is not a beta.
///
/// With an error next to it, the promotions did not arrive and the version is only a guess (the
/// newest).
pub async fn latest_stable(
    core: &Core,
    flavor: Flavor,
    mc: &str,
) -> Result<(String, Option<Error>)> {
    let src = Source::new(flavor, mc)?;
    let (list, promos) = load(core, &src).await?;
    let (promos, unknown) = match promos {
        Ok(promos) => (promos, None),
        Err(e) => (Promos::default(), Some(e)),
    };
    Ok((pick_default(flavor, &list, &promos), unknown))
}

fn pick_default(flavor: Flavor, list: &[String], promos: &Promos) -> String {
    let by_core = |core: &Option<String>| {
        core.as_deref()
            .and_then(|c| list.iter().find(|v| core_of(v) == c))
    };
    let chosen = match flavor {
        Flavor::Forge => by_core(&promos.recommended).or_else(|| by_core(&promos.latest)),
        Flavor::NeoForge => None,
    };
    chosen
        .or_else(|| list.iter().find(|v| is_stable(flavor, v, promos)))
        .or(list.first())
        .expect("the list is not empty")
        .clone()
}

/// Whether `published`, a version of the Forge Maven without its Minecraft, is the build
/// `asked`. Until 1.10 many end in the branch (`10.13.4.1614-1.7.10`, `10.12.2.1161-mc172`), and
/// packs and other launchers write only the number.
pub(crate) fn same_build(published: &str, asked: &str) -> bool {
    published
        .strip_prefix(asked)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// Name with which Maven publishes the build `asked` (see `same_build`). It looks at the cached
/// list, however old it is (a published name does not change), and only asks the network if it is
/// not there. Without a list, or if nothing matches, `asked` as it is.
async fn published_name(core: &Core, src: &Source, asked: &str) -> String {
    if src.flavor != Flavor::Forge {
        return asked.to_owned();
    }
    let find = |list: Vec<String>| {
        let exact = list.iter().find(|v| *v == asked);
        exact
            .or_else(|| list.iter().find(|v| same_build(v, asked)))
            .cloned()
    };
    let cached = tokio::fs::read_to_string(xml_cache_path(core, &src.metadata_url())).await;
    let known = cached
        .ok()
        .and_then(|xml| find(filter_versions(src, &parse_maven_versions(&xml))));
    let known = match known {
        Some(name) => Some(name),
        None => refreshed_versions(core, src.flavor, &src.mc)
            .await
            .and_then(find),
    };
    known.unwrap_or_else(|| asked.to_owned())
}

/// Where the `maven-metadata.xml` of `url` is cached.
fn xml_cache_path(core: &Core, url: &str) -> PathBuf {
    let hash = hex::encode(Sha256::digest(url.as_bytes()));
    core.paths()
        .http_cache_dir()
        .join(format!("{}.xml", &hash[..32]))
}

/// Whether the cached copy of `path` can be used without requesting anything: it is
/// recent or there is no network.
async fn cache_vale(core: &Core, path: &Path) -> bool {
    let fresh = tokio::fs::metadata(path)
        .await
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < LIST_TTL);
    fresh || core.http().is_offline()
}

/// Loader versions for `mc` according to the cached copy, without touching the
/// network. `None` if there is no usable copy (it does not exist, it is old and
/// there is a network) or it lists none for that `mc`: the caller
/// (`Core::validate_game`) rejects nothing when it has no data.
pub(crate) async fn cached_versions(core: &Core, flavor: Flavor, mc: &str) -> Option<Vec<String>> {
    let src = Source::new(flavor, mc).ok()?;
    let path = xml_cache_path(core, &src.metadata_url());
    let xml = tokio::fs::read_to_string(&path).await.ok()?;
    if !cache_vale(core, &path).await {
        return None;
    }
    known_versions(&src, &xml)
}

/// For tests: leaves in the cache a Forge `maven-metadata.xml` with these versions
/// (`<mc>-<loader>`), as if the version picker had already downloaded it.
#[cfg(test)]
pub(crate) async fn sembrar_cache(core: &Core, versiones: &[&str]) {
    let url = Source::new(Flavor::Forge, "1.21.1")
        .expect("mc válida")
        .metadata_url();
    let cuerpo: String = versiones
        .iter()
        .map(|v| format!("<version>{v}</version>"))
        .collect();
    let xml =
        format!("<metadata><versioning><versions>{cuerpo}</versions></versioning></metadata>");
    let path = xml_cache_path(core, &url);
    write_atomic(&path, xml.as_bytes()).await.expect("caché");
}

/// Text GET with a disk cache (30 min); without a network it serves the copy even if it is old.
async fn fetch_text_cached(core: &Core, url: &str) -> Result<String> {
    let path = xml_cache_path(core, url);
    let cached = tokio::fs::read_to_string(&path)
        .await
        .ok()
        // An older Shard could save a web page here: it does not count as a copy.
        .filter(|body| !parse_maven_versions(body).is_empty());
    if let Some(body) = &cached {
        if cache_vale(core, &path).await {
            return Ok(body.clone());
        }
    } else if core.http().is_offline() {
        return Err(Error::Offline { url: url.into() });
    }
    match descargar_y_guardar(core, url, &path).await {
        Ok(body) => Ok(body),
        Err(e) => match cached {
            Some(body) => {
                tracing::warn!(%url, error = %e, "using the cached copy");
                Ok(body)
            }
            None => Err(e),
        },
    }
}

/// Requests `url` (without looking at the cache) and saves the list of versions in `path`.
async fn descargar_y_guardar(core: &Core, url: &str, path: &Path) -> Result<String> {
    let resp = core.http().send(|c| c.get(url)).await?;
    let body = crate::net::leer_texto(check_status(resp)?).await?;
    // A 200 can be a web page (maintenance, a captive portal): it must not replace the copy.
    if parse_maven_versions(&body).is_empty() {
        return Err(Error::InvalidInput(format!(
            "the response from {url} is not a list of versions"
        )));
    }
    if let Err(e) = write_atomic(path, body.as_bytes()).await {
        tracing::warn!(%url, error = %e, "could not save to the cache");
    }
    Ok(body)
}

/// Like `cached_versions`, but asking the network for the list even if the copy is
/// recent (a newly published version is not in it yet). `None` if there is no
/// network or it fails: the caller rejects nothing when it has no data.
pub(crate) async fn refreshed_versions(
    core: &Core,
    flavor: Flavor,
    mc: &str,
) -> Option<Vec<String>> {
    if core.http().is_offline() {
        return None;
    }
    let src = Source::new(flavor, mc).ok()?;
    let url = src.metadata_url();
    let xml = descargar_y_guardar(core, &url, &xml_cache_path(core, &url))
        .await
        .ok()?;
    known_versions(&src, &xml)
}

// ---------------------------------------------------------------------------
// Installation
// ---------------------------------------------------------------------------

/// Installs the loader with its official installer and returns the version id that
/// was created (`1.20.1-forge-47.4.10`, `neoforge-21.1.77`...). It is idempotent:
/// if the profile and the generated libraries are already on disk, it does not run
/// anything again.
pub async fn install(
    core: &Core,
    flavor: Flavor,
    mc: &str,
    loader_version: &str,
    java: &Path,
) -> Result<String> {
    let src = Source::new(flavor, mc)?;
    let loader_version = published_name(core, &src, single_segment(loader_version)?).await;
    let full = src.full_version(&loader_version);
    // One install at a time (#414): two launches would download the installer and run it and its
    // processors at once over the same files. The client's are the same for every build of one
    // Minecraft, and builds for different ones share tools, which the official installer writes
    // straight to their final name. The second waits and, if it is the same build, finds
    // everything done. This lock comes before the vanilla version's, which `run_installer` takes,
    // never after.
    let _loader = core.inner.candados_instalacion.tomar("loader").await;
    let installer = ensure_installer(core, &src, &full).await?;
    install_from_jar(core, &src, &full, &installer, java).await
}

/// Version id if the loader is already fully installed, without running Java. It only uses the
/// network for the list of versions, if the build is neither installed nor in the cached one.
pub async fn installed_id(
    core: &Core,
    flavor: Flavor,
    mc: &str,
    loader_version: &str,
) -> Result<Option<String>> {
    let src = Source::new(flavor, mc)?;
    let loader_version = single_segment(loader_version)?;
    let dir = core.paths().installers_dir();
    let mut installer = dir.join(src.installer_name(&src.full_version(loader_version)));
    if !tokio::fs::try_exists(&installer).await.unwrap_or(false) {
        // It may be there with the name that Maven gives it.
        let name = published_name(core, &src, loader_version).await;
        installer = dir.join(src.installer_name(&src.full_version(&name)));
        if name == loader_version || !tokio::fs::try_exists(&installer).await.unwrap_or(false) {
            return Ok(None);
        }
    }
    if is_unfinished(&installer).await {
        return Ok(None);
    }
    let jar = installer.clone();
    let info = match blocking(move || inspect_installer(&jar)).await {
        Ok(info) => info,
        // Damaged (a power cut): `install` checks it and downloads it again.
        Err(e) => {
            tracing::warn!(error = %e, "the installer cannot be read; installing again");
            return Ok(None);
        }
    };
    let complete = matches!(missing_files(core, &info).await?, Some(m) if m.is_empty());
    Ok(complete.then_some(info.id))
}

async fn install_from_jar(
    core: &Core,
    src: &Source,
    full: &str,
    installer: &Path,
    java: &Path,
) -> Result<String> {
    // Between processes too, the second waits: the installer writes the version JSON and the client
    // again, and whoever reads them meanwhile finds them half-written.
    let root = core.paths().root();
    let _shard = take_turn(root, "loader-shard", None).await;
    // The installer keeps this one too. With the turn above, only one whose Shard was killed can
    // have it, and nobody stops it if it hangs.
    let turn = take_turn(root, "loader", Some(INSTALL_TIMEOUT)).await;
    if turn.is_err() {
        tracing::warn!("the installer of a killed Shard does not end; going on without it");
    }
    let turn = turn.ok().flatten();
    let jar = installer.to_path_buf();
    let info = blocking(move || inspect_installer(&jar)).await?;

    // Old installers: the files are placed without running Java.
    if let Some(legacy) = &info.legacy {
        install_legacy(core, installer, &info.id, legacy).await?;
        return Ok(info.id);
    }

    if !is_unfinished(installer).await
        && matches!(missing_files(core, &info).await?, Some(m) if m.is_empty())
    {
        return Ok(info.id);
    }
    let mark = unfinished_mark(installer);
    write_atomic(&mark, b"").await?;
    run_installer(core, src, full, installer, java, turn.as_ref()).await?;
    match tokio::fs::remove_file(&mark).await {
        // On a disk without locks, another process installed it too and ended first.
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::io(&mark, e)),
        _ => {}
    }

    match missing_files(core, &info).await? {
        None => Err(Error::InvalidInput(format!(
            "the {} installer finished but did not create version {} (check {})",
            src.flavor.name(),
            info.id,
            log_path(core, src, full).display()
        ))),
        Some(missing) if !missing.is_empty() => Err(Error::InvalidInput(format!(
            "the {} installer did not generate these libraries: {} (check {})",
            src.flavor.name(),
            missing.join(", "),
            log_path(core, src, full).display()
        ))),
        Some(_) => Ok(info.id),
    }
}

/// File next to the installer from before it runs until it ends well. The installer writes the
/// version JSON first and the patched client, which that JSON does not name, at the end: with
/// only the JSON, an install that was cut would pass for a complete one.
fn unfinished_mark(installer: &Path) -> PathBuf {
    let mut name = installer.as_os_str().to_owned();
    name.push(".unfinished");
    name.into()
}

async fn is_unfinished(installer: &Path) -> bool {
    tokio::fs::try_exists(unfinished_mark(installer))
        .await
        .unwrap_or(false)
}

fn log_path(core: &Core, src: &Source, full: &str) -> PathBuf {
    core.paths()
        .installers_dir()
        .join(format!("{}-{full}-install.log", src.artifact))
}

/// Leaves the installer in `installers/`, checked against the SHA-1 that Maven
/// publishes. If it was already there, it is checked again (one downloaded without
/// verification, or replaced later, is not run): if it does not match it is deleted
/// and downloaded again. The `.sha1` is mandatory: the Forge and NeoForge Mavens
/// always publish it and the installer is run with Java, so without it nothing is
/// run. If the `.sha1` gives 404 and the jar does too, the version does not exist
/// (`VersionNotFound`); if the jar exists, `InvalidInput`. Any other response to the
/// `.sha1` (403, 5xx) or a network failure returns the network error of
/// `maven_sha1`. Only with `--offline` is the existing one used without checking it.
async fn ensure_installer(core: &Core, src: &Source, full: &str) -> Result<PathBuf> {
    let dest = core.paths().installers_dir().join(src.installer_name(full));
    let existing = tokio::fs::metadata(&dest).await.is_ok_and(|m| m.len() > 0);
    if existing && core.http().is_offline() {
        return Ok(dest);
    }
    let url = src.installer_url(full);
    if core.http().is_offline() {
        return Err(Error::Offline { url });
    }
    let Some(sha1) = maven_sha1(core.http(), &url).await? else {
        // Without a `.sha1`: if there is no jar either, that version does not exist; if
        // there is one, it is the `.sha1` that is missing and the jar is not run without
        // checking it.
        let jar = core.http().send(|c| c.head(&url)).await?;
        return Err(if jar.status() == reqwest::StatusCode::NOT_FOUND {
            Error::VersionNotFound(format!("{} {full} (no installer)", src.flavor.name()))
        } else {
            Error::InvalidInput(format!(
                "{url}.sha1: Maven does not publish the SHA-1 of the {} installer; it is not run unverified",
                src.flavor.name()
            ))
        });
    };
    if existing {
        let ok = sha1_file(&dest)
            .await
            .is_ok_and(|h| h.eq_ignore_ascii_case(&sha1));
        if ok {
            return Ok(dest);
        }
        tracing::warn!(path = %dest.display(), "the installer does not match its SHA-1; downloading again");
        tokio::fs::remove_file(&dest)
            .await
            .map_err(|e| Error::io(&dest, e))?;
    }
    let task = DownloadTask {
        url,
        dest: dest.clone(),
        sha1: Some(sha1),
        size: None,
    };
    match download_one(core.http(), &task).await {
        Ok(()) => Ok(dest),
        Err(Error::HttpStatus { status: 404, .. }) => Err(Error::VersionNotFound(format!(
            "{} {full} (no installer)",
            src.flavor.name()
        ))),
        Err(e) => Err(e),
    }
}

/// What needs to be known about an installer before running it.
#[derive(Debug, Clone, PartialEq)]
struct InstallerInfo {
    /// Id of the version it is going to create.
    id: String,
    legacy: Option<Legacy>,
    /// Paths in `libraries/` of the Minecraft client that the installer patches and of the other
    /// files it makes from Minecraft that the game loads.
    client: Vec<String>,
}

/// Old installer: `install_profile.json` carries the profile (`versionInfo`) and
/// points to the universal jar inside the installer itself.
#[derive(Debug, Clone, PartialEq)]
struct Legacy {
    version_info: Value,
    /// Minecraft version (`install.minecraft`).
    minecraft: Option<String>,
    /// Entry of the universal jar inside the installer (`install.filePath`).
    file_path: String,
    /// Path of the universal jar in `libraries/` (from `install.path`).
    lib_path: String,
}

/// Reads an installer entry if it is no more than `limit` bytes uncompressed.
pub(super) fn read_zip_entry(
    zip: &mut zip::ZipArchive<std::fs::File>,
    name: &str,
    archive: &Path,
    limit: u64,
) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    let entry = match zip.by_name(name) {
        Ok(e) => e,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(Error::InvalidInput(format!("{}: {e}", archive.display()))),
    };
    let mut buf = Vec::new();
    entry
        .take(limit + 1)
        .read_to_end(&mut buf)
        .map_err(|e| Error::io(archive, e))?;
    if buf.len() as u64 > limit {
        return Err(Error::InvalidInput(format!(
            "{}: {name} is too large; the installer looks damaged: delete it and download it again",
            archive.display()
        )));
    }
    Ok(Some(buf))
}

fn inspect_installer(archive: &Path) -> Result<InstallerInfo> {
    let file = std::fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| {
        Error::InvalidInput(format!(
            "installer {} is not a valid zip ({e}); delete it to download it again",
            archive.display()
        ))
    })?;
    let ctx = archive.display().to_string();
    let json = |name: &str, bytes: &[u8]| -> Result<Value> {
        serde_json::from_slice(bytes).map_err(|e| Error::json(format!("{ctx}!{name}"), e))
    };

    let profile = match read_zip_entry(&mut zip, "install_profile.json", archive, MAX_JSON_BYTES)? {
        Some(b) => Some(json("install_profile.json", &b)?),
        None => None,
    };

    if let Some(profile) = &profile
        && let Some(version_info) = profile.get("versionInfo").filter(|v| v.is_object())
    {
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
        let install = profile.get("install").cloned().unwrap_or(Value::Null);
        let bad = |what: &str| {
            Error::InvalidInput(format!(
                "old installer without {what}: {}",
                archive.display()
            ))
        };
        let id = text(version_info, "id").ok_or_else(|| bad("versionInfo.id"))?;
        let file_path = text(&install, "filePath").ok_or_else(|| bad("install.filePath"))?;
        let coord = text(&install, "path")
            .and_then(|p| Coordinate::parse(&p))
            .ok_or_else(|| bad("install.path"))?;
        return Ok(InstallerInfo {
            id,
            legacy: Some(Legacy {
                version_info: version_info.clone(),
                minecraft: text(&install, "minecraft"),
                file_path,
                lib_path: coord.path(),
            }),
            client: Vec::new(),
        });
    }

    // Modern format: `version.json` is what is written to `versions/<id>/`.
    let version_json = read_zip_entry(&mut zip, "version.json", archive, MAX_JSON_BYTES)?;
    let from_version_json = match version_json {
        Some(b) => json("version.json", &b)?
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        None => None,
    };
    let id = from_version_json
        .or_else(|| {
            profile
                .as_ref()
                .and_then(|p| p.get("version"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .ok_or_else(|| {
            Error::InvalidInput(format!(
                "version id not found in installer {}",
                archive.display()
            ))
        })?;
    // The others (`MC_UNPACKED`...) are only for its steps, and not all of them stay on disk.
    let client = ["PATCHED", "MC_EXTRA", "MC_SRG"]
        .iter()
        .filter_map(|key| {
            let value = profile.as_ref()?.pointer(&format!("/data/{key}/client"))?;
            let name = value.as_str()?.strip_prefix('[')?.strip_suffix(']')?;
            Some(Coordinate::parse(name)?.path())
        })
        .collect();
    Ok(InstallerInfo {
        id,
        legacy: None,
        client,
    })
}

/// `missing_generated` and the jars that the version JSON does not give as generated: the universal
/// one of an old installer, which it gives as a download although its Maven does not have it, or
/// the client files, which most of the others do not name.
async fn missing_files(core: &Core, info: &InstallerInfo) -> Result<Option<Vec<String>>> {
    let Some(mut missing) = missing_generated(core, &info.id).await? else {
        return Ok(None);
    };
    let universal = info.legacy.iter().map(|l| &l.lib_path);
    for path in universal.chain(&info.client) {
        if !has_content(&safe_join(&core.paths().libraries_dir(), path)?).await {
            missing.push(path.clone());
        }
    }
    Ok(Some(missing))
}

/// Libraries of the installed profile that the installer generates (`url: None`) and
/// that are missing or empty on disk. `None` if `versions/<id>/<id>.json` does not exist or is
/// damaged.
async fn missing_generated(core: &Core, id: &str) -> Result<Option<Vec<String>>> {
    let Some(info) = core.readable_version_json(id).await? else {
        return Ok(None);
    };
    let platform = Platform::current();
    let libs_dir = core.paths().libraries_dir();
    let mut missing = Vec::new();
    for lib in info
        .libraries
        .iter()
        .flat_map(|l| l.resolve(&platform, &Features::new()))
        .filter(|l| l.url.is_none())
    {
        let dest = safe_join(&libs_dir, &lib.path)?;
        if !has_content(&dest).await {
            missing.push(lib.name);
        }
    }
    Ok(Some(missing))
}

/// An empty file is what a power cut leaves: it counts as missing.
async fn has_content(path: &Path) -> bool {
    tokio::fs::metadata(path).await.is_ok_and(|m| m.len() > 0)
}

async fn install_legacy(core: &Core, installer: &Path, id: &str, legacy: &Legacy) -> Result<()> {
    let universal = safe_join(&core.paths().libraries_dir(), &legacy.lib_path)?;
    let have_universal = has_content(&universal).await;
    if have_universal && core.readable_version_json(id).await?.is_some() {
        return Ok(());
    }

    if !have_universal {
        let jar = installer.to_path_buf();
        let entry = legacy.file_path.clone();
        let bytes = blocking(move || -> Result<Vec<u8>> {
            let file = std::fs::File::open(&jar).map_err(|e| Error::io(&jar, e))?;
            let mut zip = zip::ZipArchive::new(file)
                .map_err(|e| Error::InvalidInput(format!("{}: {e}", jar.display())))?;
            read_zip_entry(&mut zip, &entry, &jar, MAX_UNIVERSAL_BYTES)?.ok_or_else(|| {
                Error::InvalidInput(format!("{} does not contain {entry}", jar.display()))
            })
        })
        .await?;
        write_atomic(&universal, &bytes).await?;
    }

    // Without `inheritsFrom` or its own client the profile could not be installed: it
    // relies on the vanilla Minecraft it comes from.
    let mut profile = legacy.version_info.clone();
    if let Some(obj) = profile.as_object_mut()
        && !obj.contains_key("inheritsFrom")
        && !obj.contains_key("downloads")
        && let Some(mc) = &legacy.minecraft
    {
        obj.insert("inheritsFrom".into(), Value::String(mc.clone()));
    }
    let raw =
        serde_json::to_vec_pretty(&profile).map_err(|e| Error::json("old installer profile", e))?;
    core.save_version_json(&raw).await?;
    Ok(())
}

/// An absolute path that Java can open. On Windows `canonicalize` gives `\\?\C:\…`, and `java -jar`
/// does not find a jar at such a path before Java 25.
fn absolute(p: &Path) -> Result<PathBuf> {
    std::path::absolute(p).map_err(|e| Error::io(p, e))
}

/// Ejecuta `java -jar <instalador> --installClient <datos>`. If the installer does not have
/// that option, `forge_client` does its work.
async fn run_installer(
    core: &Core,
    src: &Source,
    full: &str,
    installer: &Path,
    java: &Path,
    turn: Option<&std::fs::File>,
) -> Result<()> {
    // The installer downloads libraries on its own, outside the HTTP client: with
    // `offline` it cannot be run even with everything else on disk.
    if core.http().is_offline() {
        return Err(Error::Offline {
            url: src.installer_url(full),
        });
    }
    let paths = core.paths();
    let mc = &src.mc;

    // The installer requires vanilla Minecraft (JSON and jar) in `versions/<mc>/`.
    let vanilla = core.vanilla_version(mc).await?;
    let client = vanilla
        .downloads
        .as_ref()
        .and_then(|d| d.client.as_ref())
        .ok_or_else(|| Error::InvalidInput(format!("{mc} has no downloadable client")))?;
    let client_task = DownloadTask {
        url: client.url.clone(),
        dest: paths.versions_dir().join(mc).join(format!("{mc}.jar")),
        sha1: client.sha1.clone(),
        size: client.size,
    };
    {
        // `install_version_de` writes this jar too, under this lock (#414).
        let _version = core
            .inner
            .candados_instalacion
            .tomar(&format!("version:{mc}"))
            .await;
        if !is_valid(&client_task, Verify::Size).await {
            download_one(core.http(), &client_task).await?;
        }
    }

    // The installer writes this file again without flushing it, and fails with one that a power cut
    // left empty or cut. Nobody else uses it.
    let profiles = paths.root().join("launcher_profiles.json");
    let sound = tokio::fs::read(&profiles)
        .await
        .is_ok_and(|b| serde_json::from_slice::<serde_json::Map<String, Value>>(&b).is_ok());
    if !sound {
        write_atomic(&profiles, PROFILES_STUB.as_bytes()).await?;
    }

    // Absolute paths: the installer runs with a different working directory.
    let root = absolute(paths.root())?;
    let installers = paths.installers_dir();
    let installer = absolute(installer)?;

    let log = log_path(core, src, full);
    let out = std::fs::File::create(&log).map_err(|e| Error::io(&log, e))?;
    let err = out.try_clone().map_err(|e| Error::io(&log, e))?;
    tracing::info!(
        loader = src.flavor.name(),
        version = full,
        "running the installer"
    );
    let mut child = hide_console(&mut tokio::process::Command::new(java))
        .arg("-jar")
        .arg(&installer)
        .arg("--installClient")
        .arg(&root)
        .current_dir(&installers)
        .stdin(stdin_with(turn))
        .stdout(out)
        .stderr(err)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| Error::io(java, e))?;

    let status = match tokio::time::timeout(INSTALL_TIMEOUT, child.wait()).await {
        Ok(status) => status.map_err(|e| Error::io(java, e))?,
        Err(_) => {
            let _ = child.kill().await;
            return Err(Error::InvalidInput(format!(
                "the {} installer did not finish in {} minutes (check {})",
                src.flavor.name(),
                INSTALL_TIMEOUT.as_secs() / 60,
                log.display()
            )));
        }
    };
    if !status.success() {
        let output = tokio::fs::read(&log).await.unwrap_or_default();
        let output = String::from_utf8_lossy(&output);
        if without_client_option(&output) {
            tracing::info!(version = full, "the installer has no --installClient");
            return ClientInstall {
                core,
                root: &root,
                installer: &installer,
                minecraft_jar: &absolute(&client_task.dest)?,
                java,
                log: &log,
                timeout: INSTALL_TIMEOUT,
                turn,
            }
            .run()
            .await;
        }
        let lines: Vec<&str> = output.lines().rev().take(5).collect();
        let tail = lines.into_iter().rev().collect::<Vec<_>>().join(" | ");
        let message = format!(
            "the {} installer failed ({status}): {tail} (log at {})",
            src.flavor.name(),
            log.display()
        );
        return Err(if lost_connection(&output) {
            Error::ProgramNetwork(message)
        } else {
            Error::InvalidInput(message)
        });
    }
    Ok(())
}

/// The installers built from the end of 2018 to the start of 2024 only install the client
/// from their window: the option is unknown to them and they stop before doing anything.
fn without_client_option(output: &str) -> bool {
    output
        .lines()
        .any(|l| l.contains("UnrecognizedOptionException") && l.contains("installClient"))
}

/// The installer gave up because of the connection: it could not download its libraries, or one of
/// its steps could not download a file. The exception alone is not enough: it also prints the ones
/// of a mirror that it does without.
fn lost_connection(output: &str) -> bool {
    let libraries = output.contains("libraries failed to download");
    output
        .lines()
        .any(|l| connection_exception(l) && (libraries || l.contains("Failed to run processor")))
}

/// A line of Java's output with the exception of a lost connection. A download cut halfway may give
/// none, only a short file, and then it cannot be told from a bad mirror.
pub(super) fn connection_exception(line: &str) -> bool {
    [
        "java.net.UnknownHostException",
        "java.net.ConnectException",
        "java.net.NoRouteToHostException",
        "java.net.SocketException",
        "java.net.SocketTimeoutException",
        // Closed by the other side, which is not an exception of its own.
        "Remote host terminated the handshake",
        "SSL peer shut down incorrectly",
    ]
    .iter()
    .any(|e| line.contains(e))
}

/// `fuzz_json_red`: `promotions_slim.json`. The promotions of a Minecraft come from
/// its two keys and, with them, the default version is in the list.
#[cfg(any(test, fuzzing))]
pub(crate) fn promociones_para_fuzz(bytes: &[u8]) {
    use crate::json_red::leer;

    let Some(file) = leer::<PromotionsFile>(bytes, "Forge promotions") else {
        return;
    };
    for key in file.promos.keys().take(8) {
        let Some(mc) = key
            .strip_suffix("-recommended")
            .or_else(|| key.strip_suffix("-latest"))
        else {
            continue;
        };
        let promos = promos_for(&file, mc);
        assert_eq!(
            promos.recommended.as_ref(),
            file.promos.get(&format!("{mc}-recommended"))
        );
        assert_eq!(
            promos.latest.as_ref(),
            file.promos.get(&format!("{mc}-latest"))
        );
        let Ok(src) = Source::new(Flavor::Forge, mc) else {
            continue;
        };
        let todas: Vec<String> = file.promos.values().map(|v| format!("{mc}-{v}")).collect();
        let lista = filter_versions(&src, &todas);
        if !lista.is_empty() {
            let elegida = pick_default(Flavor::Forge, &lista, &promos);
            assert!(lista.contains(&elegida), "la elegida no está en la lista");
        }
    }
}

/// `fuzz_json_red`: a `maven-metadata.xml`. The versions come out without repeats
/// and without spaces or `<`; those of each Minecraft come out from newest to
/// oldest and the one chosen by default is one of them.
#[cfg(any(test, fuzzing))]
pub(crate) fn maven_para_fuzz(bytes: &[u8]) {
    let xml = String::from_utf8_lossy(bytes);
    let todas = parse_maven_versions(&xml);
    let mut vistas = std::collections::HashSet::new();
    for v in &todas {
        assert!(
            !v.is_empty() && !v.contains(['<', ' ', '\n']),
            "versión rara: {v:?}"
        );
        assert!(vistas.insert(v), "versión repetida: {v:?}");
    }
    for flavor in [Flavor::Forge, Flavor::NeoForge] {
        for mc in ["1.20.1", "1.21.1", "1.21", "1.7.10", "26.2", "26.2.1"] {
            let Ok(src) = Source::new(flavor, mc) else {
                continue;
            };
            let lista = filter_versions(&src, &todas);
            for par in lista.windows(2) {
                assert!(sort_key(&par[0]) >= sort_key(&par[1]), "lista desordenada");
            }
            if !lista.is_empty() {
                let elegida = pick_default(flavor, &lista, &Promos::default());
                assert!(lista.contains(&elegida));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::Options;
    use crate::secrets::MemoryStore;
    use crate::testutil::{core, core_un_intento, sha1_hex, zip_bytes};

    #[test]
    fn xml_de_versiones() {
        let xml = r#"<?xml version="1.0"?>
<metadata><versioning><latest>1.20.1-47.4.0</latest><versions>
  <version>1.20.1-47.3.0</version>
  <version> 1.20.1-47.4.0 </version>
  <version>1.20.1-47.3.0</version>
  <version>1.7.10-10.13.4.1614-1.7.10</version>
</versions></versioning></metadata>"#;
        assert_eq!(
            parse_maven_versions(xml),
            [
                "1.20.1-47.3.0",
                "1.20.1-47.4.0",
                "1.7.10-10.13.4.1614-1.7.10"
            ]
        );
    }

    const WEB_PAGE: &str = "<html><body>Down for maintenance</body></html>";
    const GOOD_LIST: &str = "<version>1.20.1-47.2.0</version>";

    /// A fake Forge Maven that answers 200 with `body` to the list of versions.
    async fn maven_answering(body: &str) -> (wiremock::MockServer, String) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        maven_de_prueba(&server.uri());
        let url = Source::new(Flavor::Forge, "1.20.1").unwrap().metadata_url();
        Mock::given(method("GET"))
            .and(path(url.strip_prefix(&server.uri()).unwrap()))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        (server, url)
    }

    #[tokio::test]
    async fn a_web_page_does_not_replace_the_cached_list() {
        let (_server, url) = maven_answering(WEB_PAGE).await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        let copy = xml_cache_path(&core, &url);
        write_atomic(&copy, GOOD_LIST.as_bytes()).await.unwrap();

        // Asked again although the copy is recent (a version it does not list).
        let refreshed = refreshed_versions(&core, Flavor::Forge, "1.20.1").await;
        assert_eq!(refreshed, None);
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), GOOD_LIST);

        // And once the copy is old.
        std::fs::File::options()
            .write(true)
            .open(&copy)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - LIST_TTL * 2)
            .unwrap();
        assert_eq!(fetch_text_cached(&core, &url).await.unwrap(), GOOD_LIST);
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), GOOD_LIST);
    }

    #[tokio::test]
    async fn a_web_page_without_a_cached_list_is_an_error() {
        let (_server, url) = maven_answering(WEB_PAGE).await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;

        let err = versions(&core, Flavor::Forge, "1.20.1").await.unwrap_err();
        assert_eq!(err.kind(), "invalid_input", "{err}");
        assert!(err.to_string().contains(&url), "{err}");
        assert!(!xml_cache_path(&core, &url).exists());
    }

    /// The Maven also lists the builds from before the installer existed (Minecraft 1.5.1 and
    /// older) and three later ones without it, which cannot be installed.
    #[tokio::test]
    async fn a_forge_without_an_installer_is_not_offered() {
        let list = "<version>1.5.2-7.8.0.684</version><version>1.5.1-7.7.2.682</version>\
                    <version>1.4.7-6.6.2.534</version><version>1.2.5-3.4.9.171</version>\
                    <version>1.6.1-8.9.0.749</version><version>1.6.1-8.9.0.751</version>\
                    <version>1.6.1-8.9.0.775</version><version>1.6.4-9.11.1.960</version>\
                    <version>1.6.4-9.11.1.1345</version>";
        let (_server, _) = maven_answering(list).await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;

        for (mc, build) in [
            ("1.5.2", "7.8.0.684"),
            ("1.6.1", "8.9.0.775"),
            ("1.6.4", "9.11.1.1345"),
        ] {
            let offered = versions(&core, Flavor::Forge, mc).await.unwrap();
            let offered: Vec<_> = offered.iter().map(|v| v.version.as_str()).collect();
            assert_eq!(offered, [build], "{mc}");
        }
        for mc in ["1.5.1", "1.4.7", "1.2.5"] {
            let offered = versions(&core, Flavor::Forge, mc).await;
            assert!(
                matches!(offered, Err(Error::VersionNotFound(_))),
                "{mc}: {offered:?}"
            );
        }
        // For `validate_game`, no build that can be installed is not the same as no data.
        let known = async |mc| cached_versions(&core, Flavor::Forge, mc).await;
        assert_eq!(known("1.4.7").await, Some(vec![]));
        assert_eq!(known("1.3.9").await, None);
        let asked = async |mc| refreshed_versions(&core, Flavor::Forge, mc).await;
        assert_eq!(asked("1.4.7").await, Some(vec![]));
        assert_eq!(asked("1.3.9").await, None);
    }

    /// An older Shard saved whatever came with a 200.
    #[tokio::test]
    async fn a_web_page_left_in_the_cache_is_not_used() {
        let (_server, url) = maven_answering(GOOD_LIST).await;
        let dir = tempfile::tempdir().unwrap();
        let offline = core_un_intento(dir.path(), true).await;
        let copy = xml_cache_path(&offline, &url);
        write_atomic(&copy, WEB_PAGE.as_bytes()).await.unwrap();

        let err = fetch_text_cached(&offline, &url).await.unwrap_err();
        assert_eq!(err.kind(), "offline", "{err}");

        // With a network it is requested again, although the file is recent.
        let core = core_un_intento(dir.path(), false).await;
        assert_eq!(fetch_text_cached(&core, &url).await.unwrap(), GOOD_LIST);
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), GOOD_LIST);
    }

    #[test]
    fn filtra_y_ordena_forge() {
        let all: Vec<String> = [
            "1.20.1-47.3.0",
            "1.20.1-47.10.1",
            "1.20.1-47.4.9",
            "1.20-46.0.14",
            "1.7.10-10.13.4.1614-1.7.10",
            "1.7.10-10.13.4.1614",
            "1.7.10_pre4-10.13.0.1150",
        ]
        .map(String::from)
        .into();
        let src = Source::new(Flavor::Forge, "1.20.1").unwrap();
        assert_eq!(filter_versions(&src, &all), ["47.10.1", "47.4.9", "47.3.0"]);
        let src = Source::new(Flavor::Forge, "1.7.10").unwrap();
        // Without a suffix before with a suffix when the number matches.
        assert_eq!(
            filter_versions(&src, &all),
            ["10.13.4.1614", "10.13.4.1614-1.7.10"]
        );
    }

    #[test]
    fn promociones() {
        let file: PromotionsFile = serde_json::from_str(
            r#"{"homepage":"x","promos":{"1.20.1-latest":"47.4.26","1.20.1-recommended":"47.4.10",
               "1.7.10-latest":"10.13.4.1614"}}"#,
        )
        .unwrap();
        let p = promos_for(&file, "1.20.1");
        assert_eq!(p.recommended.as_deref(), Some("47.4.10"));
        assert_eq!(p.latest.as_deref(), Some("47.4.26"));
        assert_eq!(promos_for(&file, "1.7.10").recommended, None);
        assert_eq!(promos_for(&file, "1.99"), Promos::default());

        let list: Vec<String> = ["47.4.26", "47.4.10", "47.3.0"].map(String::from).into();
        assert!(is_stable(Flavor::Forge, "47.4.26", &p));
        assert!(is_stable(Flavor::Forge, "47.4.10", &p));
        assert!(!is_stable(Flavor::Forge, "47.3.0", &p));
        assert_eq!(pick_default(Flavor::Forge, &list, &p), "47.4.10");
        // Without a recommended one: the latest promoted; without anything: the newest.
        let only_latest = Promos {
            recommended: None,
            latest: p.latest.clone(),
        };
        assert_eq!(pick_default(Flavor::Forge, &list, &only_latest), "47.4.26");
        assert_eq!(
            pick_default(Flavor::Forge, &list, &Promos::default()),
            "47.4.26"
        );
        // The number of the promotions matches versions with a branch suffix.
        let old: Vec<String> = ["10.13.4.1614-1.7.10"].map(String::from).into();
        let p = Promos {
            recommended: Some("10.13.4.1614".into()),
            latest: None,
        };
        assert_eq!(pick_default(Flavor::Forge, &old, &p), "10.13.4.1614-1.7.10");
        assert!(is_stable(Flavor::Forge, "10.13.4.1614-1.7.10", &p));
    }

    #[test]
    fn mapeo_minecraft_a_neoforge() {
        for (mc, prefix) in [
            ("1.21", Some("21.0.")),
            ("1.21.1", Some("21.1.")),
            ("1.21.11", Some("21.11.")),
            ("1.20.4", Some("20.4.")),
            ("1.20.2", Some("20.2.")),
            // Year-based versions: `<mc>.<build>`, with an implicit patch 0.
            ("26.1", Some("26.1.0.")),
            ("26.2", Some("26.2.0.")),
            ("26.2.1", Some("26.2.1.")),
            ("26.1.2", Some("26.1.2.")),
            ("1.21-pre1", None),
            ("26.3-rc-1", None),
            ("26.4-snapshot-3", None),
            ("24w14a", None),
            ("1", None),
            ("1.x", None),
        ] {
            assert_eq!(neoforge_prefix(mc).as_deref(), prefix, "{mc}");
        }
    }

    #[test]
    fn filtra_neoforge() {
        let all: Vec<String> = [
            "20.4.237",
            "20.4.0-beta",
            "21.0.167",
            "21.1.9",
            "21.1.77",
            "21.1.100-beta",
            "21.10.5",
            "26.1.0.0-alpha.1+snapshot-1",
            "26.1.2.115",
            "26.2.0.89",
            "26.2.0.90",
            "26.3.0.75-beta",
            "26.3.0.76",
        ]
        .map(String::from)
        .into();
        let list = |mc: &str| filter_versions(&Source::new(Flavor::NeoForge, mc).unwrap(), &all);
        assert_eq!(list("1.21.1"), ["21.1.100-beta", "21.1.77", "21.1.9"]);
        assert_eq!(list("1.21"), ["21.0.167"]);
        assert_eq!(list("1.20.4"), ["20.4.237", "20.4.0-beta"]);
        assert_eq!(list("26.2"), ["26.2.0.90", "26.2.0.89"]);
        assert_eq!(list("26.1.2"), ["26.1.2.115"]);
        assert_eq!(list("26.3"), ["26.3.0.76", "26.3.0.75-beta"]);
        // Snapshot builds (`+snapshot-N`) do not count.
        assert!(list("26.1").is_empty());
        assert!(list("26.4-snapshot-3").is_empty());

        let none = Promos::default();
        assert!(!is_stable(Flavor::NeoForge, "21.1.100-beta", &none));
        assert!(is_stable(Flavor::NeoForge, "21.1.77", &none));
        assert_eq!(
            pick_default(Flavor::NeoForge, &list("1.21.1"), &none),
            "21.1.77"
        );
        // Betas only: the newest is chosen.
        assert_eq!(
            pick_default(Flavor::NeoForge, &["20.4.9-beta".to_owned()], &none),
            "20.4.9-beta"
        );
    }

    #[test]
    fn neoforge_1_20_1_usa_el_artefacto_forge() {
        let src = Source::new(Flavor::NeoForge, "1.20.1").unwrap();
        assert_eq!(
            src.metadata_url(),
            "https://maven.neoforged.net/releases/net/neoforged/forge/maven-metadata.xml"
        );
        let all: Vec<String> = ["1.20.1-47.1.106", "1.20.1-47.1.9", "20.2.3"]
            .map(String::from)
            .into();
        assert_eq!(filter_versions(&src, &all), ["47.1.106", "47.1.9"]);
        assert_eq!(
            src.installer_url(&src.full_version("47.1.106")),
            "https://maven.neoforged.net/releases/net/neoforged/forge/1.20.1-47.1.106/forge-1.20.1-47.1.106-installer.jar"
        );
    }

    #[test]
    fn urls_de_instaladores() {
        let f = Source::new(Flavor::Forge, "1.20.1").unwrap();
        assert_eq!(
            f.installer_url(&f.full_version("47.4.10")),
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.4.10/forge-1.20.1-47.4.10-installer.jar"
        );
        let n = Source::new(Flavor::NeoForge, "1.21.1").unwrap();
        assert_eq!(
            n.installer_url(&n.full_version("21.1.77")),
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.77/neoforge-21.1.77-installer.jar"
        );
        assert!(Source::new(Flavor::Forge, "../x").is_err());
    }

    #[test]
    fn id_del_instalador_moderno() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("forge-installer.jar");
        std::fs::write(
            &jar,
            zip_bytes(&[
                (
                    "install_profile.json",
                    br#"{"spec":1,"version":"1.20.1-forge-otro","json":"/version.json"}"#,
                ),
                (
                    "version.json",
                    br#"{"id":"1.20.1-forge-47.3.0","inheritsFrom":"1.20.1","libraries":[]}"#,
                ),
            ]),
        )
        .unwrap();
        let info = inspect_installer(&jar).unwrap();
        assert_eq!(info.id, "1.20.1-forge-47.3.0");
        assert!(info.legacy.is_none());

        // Without version.json, the `version` of the profile is used.
        std::fs::write(
            &jar,
            zip_bytes(&[("install_profile.json", br#"{"version":"neoforge-21.1.77"}"#)]),
        )
        .unwrap();
        assert_eq!(inspect_installer(&jar).unwrap().id, "neoforge-21.1.77");

        std::fs::write(&jar, zip_bytes(&[("otro.txt", b"x")])).unwrap();
        assert!(inspect_installer(&jar).is_err());
        std::fs::write(&jar, b"no es un zip").unwrap();
        assert!(inspect_installer(&jar).is_err());
    }

    #[test]
    fn instalador_con_un_json_enorme() {
        // Compressed it takes a few KiB; uncompressed it was read whole into memory.
        let tmp = tempfile::tempdir().unwrap();
        let jar = tmp.path().join("installer.jar");
        let mut big = br#"{"version":"x"}"#.to_vec();
        big.resize(MAX_JSON_BYTES as usize + 1, b' ');
        std::fs::write(&jar, zip_bytes(&[("install_profile.json", &big)])).unwrap();
        let err = inspect_installer(&jar).unwrap_err();
        assert!(err.to_string().contains("too large"), "{err}");
    }

    const LEGACY_PROFILE: &str = r#"{
      "install": {
        "profileName": "Forge", "target": "Forge10.13.4.1614",
        "path": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10",
        "version": "Forge 10.13.4.1614",
        "filePath": "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar",
        "minecraft": "1.7.10"
      },
      "versionInfo": {
        "id": "1.7.10-Forge10.13.4.1614-1.7.10",
        "type": "release",
        "minecraftArguments": "--username ${auth_player_name} --tweakClass cpw.mods.fml.common.launcher.FMLTweaker",
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "libraries": [
          {"name": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"},
          {"name": "net.minecraft:launchwrapper:1.12"}
        ]
      }
    }"#;

    #[tokio::test]
    async fn instalador_antiguo_sin_java() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let jar = dir
            .path()
            .join("forge-1.7.10-10.13.4.1614-1.7.10-installer.jar");
        std::fs::write(
            &jar,
            zip_bytes(&[
                ("install_profile.json", LEGACY_PROFILE.as_bytes()),
                (
                    "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar",
                    b"contenido del universal",
                ),
            ]),
        )
        .unwrap();

        let info = inspect_installer(&jar).unwrap();
        assert_eq!(info.id, "1.7.10-Forge10.13.4.1614-1.7.10");
        let legacy = info.legacy.as_ref().unwrap();
        assert_eq!(
            legacy.lib_path,
            "net/minecraftforge/forge/1.7.10-10.13.4.1614-1.7.10/forge-1.7.10-10.13.4.1614-1.7.10.jar"
        );

        let src = Source::new(Flavor::Forge, "1.7.10").unwrap();
        // `java` does not exist: the old path must not run it.
        let id = install_from_jar(
            &core,
            &src,
            "1.7.10-10.13.4.1614-1.7.10",
            &jar,
            Path::new("/no/existe/java"),
        )
        .await
        .unwrap();
        assert_eq!(id, "1.7.10-Forge10.13.4.1614-1.7.10");

        let universal = core.paths().libraries_dir().join(&legacy.lib_path);
        assert_eq!(
            std::fs::read(&universal).unwrap(),
            b"contenido del universal"
        );
        let saved = core.installed_version_json(&id).await.unwrap().unwrap();
        assert_eq!(saved.inherits_from.as_deref(), Some("1.7.10"));
        assert_eq!(
            saved.main_class.as_deref(),
            Some("net.minecraft.launchwrapper.Launch")
        );
        assert_eq!(saved.libraries.len(), 2);

        // Idempotent: a second pass touches nothing.
        let before = std::fs::metadata(&universal).unwrap().modified().unwrap();
        let again = install_from_jar(
            &core,
            &src,
            "1.7.10-10.13.4.1614-1.7.10",
            &jar,
            Path::new("/no/existe/java"),
        )
        .await
        .unwrap();
        assert_eq!(again, id);
        assert_eq!(
            std::fs::metadata(&universal).unwrap().modified().unwrap(),
            before
        );
    }

    /// Two launches of instances with the same loader version install it at once: the
    /// second waits for the first and finds it done, instead of downloading and running the
    /// installer again over the same files.
    #[tokio::test]
    async fn dos_instalaciones_iguales_a_la_vez_bajan_el_instalador_una_vez() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        maven_de_prueba(&server.uri());
        let src = Source::new(Flavor::Forge, "1.7.10").unwrap();
        let full = src.full_version("10.13.4.1614-1.7.10");
        let jar = zip_bytes(&[
            ("install_profile.json", LEGACY_PROFILE.as_bytes()),
            (
                "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar",
                b"contenido del universal",
            ),
        ]);
        let jar_path = src
            .installer_url(&full)
            .strip_prefix(&server.uri())
            .unwrap()
            .to_owned();
        Mock::given(method("GET"))
            .and(path(format!("{jar_path}.sha1")))
            .respond_with(ResponseTemplate::new(200).set_body_string(sha1_hex(&jar)))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(jar_path.clone()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(jar))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            ..Options::default()
        })
        .await
        .unwrap();

        // The old installer needs no Java: `java` does not exist.
        let java = Path::new("/no/existe/java");
        let (a, b) = tokio::join!(
            install(&core, Flavor::Forge, "1.7.10", "10.13.4.1614-1.7.10", java),
            install(&core, Flavor::Forge, "1.7.10", "10.13.4.1614-1.7.10", java),
        );
        assert_eq!(a.unwrap(), "1.7.10-Forge10.13.4.1614-1.7.10");
        assert_eq!(b.unwrap(), "1.7.10-Forge10.13.4.1614-1.7.10");
        let descargas = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == jar_path)
            .count();
        assert_eq!(descargas, 1);
    }

    /// A Forge of 1.6.4 (9.11.1.1345): its profile repeats the libraries of Minecraft without
    /// `downloads`. Nobody publishes a main jar for `lwjgl-platform` and `jinput-platform`,
    /// only their natives, so with every published file on disk the version is complete.
    #[tokio::test]
    async fn an_old_forge_does_not_ask_for_the_main_jar_of_the_natives() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let paths = core.paths();
        let write = |path: PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let names = serde_json::json!({
            "linux": "natives-linux", "windows": "natives-windows", "osx": "natives-osx"
        });
        let url = "http://sin-red.invalid/x";
        let native = zip_bytes(&[("nativo.so", b"nativo")]);

        // Minecraft 1.6.4, with everything that Mojang publishes already downloaded.
        let index = br#"{"objects":{}}"#;
        write(paths.assets_dir().join("indexes/legacy.json"), index);
        write(paths.versions_dir().join("1.6.4/1.6.4.jar"), b"jar!");
        let mut vanilla_libs = Vec::new();
        for (name, folder) in [
            (
                "org.lwjgl.lwjgl:lwjgl-platform:2.9.0",
                "org/lwjgl/lwjgl/lwjgl-platform/2.9.0/lwjgl-platform-2.9.0",
            ),
            (
                "net.java.jinput:jinput-platform:2.0.5",
                "net/java/jinput/jinput-platform/2.0.5/jinput-platform-2.0.5",
            ),
        ] {
            let mut classifiers = serde_json::Map::new();
            for os in ["linux", "windows", "osx"] {
                let path = format!("{folder}-natives-{os}.jar");
                write(paths.libraries_dir().join(&path), &native);
                classifiers.insert(
                    format!("natives-{os}"),
                    serde_json::json!({"path": path, "url": url, "sha1": sha1_hex(&native), "size": native.len()}),
                );
            }
            vanilla_libs.push(serde_json::json!({
                "name": name, "natives": names, "extract": {"exclude": ["META-INF/"]},
                "downloads": {"classifiers": classifiers},
            }));
        }
        let vanilla = serde_json::json!({
            "id": "1.6.4",
            "downloads": {"client": {"url": url, "sha1": sha1_hex(b"jar!"), "size": 4}},
            "assetIndex": {"id": "legacy", "url": url, "sha1": sha1_hex(index), "size": index.len()},
            "libraries": vanilla_libs,
        });
        write(
            paths.versions_dir().join("1.6.4/1.6.4.json"),
            &serde_json::to_vec(&vanilla).unwrap(),
        );
        core.install_version("1.6.4", Verify::Size)
            .await
            .expect("vanilla is complete");

        let profile = serde_json::json!({
            "install": {
                "path": "net.minecraftforge:minecraftforge:9.11.1.1345",
                "filePath": "minecraftforge-universal-1.6.4-9.11.1.1345.jar",
                "minecraft": "1.6.4",
            },
            "versionInfo": {
                "id": "1.6.4-Forge9.11.1.1345",
                "type": "release",
                "minecraftArguments": "--username ${auth_player_name} --tweakClass cpw.mods.fml.common.launcher.FMLTweaker",
                "mainClass": "net.minecraft.launchwrapper.Launch",
                "libraries": [
                    {"name": "net.minecraftforge:minecraftforge:9.11.1.1345",
                     "url": "http://files.minecraftforge.net/maven/"},
                    {"name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.0",
                     "natives": names, "extract": {"exclude": ["META-INF/"]}},
                    {"name": "net.java.jinput:jinput-platform:2.0.5",
                     "natives": names, "extract": {"exclude": ["META-INF/"]}},
                ],
            },
        });
        let src = Source::new(Flavor::Forge, "1.6.4").unwrap();
        let full = "1.6.4-9.11.1.1345";
        let jar = paths.installers_dir().join(src.installer_name(full));
        write(
            jar.clone(),
            &zip_bytes(&[
                (
                    "install_profile.json",
                    &serde_json::to_vec(&profile).unwrap(),
                ),
                (
                    "minecraftforge-universal-1.6.4-9.11.1.1345.jar",
                    b"universal",
                ),
            ]),
        );
        let id = install(
            &core,
            Flavor::Forge,
            "1.6.4",
            "9.11.1.1345",
            Path::new("/no/existe/java"),
        )
        .await
        .unwrap();

        let installed = core
            .install_version(&id, Verify::Size)
            .await
            .expect("every published file is on disk");
        assert!(installed.natives_dir.join("nativo.so").is_file());
        assert!(
            installed.classpath.iter().all(|p| p.is_file()),
            "{:?}",
            installed.classpath
        );
    }

    #[tokio::test]
    async fn librerias_generadas_que_faltan() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        assert_eq!(missing_generated(&core, "x-1").await.unwrap(), None);
        let json = r#"{"id":"x-1","inheritsFrom":"1.20.1","libraries":[
            {"name":"net.minecraftforge:forge:1.20.1-47.3.0:client",
             "downloads":{"artifact":{"path":"net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-client.jar","url":"","sha1":"","size":1}}},
            {"name":"org.ow2.asm:asm:9.5",
             "downloads":{"artifact":{"path":"org/ow2/asm/asm/9.5/asm-9.5.jar","url":"https://x/asm.jar"}}}]}"#;
        core.save_version_json(json.as_bytes()).await.unwrap();
        assert_eq!(
            missing_generated(&core, "x-1").await.unwrap().unwrap(),
            ["net.minecraftforge:forge:1.20.1-47.3.0:client"]
        );
        let generated = core
            .paths()
            .libraries_dir()
            .join("net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-client.jar");
        std::fs::create_dir_all(generated.parent().unwrap()).unwrap();
        // A power cut can leave it empty: the installer does not flush what it writes.
        std::fs::write(&generated, b"").unwrap();
        assert_eq!(
            missing_generated(&core, "x-1").await.unwrap().unwrap(),
            ["net.minecraftforge:forge:1.20.1-47.3.0:client"],
            "an empty library passes for a good one"
        );
        std::fs::write(&generated, b"x").unwrap();
        assert!(
            missing_generated(&core, "x-1")
                .await
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }

    /// The installer writes the version JSON first and the patched client at the end. If it is
    /// cut in between (no network, closed, out of time), the loader is not installed: the next
    /// launch runs it again instead of starting a game without its client.
    #[cfg(unix)]
    #[tokio::test]
    async fn una_instalacion_a_medias_se_repite() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        let write = |path: PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let src = Source::new(Flavor::NeoForge, "1.21.1").unwrap();
        let installer = core
            .paths()
            .installers_dir()
            .join(src.installer_name("21.1.77"));
        let id = "neoforge-21.1.77";
        let version = format!(r#"{{"id":"{id}","inheritsFrom":"1.21.1","libraries":[]}}"#);
        write(
            installer.clone(),
            &zip_bytes(&[("version.json", version.as_bytes())]),
        );
        let vanilla = core.paths().versions_dir().join("1.21.1");
        write(
            vanilla.join("1.21.1.json"),
            br#"{"id":"1.21.1","downloads":{"client":{"url":"http://sin-red.invalid/c.jar","size":4}}}"#,
        );
        write(vanilla.join("1.21.1.jar"), b"jar!");
        let manifest = serde_json::json!({
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [{"id": "1.21.1", "type": "release", "url": "http://sin-red.invalid/v"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;

        // Fake installer: it fails after its first step until there is a "network".
        let java = dir.path().join("java");
        let network = dir.path().join("red");
        let runs = dir.path().join("veces");
        write(
            java.clone(),
            format!(
                "#!/bin/sh\necho x >> '{}'\nmkdir -p \"$4/versions/{id}\"\n\
                 echo '{version}' > \"$4/versions/{id}/{id}.json\"\ntest -e '{}'\n",
                runs.display(),
                network.display()
            )
            .as_bytes(),
        );
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        let install = async || {
            for _ in 0..40 {
                match install_from_jar(&core, &src, "21.1.77", &installer, &java).await {
                    // ETXTBSY: another test has forked with the file open for writing.
                    Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                        tokio::time::sleep(Duration::from_millis(25)).await
                    }
                    result => return result,
                }
            }
            panic!("java ocupado")
        };
        let installed = async || {
            installed_id(&core, Flavor::NeoForge, "1.21.1", "21.1.77")
                .await
                .unwrap()
        };
        let count = || std::fs::read_to_string(&runs).unwrap().lines().count();

        install().await.unwrap_err();
        assert_eq!(installed().await, None);
        install().await.unwrap_err();
        assert_eq!(count(), 2);

        write(network, b"");
        assert_eq!(install().await.unwrap(), id);
        assert_eq!(installed().await.as_deref(), Some(id));
        // Finished: it is not run again.
        assert_eq!(install().await.unwrap(), id);
        assert_eq!(count(), 3);
    }

    /// The installer downloads the libraries of the loader on its own. When the connection drops
    /// meanwhile, the error is one of the download, not "Some input is not valid.": nobody entered
    /// anything.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_installer_without_network_does_not_blame_the_input() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        let write = |path: PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let src = Source::new(Flavor::NeoForge, "1.21.1").unwrap();
        let installer = core
            .paths()
            .installers_dir()
            .join(src.installer_name("21.1.77"));
        let version = r#"{"id":"neoforge-21.1.77","inheritsFrom":"1.21.1","libraries":[]}"#;
        write(
            installer.clone(),
            &zip_bytes(&[("version.json", version.as_bytes())]),
        );
        let vanilla = core.paths().versions_dir().join("1.21.1");
        write(
            vanilla.join("1.21.1.json"),
            br#"{"id":"1.21.1","downloads":{"client":{"url":"http://no-network.invalid/c.jar","size":4}}}"#,
        );
        write(vanilla.join("1.21.1.jar"), b"jar!");
        let manifest = serde_json::json!({
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [{"id": "1.21.1", "type": "release", "url": "http://no-network.invalid/v"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;
        let java = dir.path().join("java");
        write(
            java.clone(),
            b"#!/bin/sh\n\
              echo 'Downloading library from https://maven.neoforged.net/releases/a/b/1/b-1.jar'\n\
              echo 'java.net.UnknownHostException: maven.neoforged.net'\n\
              echo 'These libraries failed to download. Try again.'\n\
              echo 'a:b:1'\n\
              echo 'There was an error during installation'\n\
              exit 1\n",
        );
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut tries = 0;
        let err = loop {
            match install_from_jar(&core, &src, "21.1.77", &installer, &java).await {
                // ETXTBSY: another test has forked with the file open for writing.
                Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                    tries += 1;
                    assert!(tries < 40, "java busy");
                    tokio::time::sleep(Duration::from_millis(25)).await
                }
                result => break result.unwrap_err(),
            }
        };
        assert!(err.to_string().contains("UnknownHostException"), "{err}");
        assert_eq!(err.kind(), "network", "{err}");
        assert_eq!(err.cause(), Some("interrupted"), "{err}");
    }

    #[test]
    fn only_a_lost_connection_is_taken_as_one() {
        let libraries = "These libraries failed to download. Try again.\na:b:1";
        for (output, expected) in [
            (
                format!("java.net.SocketException: Connection reset\n{libraries}"),
                true,
            ),
            (
                "Failed to run processor: java.net.UnknownHostException:piston-meta.mojang.com"
                    .into(),
                true,
            ),
            // Closed by the other side during the handshake.
            (
                format!(
                    "javax.net.ssl.SSLHandshakeException: Remote host terminated the handshake\n\
                     Caused by: java.io.EOFException: SSL peer shut down incorrectly\n{libraries}"
                ),
                true,
            ),
            (
                "Failed to run processor: javax.net.ssl.SSLHandshakeException:Remote host \
                 terminated the handshake"
                    .into(),
                true,
            ),
            // A certificate that is not accepted: trying again gives the same.
            (
                format!(
                    "javax.net.ssl.SSLHandshakeException: PKIX path building failed\n{libraries}"
                ),
                false,
            ),
            // A full disk.
            (
                format!("java.io.IOException: No space left on device\n{libraries}"),
                false,
            ),
            // It went on without the mirrors, and a step failed later.
            (
                "java.net.ConnectException: Connection refused\n\
                 Failed to run processor: java.lang.OutOfMemoryError"
                    .into(),
                false,
            ),
        ] {
            assert_eq!(lost_connection(&output), expected, "{output}");
        }
    }

    const OLD_ID: &str = "1.7.10-Forge10.13.4.1614-1.7.10";

    /// A fake Maven with the old installer of `OLD_ID`. Returns where it is saved and its bytes.
    async fn old_installer(core: &Core, server: &wiremock::MockServer) -> (PathBuf, Vec<u8>) {
        use sha1::{Digest, Sha1};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        maven_de_prueba(&server.uri());
        let jar = zip_bytes(&[
            ("install_profile.json", LEGACY_PROFILE.as_bytes()),
            (
                "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar",
                b"contenido del universal",
            ),
        ]);
        let src = Source::new(Flavor::Forge, "1.7.10").unwrap();
        let full = src.full_version("10.13.4.1614-1.7.10");
        let url = src.installer_url(&full);
        let route = url.strip_prefix(&server.uri()).unwrap();
        let sha1 = hex::encode(Sha1::digest(&jar)).into_bytes();
        for (route, body) in [
            (format!("{route}.sha1"), sha1),
            (route.to_owned(), jar.clone()),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
                .mount(server)
                .await;
        }
        let dir = core.paths().installers_dir();
        (dir.join(src.installer_name(&full)), jar)
    }

    /// What `prepare_loader` does with the old installer: is it installed? If not, install it.
    async fn prepare_old(core: &Core) -> Result<String> {
        let (mc, version) = ("1.7.10", "10.13.4.1614-1.7.10");
        match installed_id(core, Flavor::Forge, mc, version).await? {
            Some(id) => Ok(id),
            None => install(core, Flavor::Forge, mc, version, Path::new("/no/java")).await,
        }
    }

    /// The installer jar is not flushed when it is downloaded: a power cut can leave it empty with
    /// the loader already installed. It is downloaded again, instead of failing on every launch
    /// until someone deletes the file by hand.
    #[tokio::test]
    async fn a_damaged_installer_is_downloaded_again() {
        let server = wiremock::MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        let (installer, jar) = old_installer(&core, &server).await;
        assert_eq!(prepare_old(&core).await.unwrap(), OLD_ID);

        for damaged in [&b""[..], &jar[..jar.len() / 2]] {
            std::fs::write(&installer, damaged).unwrap();
            let r = prepare_old(&core).await;
            assert!(r.is_ok(), "{} bytes: {}", damaged.len(), r.unwrap_err());
            assert_eq!(std::fs::read(&installer).unwrap(), jar);
        }
    }

    /// The version JSON that the installer left was cut: it is installed again.
    #[tokio::test]
    async fn a_cut_profile_is_installed_again() {
        let server = wiremock::MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        old_installer(&core, &server).await;
        assert_eq!(prepare_old(&core).await.unwrap(), OLD_ID);
        let versions = core.paths().versions_dir();
        let profile = versions.join(OLD_ID).join(format!("{OLD_ID}.json"));
        let good = std::fs::read(&profile).unwrap();

        for cut in [&b""[..], &good[..good.len() / 2]] {
            std::fs::write(&profile, cut).unwrap();
            let r = prepare_old(&core).await;
            assert!(r.is_ok(), "{} bytes: {}", cut.len(), r.unwrap_err());
            assert_eq!(std::fs::read(&profile).unwrap(), good);
        }
    }

    /// The Maven has no old Forge jar without "-universal", so a lost or empty one cannot be
    /// downloaded with the other libraries: it is taken again from the installer.
    #[tokio::test]
    async fn a_lost_universal_jar_is_placed_again() {
        let server = wiremock::MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        old_installer(&core, &server).await;
        assert_eq!(prepare_old(&core).await.unwrap(), OLD_ID);
        let universal = core.paths().libraries_dir().join(
            "net/minecraftforge/forge/1.7.10-10.13.4.1614-1.7.10/forge-1.7.10-10.13.4.1614-1.7.10.jar",
        );
        let good = std::fs::read(&universal).unwrap();

        for empty in [false, true] {
            if empty {
                std::fs::write(&universal, b"").unwrap();
            } else {
                std::fs::remove_file(&universal).unwrap();
            }
            assert_eq!(prepare_old(&core).await.unwrap(), OLD_ID);
            let now = std::fs::read(&universal).ok();
            assert_eq!(now.as_ref(), Some(&good), "empty: {empty}");
        }
    }

    /// Two Shard processes (the app and the CLI) launch the same new NeoForge at once: the second
    /// waits for the first and finds it done. If both ran the installer, one would read the
    /// version while the other writes it again.
    #[cfg(unix)]
    #[tokio::test]
    async fn two_processes_installing_the_same_loader_both_finish() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        let otro = crate::testutil::core_un_intento(dir.path(), false).await;
        let write = |path: PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let src = Source::new(Flavor::NeoForge, "1.21.1").unwrap();
        let installer = core
            .paths()
            .installers_dir()
            .join(src.installer_name("21.1.77"));
        let id = "neoforge-21.1.77";
        let version = format!(r#"{{"id":"{id}","inheritsFrom":"1.21.1","libraries":[]}}"#);
        write(
            installer.clone(),
            &zip_bytes(&[("version.json", version.as_bytes())]),
        );
        let vanilla = core.paths().versions_dir().join("1.21.1");
        write(
            vanilla.join("1.21.1.json"),
            br#"{"id":"1.21.1","downloads":{"client":{"url":"http://sin-red.invalid/c.jar","size":4}}}"#,
        );
        write(vanilla.join("1.21.1.jar"), b"jar!");
        let manifest = serde_json::json!({
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [{"id": "1.21.1", "type": "release", "url": "http://sin-red.invalid/v"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;
        // Fake installer. A second one empties the version that the first has just written, and
        // takes a while to write it; the first ends then. Alone, it ends after a second.
        let java = dir.path().join("java");
        write(
            java.clone(),
            format!(
                "#!/bin/sh\ncd \"$4\"\njson=versions/{id}/{id}.json\nmkdir -p versions/{id}\n\
                 if mkdir first 2>/dev/null; then\n\
                 echo '{version}' > $json\ntouch written\n\
                 for i in 1 2 3 4 5 6 7 8 9 10; do\n\
                 test -z \"$1\" -o -e second || sleep 0.1\ndone\n\
                 else\n\
                 while ! test -e written; do sleep 0.01; done\n\
                 : > $json\ntouch second\nsleep 1\necho '{version}' > $json\n\
                 fi\n"
            )
            .as_bytes(),
        );
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir(dir.path().join("prueba")).unwrap();
        // ETXTBSY: wait until no other test has the script open for writing.
        while std::process::Command::new(&java)
            .args(["", "", "", dir.path().join("prueba").to_str().unwrap()])
            .status()
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let (a, b) = tokio::join!(
            install_from_jar(&core, &src, "21.1.77", &installer, &java),
            install_from_jar(&otro, &src, "21.1.77", &installer, &java),
        );
        assert_eq!(
            (a.as_deref().ok(), b.as_deref().ok()),
            (Some(id), Some(id)),
            "{a:?} {b:?}"
        );
        assert!(!core.paths().root().join("second").exists(), "it ran twice");
    }

    #[cfg(unix)]
    const KILLED_SHARD: &str = "SHARD_TEST_KILLED_WHILE_INSTALLING";

    /// A script with a time limit, or an AI app that closes `shard mcp`, kills Shard while the
    /// installer works, and Play is pressed again at once: the new install does not run beside
    /// the installer of the killed one.
    #[cfg(unix)]
    #[tokio::test]
    async fn play_again_after_a_kill_does_not_meet_the_first_installer() {
        use std::os::unix::fs::PermissionsExt;
        let src = Source::new(Flavor::NeoForge, "1.21.1").unwrap();
        let id = "neoforge-21.1.77";
        // Not a test: the Shard that is killed.
        if let Some(dir) = std::env::var_os(KILLED_SHARD) {
            let dir = Path::new(&dir);
            let core = crate::testutil::core_un_intento(dir, false).await;
            let installers = core.paths().installers_dir();
            let installer = installers.join(src.installer_name("21.1.77"));
            let _ = install_from_jar(&core, &src, "21.1.77", &installer, &dir.join("java")).await;
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        let write = |path: PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let installers = core.paths().installers_dir();
        let installer = installers.join(src.installer_name("21.1.77"));
        let version = format!(r#"{{"id":"{id}","inheritsFrom":"1.21.1","libraries":[]}}"#);
        write(
            installer.clone(),
            &zip_bytes(&[("version.json", version.as_bytes())]),
        );
        let vanilla = core.paths().versions_dir().join("1.21.1");
        write(
            vanilla.join("1.21.1.json"),
            br#"{"id":"1.21.1","downloads":{"client":{"url":"http://no-network.invalid/c.jar","size":4}}}"#,
        );
        write(vanilla.join("1.21.1.jar"), b"jar!");
        let manifest = serde_json::json!({
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [{"id": "1.21.1", "type": "release", "url": "http://no-network.invalid/v"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;
        // Fake installer. Like the official one, it keeps a sound library, deletes a bad one to
        // download it again (1 s), checks it afterwards and stops if it is not sound.
        let java = dir.path().join("java");
        write(
            java.clone(),
            format!(
                "#!/bin/sh\ncd \"$4\" || exit 1\nmkdir -p libraries versions/{id}\n\
                 lib=libraries/shared.jar\nsound() {{ test \"$(cat $lib 2>/dev/null)\" = 'whole library'; }}\n\
                 if ! sound; then\nrm -f $lib\n\
                 {{ printf 'whole '; sleep 1; printf library; }} > $lib\n\
                 if ! sound; then\nrm -f $lib\necho 'Checksums did not match'\nexit 1\nfi\nfi\n\
                 echo '{version}' > versions/{id}/{id}.json\n"
            )
            .as_bytes(),
        );
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        // ETXTBSY: wait until no other test has the script open for writing.
        while std::process::Command::new(&java)
            .args(["", "", "", "/no/such/folder"])
            .stderr(std::process::Stdio::null())
            .status()
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let mut shard = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "loader::forge::tests::play_again_after_a_kill_does_not_meet_the_first_installer",
            ])
            .env(KILLED_SHARD, dir.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let library = core.paths().root().join("libraries/shared.jar");
        while !library.exists() {
            assert!(shard.try_wait().unwrap().is_none(), "it did not install");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        shard.kill().unwrap();
        shard.wait().unwrap();

        let again = install_from_jar(&core, &src, "21.1.77", &installer, &java).await;
        assert_eq!(again.as_deref().ok(), Some(id), "{again:?}");
    }

    /// The installer of a killed Shard is stuck and never ends. The next installs wait for it as
    /// long as a slow one may take (11 minutes here) and go on without it. For a Shard that is still
    /// open they wait as long as it takes: it stops its installer itself. The clock is simulated.
    #[tokio::test(start_paused = true)]
    async fn an_installer_left_stuck_does_not_block_the_next_installs() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let jar = dir.path().join("installer.jar");
        let zip = zip_bytes(&[
            ("install_profile.json", LEGACY_PROFILE.as_bytes()),
            ("forge-1.7.10-10.13.4.1614-1.7.10-universal.jar", b"jar"),
        ]);
        std::fs::write(&jar, zip).unwrap();
        let src = Source::new(Flavor::Forge, "1.7.10").unwrap();
        let full = "1.7.10-10.13.4.1614-1.7.10";
        let _stuck = take_turn(core.paths().root(), "loader", None)
            .await
            .unwrap();
        let install = async |minutes: u64| {
            let install = install_from_jar(&core, &src, full, &jar, Path::new("/no/java"));
            tokio::time::timeout(Duration::from_secs(minutes * 60), install).await
        };
        assert!(install(11).await.is_err(), "it may only be slow");
        let open = take_turn(core.paths().root(), "loader-shard", None).await;
        assert!(install(61).await.is_err(), "it did not wait for the other");
        drop(open);
        let installed = install(61).await.expect("it waits for ever");
        assert_eq!(installed.unwrap(), OLD_ID);
    }

    /// On a slow connection the installer takes 11 minutes, with a new library every 30 s: it is
    /// left to finish. The clock is simulated: it moves 30 s for each line of the installer.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_installer_that_keeps_downloading_is_not_stopped() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        let write = |path: PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let src = Source::new(Flavor::NeoForge, "1.21.1").unwrap();
        let installer = core
            .paths()
            .installers_dir()
            .join(src.installer_name("21.1.77"));
        let id = "neoforge-21.1.77";
        let version = format!(r#"{{"id":"{id}","inheritsFrom":"1.21.1","libraries":[]}}"#);
        write(
            installer.clone(),
            &zip_bytes(&[("version.json", version.as_bytes())]),
        );
        let vanilla = core.paths().versions_dir().join("1.21.1");
        write(
            vanilla.join("1.21.1.json"),
            br#"{"id":"1.21.1","downloads":{"client":{"url":"http://no-network.invalid/c.jar","size":4}}}"#,
        );
        write(vanilla.join("1.21.1.jar"), b"jar!");
        let manifest = serde_json::json!({
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [{"id": "1.21.1", "type": "release", "url": "http://no-network.invalid/v"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;
        const LIBRARIES: u32 = 22;
        let java = dir.path().join("java");
        write(
            java.clone(),
            format!(
                "#!/bin/sh\ncd \"$4\" || exit 1\nmkdir -p libraries versions/{id}\ni=1\n\
                 while test $i -le {LIBRARIES}; do\n\
                 echo \"Downloading library $i\"\necho lib > libraries/$i.jar\n\
                 while ! test -e next-$i; do sleep 0.01; done\ni=$((i+1))\ndone\n\
                 echo '{version}' > versions/{id}/{id}.json\n"
            )
            .as_bytes(),
        );
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();

        let _clock = crate::testutil::clock_by_hand();
        let root = core.paths().root().to_path_buf();
        let install = install_from_jar(&core, &src, "21.1.77", &installer, &java);
        let network = async {
            for i in 1..=LIBRARIES {
                while !root.join(format!("libraries/{i}.jar")).exists() {
                    std::thread::sleep(Duration::from_millis(2));
                    tokio::task::yield_now().await;
                }
                tokio::time::advance(Duration::from_secs(30)).await;
                std::fs::write(root.join(format!("next-{i}")), b"").unwrap();
            }
            std::future::pending::<()>().await;
        };
        let r = tokio::select! {
            r = install => r,
            () = network => unreachable!(),
        };
        assert_eq!(r.unwrap(), id);
    }

    /// The last step of the official installer reads `launcher_profiles.json` and writes it over,
    /// without flushing it. One that a power cut left empty or cut would make every later install
    /// fail, so it is written again; a sound one stays.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cut_launcher_profiles_does_not_stop_the_installs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        let write = |path: PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let src = Source::new(Flavor::NeoForge, "1.21.1").unwrap();
        let vanilla = core.paths().versions_dir().join("1.21.1");
        write(
            vanilla.join("1.21.1.json"),
            br#"{"id":"1.21.1","downloads":{"client":{"url":"http://no-network.invalid/c.jar","size":4}}}"#,
        );
        write(vanilla.join("1.21.1.jar"), b"jar!");
        let manifest = serde_json::json!({
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [{"id": "1.21.1", "type": "release", "url": "http://no-network.invalid/v"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;
        // Fake installer: like the official one (`injectProfile`), it ends by reading the file as
        // a JSON object and writing it over.
        let java = dir.path().join("java");
        write(
            java.clone(),
            b"#!/bin/sh\ncd \"$4\" || exit 1\n\
              id=neoforge-$(basename \"$2\" -installer.jar | sed 's/^neoforge-//')\n\
              mkdir -p versions/$id\n\
              echo \"{\\\"id\\\":\\\"$id\\\",\\\"inheritsFrom\\\":\\\"1.21.1\\\",\\\"libraries\\\":[]}\" > versions/$id/$id.json\n\
              old=$(cat launcher_profiles.json) || exit 1\n\
              case \"$old\" in '{'*'}') ;; *) echo 'IllegalStateException: Not a JSON Object'; exit 1;; esac\n\
              echo \"$old\" > launcher_profiles.json\n",
        );
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        let install = async |version: &str| {
            let id = format!("neoforge-{version}");
            let installer = core
                .paths()
                .installers_dir()
                .join(src.installer_name(version));
            let json = format!(r#"{{"id":"{id}","inheritsFrom":"1.21.1","libraries":[]}}"#);
            write(
                installer.clone(),
                &zip_bytes(&[("version.json", json.as_bytes())]),
            );
            for _ in 0..40 {
                match install_from_jar(&core, &src, version, &installer, &java).await {
                    // ETXTBSY: another test has forked with the file open for writing.
                    Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                        tokio::time::sleep(Duration::from_millis(25)).await
                    }
                    result => return result,
                }
            }
            panic!("java is busy")
        };
        assert_eq!(install("21.1.77").await.unwrap(), "neoforge-21.1.77");

        let profiles = core.paths().root().join("launcher_profiles.json");
        let whole = std::fs::read(&profiles).unwrap();
        for (left, version) in [(&whole[..0], "21.1.78"), (&whole[..40], "21.1.79")] {
            std::fs::write(&profiles, left).unwrap();
            let installed = install(version).await;
            assert_eq!(
                installed.as_deref().ok(),
                Some(format!("neoforge-{version}").as_str()),
                "{} bytes left: {installed:?}",
                left.len()
            );
        }

        let sound = "{\"profiles\":{\"forge\":{}}}\n";
        std::fs::write(&profiles, sound).unwrap();
        install("21.1.80").await.unwrap();
        assert_eq!(std::fs::read_to_string(&profiles).unwrap(), sound);
    }

    /// The official installer downloads Maven libraries on its own, outside the HTTP
    /// client: with `offline` it is never launched, even if the generated libraries are
    /// missing and everything else is on disk.
    #[tokio::test]
    async fn offline_no_ejecuta_el_instalador() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let src = Source::new(Flavor::Forge, "1.20.1").unwrap();
        let full = src.full_version("47.3.0");
        let installers = core.paths().installers_dir();
        std::fs::create_dir_all(&installers).unwrap();
        std::fs::write(
            installers.join(src.installer_name(&full)),
            zip_bytes(&[("version.json", br#"{"id":"1.20.1-forge-47.3.0"}"#)]),
        )
        .unwrap();
        // Vanilla Minecraft already installed (JSON and jar).
        let vanilla = core.paths().versions_dir().join("1.20.1");
        std::fs::create_dir_all(&vanilla).unwrap();
        std::fs::write(
            vanilla.join("1.20.1.json"),
            r#"{"id":"1.20.1","downloads":{"client":{"url":"https://x/client.jar","sha1":"","size":4}}}"#,
        )
        .unwrap();
        std::fs::write(vanilla.join("1.20.1.jar"), b"jar!").unwrap();

        // Fake Java: if it ever ran, it leaves a marker. It can only be created on Unix; on
        // Windows the test only checks the error variant.
        let marker = dir.path().join("java-lanzado");
        let java = dir.path().join("java");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&java, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
            std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let err = install(&core, Flavor::Forge, "1.20.1", "47.3.0", &java)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Offline { .. }), "{err:?}");
        assert!(!marker.exists(), "se ejecutó el instalador con offline");
    }

    /// A Forge 1.20.1-47.2.0 as its installer carries it: a library inside, a generated one
    /// that only the processors know and data files. `patched` is the SHA-1 the profile asks for.
    #[cfg(unix)]
    fn instalador_sin_opcion(core: &Core, patched: &str) -> PathBuf {
        let profile = serde_json::json!({
            "spec": 1,
            "minecraft": "1.20.1",
            "json": "/version.json",
            "data": {
                "BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"},
                "PATCHED": {
                    "client": "[net.minecraftforge:forge:1.20.1-47.2.0:client]",
                    "server": "[net.minecraftforge:forge:1.20.1-47.2.0:server]",
                },
                "PATCHED_SHA": {"client": format!("'{patched}'"), "server": "'no'"},
            },
            "processors": [
                {"sides": ["server"], "jar": "a:no-esta:1", "args": []},
                {
                    "jar": "a:parches:1:fatjar",
                    "classpath": ["a:dependencia:1"],
                    "args": ["--clean", "{MINECRAFT_JAR}", "--apply", "{BINPATCH}",
                             "--output", "{PATCHED}"],
                    "outputs": {"{PATCHED}": "{PATCHED_SHA}"},
                },
            ],
            "libraries": [
                {"name": "a:parches:1:fatjar", "downloads": {"artifact": {
                    "path": "a/parches/1/parches-1-fatjar.jar", "url": ""}}},
                {"name": "a:dependencia:1", "downloads": {"artifact": {
                    "path": "a/dependencia/1/dependencia-1.jar", "url": ""}}},
            ],
        });
        let tool = zip_bytes(&[("META-INF/MANIFEST.MF", b"Main-Class: a.parches.Consola\r\n")]);
        let src = Source::new(Flavor::Forge, "1.20.1").unwrap();
        let jar = core
            .paths()
            .installers_dir()
            .join(src.installer_name("1.20.1-47.2.0"));
        std::fs::create_dir_all(jar.parent().unwrap()).unwrap();
        std::fs::write(
            &jar,
            zip_bytes(&[
                (
                    "install_profile.json",
                    &serde_json::to_vec(&profile).unwrap(),
                ),
                (
                    "version.json",
                    br#"{"id":"1.20.1-forge-47.2.0","inheritsFrom":"1.20.1","libraries":[]}"#,
                ),
                ("maven/a/parches/1/parches-1-fatjar.jar", &tool),
                ("maven/a/dependencia/1/dependencia-1.jar", b"dependencia"),
                ("data/client.lzma", b"parches"),
            ]),
        )
        .unwrap();
        jar
    }

    /// Java that answers like those installers and, for a processor, joins the Minecraft jar
    /// and the patches in the output.
    #[cfg(unix)]
    const JAVA_SIN_OPCION: &str = r#"#!/bin/sh
readlink /proc/self/fd/0 >> "$0.stdin"
if [ "$1" = -jar ]; then
  echo 'Exception in thread "main" joptsimple.UnrecognizedOptionException: installClient is not a recognized option'
  exit 1
fi
case "$1 $2 $3" in "-cp "*parches-1-fatjar.jar:*dependencia-1.jar" a.parches.Consola") ;; *) exit 9 ;; esac
mkdir -p "$(dirname "$9")"
cat "$5" "$7" > "$9"
"#;

    #[cfg(unix)]
    async fn instala_sin_opcion(core: &Core, dir: &Path, patched: &str) -> Result<String> {
        instala_con_java(core, dir, patched, JAVA_SIN_OPCION).await
    }

    #[cfg(unix)]
    async fn instala_con_java(
        core: &Core,
        dir: &Path,
        patched: &str,
        script: &str,
    ) -> Result<String> {
        use std::os::unix::fs::PermissionsExt;
        let installer = instalador_sin_opcion(core, patched);
        let vanilla = core.paths().versions_dir().join("1.20.1");
        std::fs::create_dir_all(&vanilla).unwrap();
        std::fs::write(
            vanilla.join("1.20.1.json"),
            r#"{"id":"1.20.1","downloads":{"client":{"url":"http://sin-red.invalid/c.jar","size":4}}}"#,
        )
        .unwrap();
        std::fs::write(vanilla.join("1.20.1.jar"), b"jar!").unwrap();
        let manifest = serde_json::json!({
            "latest": {"release": "1.20.1", "snapshot": "1.20.1"},
            "versions": [{"id": "1.20.1", "type": "release", "url": "http://sin-red.invalid/v"}],
        });
        core.http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;
        let java = dir.join("java");
        std::fs::write(&java, script).unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        let src = Source::new(Flavor::Forge, "1.20.1").unwrap();
        for _ in 0..40 {
            match install_from_jar(core, &src, "1.20.1-47.2.0", &installer, &java).await {
                // ETXTBSY: another test has forked with the file open for writing.
                Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                    tokio::time::sleep(Duration::from_millis(25)).await
                }
                result => return result,
            }
        }
        panic!("java ocupado")
    }

    /// Installers from the end of 2018 to the start of 2024 (Forge 1.12.2 to 1.20.4) have no
    /// `--installClient`: the client is installed all the same.
    #[cfg(unix)]
    #[tokio::test]
    async fn instalador_sin_la_opcion_de_cliente() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        let id = instala_sin_opcion(&core, dir.path(), &sha1_hex(b"jar!parches"))
            .await
            .unwrap();
        assert_eq!(id, "1.20.1-forge-47.2.0");
        let patched = core
            .paths()
            .libraries_dir()
            .join("net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-client.jar");
        assert_eq!(std::fs::read(&patched).unwrap(), b"jar!parches");
        let installed = installed_id(&core, Flavor::Forge, "1.20.1", "47.2.0").await;
        assert_eq!(installed.unwrap(), Some(id));
        let left: Vec<_> = std::fs::read_dir(core.paths().installers_dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".work"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// The installer and its steps keep the turn too: if Shard is killed, nobody else installs
    /// until they end.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_installer_and_its_steps_keep_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        instala_sin_opcion(&core, dir.path(), &sha1_hex(b"jar!parches"))
            .await
            .unwrap();
        let stdin = std::fs::read_to_string(dir.path().join("java.stdin")).unwrap();
        let stdin: Vec<&str> = stdin.lines().collect();
        assert!(stdin.len() >= 2, "{stdin:?}");
        assert!(
            stdin.iter().all(|f| f.ends_with("/locks/loader.lock")),
            "{stdin:?}"
        );
    }

    /// Two instances with different Forge builds, 1.20.1-47.2.0 and the one of `other`, played one
    /// after the other. Both installers write the same file in `libraries/`, as they do with their
    /// tools and, for one Minecraft, with the client. The second one is asked for on `second` while
    /// the first is still writing that file.
    #[cfg(unix)]
    async fn two_forge_builds_at_once(core: &Core, second: &Core, dir: &Path, other: (&str, &str)) {
        use std::os::unix::fs::PermissionsExt;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        const SLIM: &str =
            "net/minecraft/client/1.20.1-20230612.114412/client-1.20.1-20230612.114412-slim.jar";
        let content: String = (10..20).map(|i| format!("part {i}\n")).collect();
        let server = MockServer::start().await;
        maven_de_prueba(&server.uri());
        for (mc, build) in [("1.20.1", "47.2.0"), other] {
            let src = Source::new(Flavor::Forge, mc).unwrap();
            let full = src.full_version(build);
            let profile = serde_json::json!({
                "spec": 1,
                "minecraft": mc,
                "json": "/version.json",
                "data": {
                    "MC_SLIM": {
                        "client": "[net.minecraft:client:1.20.1-20230612.114412:slim]",
                        "server": "[net.minecraft:server:1.20.1-20230612.114412:slim]",
                    },
                    "MC_SLIM_SHA": {
                        "client": format!("'{}'", sha1_hex(content.as_bytes())),
                        "server": "'no'",
                    },
                },
                "processors": [{
                    "jar": "net.minecraftforge:jarsplitter:1.1.4",
                    "args": ["--input", "{MINECRAFT_JAR}", "--slim", "{MC_SLIM}"],
                    "outputs": {"{MC_SLIM}": "{MC_SLIM_SHA}"},
                }],
                "libraries": [{
                    "name": "net.minecraftforge:jarsplitter:1.1.4",
                    "downloads": {"artifact": {
                        "path": "net/minecraftforge/jarsplitter/1.1.4/jarsplitter-1.1.4.jar",
                        "url": "",
                    }},
                }],
            });
            let version =
                format!(r#"{{"id":"{mc}-forge-{build}","inheritsFrom":"{mc}","libraries":[]}}"#);
            let tool = zip_bytes(&[("META-INF/MANIFEST.MF", b"Main-Class: a.Splitter\r\n")]);
            let jar = zip_bytes(&[
                (
                    "install_profile.json",
                    &serde_json::to_vec(&profile).unwrap(),
                ),
                ("version.json", version.as_bytes()),
                (
                    "maven/net/minecraftforge/jarsplitter/1.1.4/jarsplitter-1.1.4.jar",
                    &tool,
                ),
            ]);
            let url = src.installer_url(&full);
            let route = url.strip_prefix(&server.uri()).unwrap();
            for (route, body) in [
                (format!("{route}.sha1"), sha1_hex(&jar).into_bytes()),
                (route.to_owned(), jar),
            ] {
                Mock::given(method("GET"))
                    .and(path(route))
                    .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
                    .mount(&server)
                    .await;
            }
        }

        // Both Minecraft versions, already installed.
        for mc in ["1.20.1", other.0] {
            let vanilla = core.paths().versions_dir().join(mc);
            std::fs::create_dir_all(&vanilla).unwrap();
            std::fs::write(
                vanilla.join(format!("{mc}.json")),
                format!(
                    r#"{{"id":"{mc}","downloads":{{"client":{{"url":"http://sin-red.invalid/c.jar","size":4}}}}}}"#
                ),
            )
            .unwrap();
            std::fs::write(vanilla.join(format!("{mc}.jar")), b"jar!").unwrap();
        }
        let versions = ["1.20.1", other.0].map(
            |mc| serde_json::json!({"id": mc, "type": "release", "url": "http://sin-red.invalid/v"}),
        );
        let manifest = serde_json::json!({
            "latest": {"release": "1.20.1", "snapshot": "1.20.1"},
            "versions": versions,
        });
        for core in [core, second] {
            core.http()
                .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
                .await;
        }

        // Java: these installers have no `--installClient`, and the step writes its file bit by
        // bit during a second.
        let java = dir.join("java");
        std::fs::write(
            &java,
            r#"#!/bin/sh
if [ "$1" = -jar ]; then
  echo 'Exception in thread "main" joptsimple.UnrecognizedOptionException: installClient is not a recognized option'
  exit 1
fi
[ "$1" = -cp ] || exit 0
mkdir -p "$(dirname "$7")"
for i in 10 11 12 13 14 15 16 17 18 19; do echo "part $i"; sleep 0.1; done > "$7"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        // ETXTBSY: wait until no other test has the script open for writing.
        while std::process::Command::new(&java).status().is_err() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let slim = core.paths().libraries_dir().join(SLIM);
        let (a, b) = tokio::join!(
            install(core, Flavor::Forge, "1.20.1", "47.2.0", &java),
            async {
                let half = content.len() as u64 / 2;
                while std::fs::metadata(&slim).map_or(0, |m| m.len()) <= half {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                install(second, Flavor::Forge, other.0, other.1, &java).await
            },
        );
        let id = format!("{}-forge-{}", other.0, other.1);
        assert_eq!(
            (a.as_deref().ok(), b.as_deref().ok()),
            (Some("1.20.1-forge-47.2.0"), Some(id.as_str())),
            "{a:?} {b:?}"
        );
        assert_eq!(std::fs::read_to_string(&slim).unwrap(), content);
    }

    /// In one Shard they wait for each other also where the turns between processes do not work.
    #[cfg(unix)]
    #[tokio::test]
    async fn two_builds_of_forge_at_once_both_install() {
        for other in [("1.20.1", "47.2.20"), ("1.20.2", "48.1.0")] {
            let dir = tempfile::tempdir().unwrap();
            let core = core_un_intento(dir.path(), false).await;
            std::fs::write(core.paths().root().join("locks"), "not a folder").unwrap();
            two_forge_builds_at_once(&core, &core, dir.path(), other).await;
        }
    }

    /// And in two, the app and the CLI.
    #[cfg(unix)]
    #[tokio::test]
    async fn two_processes_installing_two_builds_of_forge_both_finish() {
        for other in [("1.20.1", "47.2.20"), ("1.20.2", "48.1.0")] {
            let dir = tempfile::tempdir().unwrap();
            let core = core_un_intento(dir.path(), false).await;
            let second = core_un_intento(dir.path(), false).await;
            two_forge_builds_at_once(&core, &second, dir.path(), other).await;
        }
    }

    /// Forge 1.17 to 1.20.3 have a step that downloads Mojang's mappings. Without a connection, the
    /// error does not blame the input either; one of an earlier step does not count.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_step_without_network_does_not_blame_the_input() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        let lost =
            "Exception in thread \"main\" java.net.UnknownHostException: piston-meta.mojang.com";
        for (before, step, kind) in [
            ("", lost, "network"),
            (lost, "java.lang.OutOfMemoryError", "invalid_input"),
        ] {
            let java = JAVA_SIN_OPCION
                .replace("  exit 1", &format!("  echo '{before}'\n  exit 1"))
                .replace("mkdir -p", &format!("echo '{step}'\nexit 1\nmkdir -p"));
            let err = instala_con_java(&core, dir.path(), "", &java)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("a:parches:1:fatjar"), "{err}");
            assert_eq!(err.kind(), kind, "{err}");
        }
    }

    /// A step that leaves a wrong file is an error, and the loader does not stay as installed.
    #[cfg(unix)]
    #[tokio::test]
    async fn un_paso_mal_hecho_no_deja_el_loader_instalado() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        let err = instala_sin_opcion(&core, dir.path(), &sha1_hex(b"otro"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("did not create a valid"), "{err}");
        let installed = installed_id(&core, Flavor::Forge, "1.20.1", "47.2.0").await;
        assert_eq!(installed.unwrap(), None);
    }

    /// `java -jar` before Java 25 cannot open a path that starts with `\\?\`.
    #[test]
    fn the_installer_gets_paths_that_java_can_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = absolute(&dir.path().join("installer.jar")).unwrap();
        assert!(path.is_absolute());
        assert!(!path.to_string_lossy().starts_with(r"\\?\"), "{path:?}");
    }

    /// The version JSON does not name the patched client. If it is gone (someone deletes
    /// `libraries/`), the installer makes it again instead of starting a game without its client.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_lost_patched_client_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        let sha1 = sha1_hex(b"jar!parches");
        let id = instala_sin_opcion(&core, dir.path(), &sha1).await.unwrap();
        let patched = core
            .paths()
            .libraries_dir()
            .join("net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-client.jar");
        assert_eq!(std::fs::read(&patched).unwrap(), b"jar!parches");
        let installed = async || {
            installed_id(&core, Flavor::Forge, "1.20.1", "47.2.0")
                .await
                .unwrap()
        };
        assert_eq!(installed().await, Some(id));

        std::fs::remove_dir_all(core.paths().libraries_dir()).unwrap();
        assert_eq!(installed().await, None, "installed without its client");
        instala_sin_opcion(&core, dir.path(), &sha1).await.unwrap();
        assert_eq!(std::fs::read(&patched).unwrap(), b"jar!parches");
    }

    /// The installer also leaves the rest of Minecraft in two files that the version JSON does not
    /// name. Without one, or with one that a power cut left empty, the loader is not installed.
    #[tokio::test]
    async fn a_lost_client_file_of_the_installer_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        let client = "net.minecraft:client:1.20.1-20230612.114412";
        let profile = serde_json::json!({"data": {
            "MC_EXTRA": {"client": format!("[{client}:extra]"), "server": "[a:server:1:extra]"},
            "MC_EXTRA_SHA": {"client": "'x'", "server": "'x'"},
            "MC_SRG": {"client": format!("[{client}:srg]"), "server": "[a:server:1:srg]"},
            // Real installs do not leave this one.
            "MC_UNPACKED": {"client": format!("[{client}:unpacked]"), "server": "[a:b:1]"},
            "PATCHED": {
                "client": "[net.minecraftforge:forge:1.20.1-47.4.10:client]",
                "server": "[net.minecraftforge:forge:1.20.1-47.4.10:server]",
            },
        }});
        let version = br#"{"id":"1.20.1-forge-47.4.10","inheritsFrom":"1.20.1","libraries":[]}"#;
        core.save_version_json(version).await.unwrap();
        let installers = core.paths().installers_dir();
        std::fs::create_dir_all(&installers).unwrap();
        std::fs::write(
            installers.join("forge-1.20.1-47.4.10-installer.jar"),
            zip_bytes(&[
                (
                    "install_profile.json",
                    &serde_json::to_vec(&profile).unwrap(),
                ),
                ("version.json", version),
            ]),
        )
        .unwrap();
        let mc = "net/minecraft/client/1.20.1-20230612.114412/client-1.20.1-20230612.114412";
        let files = [
            format!("{mc}-extra.jar"),
            format!("{mc}-srg.jar"),
            "net/minecraftforge/forge/1.20.1-47.4.10/forge-1.20.1-47.4.10-client.jar".into(),
        ]
        .map(|f| core.paths().libraries_dir().join(f));
        for file in &files {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"jar").unwrap();
        }
        let installed = async || {
            let id = installed_id(&core, Flavor::Forge, "1.20.1", "47.4.10").await;
            id.unwrap().is_some()
        };
        assert!(installed().await);
        for file in &files {
            std::fs::write(file, b"").unwrap();
            assert!(!installed().await, "empty: {}", file.display());
            std::fs::remove_file(file).unwrap();
            assert!(!installed().await, "lost: {}", file.display());
            std::fs::write(file, b"jar").unwrap();
        }
        assert!(installed().await);
    }

    /// Real install with the system Java (Java 21 in the PATH). It downloads the client,
    /// the installer and the loader libraries, and then the assets.
    async fn real_install(flavor: Flavor, mc: &str, expect_prefix: &str) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            ..Options::default()
        })
        .await
        .unwrap();
        let java = PathBuf::from("java");
        let (version, _) = latest_stable(&core, flavor, mc).await.unwrap();
        eprintln!("{flavor:?} {mc}: instalando {version}");
        let id = install(&core, flavor, mc, &version, &java).await.unwrap();
        eprintln!("id instalado: {id}");
        assert!(id.contains(expect_prefix), "{id}");
        assert_eq!(
            missing_generated(&core, &id).await.unwrap().unwrap(),
            Vec::<String>::new()
        );
        // Second call: idempotent and without running Java.
        let again = install(&core, flavor, mc, &version, Path::new("/no/existe/java"))
            .await
            .unwrap();
        assert_eq!(again, id);
        let installed = core.install_version(&id, Verify::Size).await.unwrap();
        eprintln!(
            "classpath: {} entradas; main class: {:?}",
            installed.classpath.len(),
            installed.version.main_class
        );
        assert!(installed.classpath.iter().all(|p| p.exists()));
    }

    #[tokio::test]
    #[ignore = "red: instala NeoForge de verdad (necesita Java 21 en el PATH)"]
    async fn instala_neoforge_1_21_1() {
        real_install(Flavor::NeoForge, "1.21.1", "neoforge-21.1.").await;
    }

    #[tokio::test]
    #[ignore = "red: instala Forge de verdad (necesita Java 21 en el PATH)"]
    async fn instala_forge_1_20_1() {
        real_install(Flavor::Forge, "1.20.1", "forge").await;
    }
    /// 1.7.10 (installer with `versionInfo`: no Java, only files) and 1.12.2 (modern format).
    #[tokio::test]
    #[ignore = "red: instala Forge antiguo (necesita Java en el PATH)"]
    async fn instala_forge_antiguo() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            ..Options::default()
        })
        .await
        .unwrap();
        for mc in ["1.7.10", "1.12.2"] {
            let (version, _) = latest_stable(&core, Flavor::Forge, mc).await.unwrap();
            let id = install(&core, Flavor::Forge, mc, &version, Path::new("java"))
                .await
                .unwrap();
            let merged = core.resolve_version(&id).await.unwrap();
            eprintln!(
                "{mc}: {version} -> {id}; {} librerías; main {:?}",
                merged.libraries.len(),
                merged.main_class
            );
            assert!(merged.downloads.is_some());
            assert_eq!(
                missing_generated(&core, &id).await.unwrap().unwrap(),
                Vec::<String>::new()
            );
        }
    }
}

#[cfg(test)]
mod props {
    use std::io::Write;

    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, json_object_with, weird_string};

    fn version() -> impl Strategy<Value = String> {
        prop_oneof![
            "[0-9]{1,2}\\.[0-9]{1,2}\\.[0-9]{1,3}(-beta|-[0-9.]{1,6})?(\\+snapshot-[0-9])?",
            "1\\.[0-9]{1,2}(\\.[0-9])?-[0-9]{1,2}\\.[0-9]{1,2}\\.[0-9]{1,3}",
            weird_string(),
        ]
    }

    proptest! {
        #![proptest_config(config(256))]

        /// The list comes out without duplicates, from newest to oldest, and only with
        /// versions of that Minecraft version.
        #[test]
        fn versiones_del_maven(
            all in prop::collection::vec(version(), 0..12),
            mc in prop_oneof!["1\\.[0-9]{1,2}(\\.[0-9])?", "2[0-9]\\.[0-9](\\.[0-9])?", weird_string()],
            neo in any::<bool>(),
        ) {
            let xml: String = all.iter().map(|v| format!("<version> {v} </version>\n")).collect();
            let parsed = parse_maven_versions(&xml);
            let mut uniq = parsed.clone();
            uniq.sort();
            uniq.dedup();
            prop_assert_eq!(uniq.len(), parsed.len());
            let _ = neoforge_prefix(&mc);
            let Ok(src) = Source::new(if neo { Flavor::NeoForge } else { Flavor::Forge }, &mc) else {
                return Ok(());
            };
            let list = filter_versions(&src, &parsed);
            prop_assert!(list.windows(2).all(|w| sort_key(&w[0]) >= sort_key(&w[1])));
            if !src.mc_prefixed {
                let prefix = neoforge_prefix(&mc).unwrap_or_default();
                prop_assert!(list.iter().all(|v| !prefix.is_empty() && v.starts_with(&prefix)));
            }
        }
    }

    proptest! {
        #![proptest_config(config(64))]

        /// Installers with odd profiles: an error or an id, without a panic.
        #[test]
        fn instaladores_raros(
            profile in json_object_with(&["versionInfo", "install", "version"]),
            install in json_object_with(&["filePath", "path", "minecraft"]),
            version_info in json_object_with(&["id"]),
            version_json in json_object_with(&["id"]),
            legacy in any::<bool>(),
        ) {
            let mut profile = profile;
            if legacy {
                profile["versionInfo"] = version_info;
                profile["install"] = install;
            }
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("installer.jar");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("install_profile.json", opts).unwrap();
            zip.write_all(profile.to_string().as_bytes()).unwrap();
            zip.start_file("version.json", opts).unwrap();
            zip.write_all(version_json.to_string().as_bytes()).unwrap();
            zip.finish().unwrap();
            if let Ok(InstallerInfo { legacy: Some(l), .. }) = inspect_installer(&path) {
                // The path of the universal jar is validated when it is used.
                let _ = safe_join(tmp.path(), &l.lib_path);
            }
        }
    }

    /// Writes a zip with the given entries (`stored`: uncompressed).
    fn zip_en(dir: &Path, entries: &[(&str, &[u8])], stored: bool) -> PathBuf {
        let path = dir.join("installer.jar");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let method = if stored {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        let opts = zip::write::SimpleFileOptions::default().compression_method(method);
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    /// Changes one byte of the CRC of the only entry (local header and central
    /// directory): reading it to the end gives "Invalid checksum"; whoever stops before
    /// the end does not notice.
    fn rompe_el_crc(path: &Path) {
        let mut bytes = std::fs::read(path).unwrap();
        // Central directory: its offset is in the end record (without a comment), 16 bytes
        // from its start; the CRC is 16 from the header.
        let eocd = bytes.len() - 22;
        let central = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
        assert_eq!(&bytes[central..central + 4], b"PK\x01\x02");
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        bytes[14] ^= 0xff;
        bytes[central + 16] ^= 0xff;
        std::fs::write(path, bytes).unwrap();
    }

    proptest! {
        #![proptest_config(config(128))]

        /// An installer entry is read whole if, uncompressed, it fits in the limit (exactly
        /// at it, one less, empty) and gives «demasiado grande» (too large) if not (one
        /// more, four times), compressed or not; one that does not exist gives `None`.
        /// With a broken CRC, the one that fits fails on the check and the one that does not
        /// fit gives the same «demasiado grande»: more than `limit + 1` bytes are never read.
        #[test]
        fn read_zip_entry_respeta_el_limite(
            limit in 1u64..300,
            caso in 0u8..6,
            seed in any::<u8>(),
            stored in any::<bool>(),
            crc_roto in any::<bool>(),
        ) {
            // Size relative to the limit: 0, 1, one less, exactly, one more, four times.
            let n = match caso {
                0 => 0,
                1 => 1,
                2 => limit - 1,
                3 => limit,
                4 => limit + 1,
                _ => limit * 4,
            };
            let data: Vec<u8> = (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
            check_entry(limit, &data, stored, crc_roto)?;
        }
    }

    proptest! {
        // Few cases: each one compresses and reads MiB, and the failure does not depend on
        // the exact limit or size.
        #![proptest_config(config(24))]

        /// And a bomb: a few KiB compressed, MiB uncompressed (with the CRC broken or not).
        #[test]
        fn read_zip_entry_con_una_bomba(
            limit in 1u64..300,
            mib in 1usize..3,
            crc_roto in any::<bool>(),
        ) {
            check_entry(limit, &vec![0u8; mib << 20], false, crc_roto)?;
        }
    }

    fn check_entry(
        limit: u64,
        data: &[u8],
        stored: bool,
        crc_roto: bool,
    ) -> Result<(), TestCaseError> {
        let tmp = tempfile::tempdir().unwrap();
        let path = zip_en(tmp.path(), &[("x.json", data)], stored);
        if crc_roto {
            rompe_el_crc(&path);
        }
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let got = read_zip_entry(&mut zip, "x.json", &path, limit);
        if data.len() as u64 <= limit && crc_roto {
            // It fits, it is read to the end and the CRC does not match.
            let err = got.unwrap_err().to_string();
            prop_assert!(!err.contains("too large"), "{err}");
        } else if data.len() as u64 <= limit {
            let read = got.unwrap();
            prop_assert_eq!(read.as_deref(), Some(data));
        } else {
            let err = got.unwrap_err().to_string();
            prop_assert!(err.contains("too large"), "{err}");
        }
        prop_assert!(
            read_zip_entry(&mut zip, "otra", &path, limit)
                .unwrap()
                .is_none()
        );
        Ok(())
    }

    /// `inspect_installer` applies the cap to the two JSON entries: with
    /// `MAX_JSON_BYTES` it is read (space padding) and with one more it is an error.
    #[test]
    fn inspect_installer_acota_cada_json() {
        let pad = |json: &str, n: u64| {
            let mut v = json.as_bytes().to_vec();
            v.resize(n as usize, b' ');
            v
        };
        for (entry, json) in [
            ("install_profile.json", r#"{"version":"x"}"#),
            ("version.json", r#"{"id":"x"}"#),
        ] {
            for (n, ok) in [(MAX_JSON_BYTES, true), (MAX_JSON_BYTES + 1, false)] {
                let tmp = tempfile::tempdir().unwrap();
                let path = zip_en(tmp.path(), &[(entry, &pad(json, n))], false);
                let got = inspect_installer(&path);
                if ok {
                    assert_eq!(got.unwrap().id, "x", "{entry} de {n} bytes");
                } else {
                    let err = got.unwrap_err().to_string();
                    assert!(err.contains("too large"), "{entry}: {err}");
                }
            }
        }
    }
}

/// The installer is run with Java: it does not reach `installers/` nor is it reused
/// from `installers/` unless its SHA-1 (the Maven `.sha1`) has checked it. The Forge
/// and NeoForge Mavens always publish it, so a 404 is also an error.
#[cfg(test)]
mod instalador_verificado {
    use std::sync::Arc;
    use std::time::Duration;

    use proptest::prelude::*;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::net::RetryPolicy;
    use crate::proptest_util::config;
    use crate::testutil::sha1_hex;
    use crate::{Options, secrets::MemoryStore};

    const JAR: &[u8] = b"PK instalador de prueba";
    const SUSTITUIDO: &[u8] = b"PK instalador sustituido";

    /// What is already in `installers/` before requesting it (an installer downloaded
    /// without verification by an earlier version, or changed later).
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Previo {
        Ninguno,
        Bueno,
        Sustituido,
    }

    fn previo() -> impl Strategy<Value = Previo> {
        prop_oneof![
            Just(Previo::Ninguno),
            Just(Previo::Bueno),
            Just(Previo::Sustituido)
        ]
    }

    /// What the Maven answers at `<installer>.sha1`.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Sha1Resp {
        /// The correct SHA-1, alone.
        Bueno,
        /// The correct SHA-1 followed by the file name, like `sha1sum`.
        BuenoConNombre,
        /// A well-formed SHA-1 that is not the installer's.
        Otro,
        /// Text that is not a SHA-1 (error page with 200, empty, short, not hex).
        Basura(&'static str),
        Estado(u16),
    }

    fn sha1_resp() -> impl Strategy<Value = Sha1Resp> {
        prop_oneof![
            Just(Sha1Resp::Bueno),
            Just(Sha1Resp::BuenoConNombre),
            Just(Sha1Resp::Otro),
            prop::sample::select(
                &[
                    "",
                    "<html>mantenimiento</html>",
                    "abc123",
                    "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
                ][..]
            )
            .prop_map(Sha1Resp::Basura),
            prop::sample::select(&[404u16, 403, 429, 500, 502, 503][..]).prop_map(Sha1Resp::Estado),
        ]
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Requests the installer (with `previo` already in `installers/`) from a fake Maven
    /// that answers `sha1_resp` to the `.sha1`. Returns the result and where it would
    /// have ended up.
    fn intenta(
        sha1_resp: Sha1Resp,
        jar_ok: bool,
        previo: Previo,
    ) -> (Result<PathBuf>, PathBuf, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let (res, dest) = rt().block_on(async {
            let server = MockServer::start().await;
            let src = Source {
                maven: Box::leak(server.uri().into_boxed_str()),
                ..Source::new(Flavor::Forge, "1.20.1").unwrap()
            };
            let full = src.full_version("47.4.10");
            let jar_path = format!(
                "/net/minecraftforge/forge/{full}/{}",
                src.installer_name(&full)
            );
            let bueno = sha1_hex(JAR);
            let (status, body) = match sha1_resp {
                Sha1Resp::Bueno => (200, bueno.clone()),
                Sha1Resp::BuenoConNombre => {
                    (200, format!("{bueno}  {}\n", src.installer_name(&full)))
                }
                Sha1Resp::Otro => (200, sha1_hex(b"otro")),
                Sha1Resp::Basura(t) => (200, t.to_owned()),
                Sha1Resp::Estado(s) => (s, String::new()),
            };
            Mock::given(method("GET"))
                .and(path(format!("{jar_path}.sha1")))
                .respond_with(ResponseTemplate::new(status).set_body_string(body))
                .mount(&server)
                .await;
            // Without `method`: valid for the download GET and the check HEAD.
            Mock::given(path(jar_path))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(if jar_ok {
                    JAR
                } else {
                    &b"PK otro contenido"[..]
                }))
                .mount(&server)
                .await;
            let core = Core::open(Options {
                data_dir: Some(dir.path().to_path_buf()),
                secrets: Some(Arc::new(MemoryStore::default())),
                retry: Some(RetryPolicy {
                    max_attempts: 2,
                    base_delay: Duration::from_millis(1),
                    max_delay: Duration::from_millis(2),
                }),
                ..Options::default()
            })
            .await
            .unwrap();
            let dest = core
                .paths()
                .installers_dir()
                .join(src.installer_name(&full));
            match previo {
                Previo::Ninguno => {}
                Previo::Bueno | Previo::Sustituido => {
                    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                    let contenido = if previo == Previo::Bueno {
                        JAR
                    } else {
                        SUSTITUIDO
                    };
                    std::fs::write(&dest, contenido).unwrap();
                }
            }
            (ensure_installer(&core, &src, &full).await, dest)
        });
        (res, dest, dir)
    }

    /// The case from the ticket: the Maven answers 503 to the `.sha1` and 200 to the `.jar`.
    #[test]
    fn sha1_con_503_no_instala_sin_verificar() {
        let (res, dest, _dir) = intenta(Sha1Resp::Estado(503), true, Previo::Ninguno);
        assert!(res.is_err(), "se instaló sin verificar: {res:?}");
        assert!(!dest.exists());
    }

    /// End to end: with the Maven without a `.sha1`, `install` fails saying why and the
    /// fake "java" (which would leave a mark) is never launched.
    #[cfg(unix)]
    #[test]
    fn sin_sha1_no_se_lanza_java() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let marca = dir.path().join("java-lanzado");
        let java = dir.path().join("java-falso.sh");
        std::fs::write(&java, format!("#!/bin/sh\ntouch '{}'\n", marca.display())).unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        let res = rt().block_on(async {
            let server = MockServer::start().await;
            maven_de_prueba(&server.uri());
            Mock::given(path_regex(r"-installer\.jar$"))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(JAR))
                .mount(&server)
                .await;
            let core = Core::open(Options {
                data_dir: Some(dir.path().join("datos")),
                secrets: Some(Arc::new(MemoryStore::default())),
                retry: Some(RetryPolicy {
                    max_attempts: 2,
                    base_delay: Duration::from_millis(1),
                    max_delay: Duration::from_millis(2),
                }),
                ..Options::default()
            })
            .await
            .unwrap();
            let res = install(&core, Flavor::Forge, "1.20.1", "47.4.10", &java).await;
            let jars = std::fs::read_dir(core.paths().installers_dir())
                .map(|d| d.count())
                .unwrap_or(0);
            (res, jars)
        });
        let (res, jars) = res;
        let e = res.expect_err("no debía instalarse sin `.sha1`");
        assert!(e.to_string().contains("SHA-1"), "mensaje poco claro: {e}");
        assert!(!marca.exists(), "se lanzó java");
        assert_eq!(jars, 0, "quedó algo en installers/");
    }

    /// An empty `.sha1` (200) does not count as "there is no hash" either.
    #[test]
    fn sha1_vacio_no_instala_sin_verificar() {
        let (res, dest, _dir) = intenta(Sha1Resp::Basura(""), true, Previo::Ninguno);
        assert!(res.is_err(), "se instaló sin verificar: {res:?}");
        assert!(!dest.exists());
    }

    /// Without a published `.sha1` (404) the installer is not installed: clear error.
    #[test]
    fn sha1_inexistente_no_instala() {
        let (res, dest, _dir) = intenta(Sha1Resp::Estado(404), true, Previo::Ninguno);
        let e = res.expect_err("se instaló sin verificar");
        assert_eq!(e.kind(), "invalid_input", "{e:?}");
        assert!(e.to_string().contains("SHA-1"), "mensaje poco claro: {e}");
        assert!(!dest.exists());
    }

    /// A version that does not exist (no `.sha1` and no jar, all 404) still gives
    /// `VersionNotFound`, not a misleading `.sha1` error.
    #[test]
    fn version_inexistente_es_version_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let res = rt().block_on(async {
            let server = MockServer::start().await; // nothing mounted: everything 404
            let src = Source {
                maven: Box::leak(server.uri().into_boxed_str()),
                ..Source::new(Flavor::Forge, "1.21.4").unwrap()
            };
            let core = Core::open(Options {
                data_dir: Some(dir.path().to_path_buf()),
                secrets: Some(Arc::new(MemoryStore::default())),
                retry: Some(RetryPolicy {
                    max_attempts: 2,
                    base_delay: Duration::from_millis(1),
                    max_delay: Duration::from_millis(2),
                }),
                ..Options::default()
            })
            .await
            .unwrap();
            let full = src.full_version("47.1.0");
            ensure_installer(&core, &src, &full).await
        });
        let e = res.expect_err("la versión no existe");
        assert!(matches!(e, Error::VersionNotFound(_)), "{e:?}");
        assert_eq!(e.kind(), "version_not_found");
    }

    /// A 5xx or a 403 on the `.sha1` is a network error (`http_status`), not
    /// `invalid_input`: it is not known whether the `.sha1` exists.
    #[test]
    fn sha1_con_503_o_403_es_error_de_red() {
        for status in [503, 403] {
            let (res, _dest, _dir) = intenta(Sha1Resp::Estado(status), true, Previo::Ninguno);
            let e = res.expect_err("no debía instalarse");
            assert_eq!(e.kind(), "http_status", "{status}: {e:?}");
        }
    }

    /// The case from the PR: `installers/` has a replaced jar and the `.sha1` publishes
    /// the good hash. That jar is not returned: the good one is downloaded.
    #[test]
    fn instalador_previo_incorrecto_se_baja_otra_vez() {
        let (res, dest, _dir) = intenta(Sha1Resp::Bueno, true, Previo::Sustituido);
        assert_eq!(res.unwrap(), dest);
        assert_eq!(std::fs::read(&dest).unwrap(), JAR);
    }

    /// If the one that is downloaded does not match either, neither the previous nor the
    /// new one remains.
    #[test]
    fn instalador_previo_incorrecto_y_descarga_incorrecta_no_deja_nada() {
        let (res, dest, _dir) = intenta(Sha1Resp::Bueno, false, Previo::Sustituido);
        assert!(res.is_err(), "se devolvió sin verificar: {res:?}");
        assert!(!dest.exists());
    }

    /// The correct previous one is reused (the Maven does not need to serve the jar).
    #[test]
    fn instalador_previo_correcto_se_reutiliza() {
        let (res, dest, _dir) = intenta(Sha1Resp::BuenoConNombre, false, Previo::Bueno);
        assert_eq!(res.unwrap(), dest);
        assert_eq!(std::fs::read(&dest).unwrap(), JAR);
    }

    /// Without a published `.sha1` (404) the existing one is not used either.
    #[test]
    fn instalador_previo_sin_sha1_publicado_no_se_usa() {
        let (res, _dest, _dir) = intenta(Sha1Resp::Estado(404), true, Previo::Sustituido);
        assert!(res.is_err(), "se usó sin verificar: {res:?}");
    }

    /// With the `.sha1` at 503, an unchecked previous one is not taken as good.
    #[test]
    fn instalador_previo_con_sha1_503_no_se_usa() {
        let (res, _dest, _dir) = intenta(Sha1Resp::Estado(503), true, Previo::Sustituido);
        assert!(res.is_err(), "se usó sin verificar: {res:?}");
    }

    proptest! {
        #![proptest_config(config(24))]

        /// Whatever is already in `installers/` and whatever the Maven answers: if the
        /// installer is returned, its SHA-1 is the one the Maven publishes (without a
        /// `.sha1`, or with a 404, there is no installer). When the published hash is the
        /// right one and the jar can be obtained, it is always returned; with one that is not
        /// this jar's, nothing is returned and nothing is left in `installers/`.
        #[test]
        fn instalador_sin_sha1_valido_no_se_instala(
            sha1_resp in sha1_resp(),
            jar_ok in any::<bool>(),
            previo in previo(),
        ) {
            let (res, dest, _dir) = intenta(sha1_resp, jar_ok, previo);
            let publica_el_bueno = matches!(sha1_resp, Sha1Resp::Bueno | Sha1Resp::BuenoConNombre);
            match res {
                Ok(p) => {
                    prop_assert_eq!(&p, &dest);
                    prop_assert!(
                        publica_el_bueno,
                        "se devolvió sin verificar: {:?}", sha1_resp
                    );
                    if publica_el_bueno {
                        prop_assert_eq!(std::fs::read(&dest).unwrap(), JAR);
                    }
                }
                Err(e) => {
                    let se_podia = publica_el_bueno && (jar_ok || previo == Previo::Bueno);
                    prop_assert!(!se_podia, "{e:?}");
                    if matches!(sha1_resp, Sha1Resp::Otro) {
                        // The published hash is not any jar's: the previous one was deleted.
                        prop_assert!(!dest.exists());
                    }
                    if previo == Previo::Ninguno {
                        prop_assert!(!dest.exists());
                    }
                }
            }
        }
    }
}
