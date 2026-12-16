//! Forge y NeoForge: se descarga el instalador oficial y se ejecuta con
//! `--installClient` sobre el directorio de datos (D6). Los instaladores muy
//! antiguos (con `versionInfo` en `install_profile.json`) no necesitan Java: el
//! perfil y el jar universal se colocan a mano.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::LoaderVersion;
use crate::download::{DownloadTask, Verify, download_one, is_valid, maven_sha1, sha1_file};
use crate::fsutil::{blocking, write_atomic};
use crate::instance::LoaderKind;
use crate::launcher::Core;
use crate::meta::library::Coordinate;
use crate::meta::rules::{Features, Platform};
use crate::net::check_status;
use crate::paths::{safe_join, single_segment};
use crate::{Error, Result};

const LIST_TTL: Duration = Duration::from_secs(30 * 60);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

const FORGE_MAVEN: &str = "https://maven.minecraftforge.net";
const FORGE_PROMOTIONS: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases";

/// Lo más que se lee de un JSON del instalador (los reales ocupan KiB).
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// Y del jar universal de los instaladores antiguos (unos MiB).
const MAX_UNIVERSAL_BYTES: u64 = 256 * 1024 * 1024;

/// `launcher_profiles.json` mínimo que exigen los instaladores.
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

/// Para los tests: el Maven de Forge de este hilo pasa a ser `url` (un servidor local).
#[cfg(test)]
pub(super) fn maven_de_prueba(url: &str) {
    MAVEN_DE_PRUEBA.with(|m| m.set(Some(Box::leak(url.to_owned().into_boxed_str()))));
}

/// Dónde vive un loader para una versión de Minecraft concreta.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    flavor: Flavor,
    mc: String,
    maven: &'static str,
    /// Ruta del grupo con `/`.
    group: &'static str,
    artifact: &'static str,
    /// La versión del artefacto es `<mc>-<loader>` (Forge y NeoForge 1.20.1) o solo `<loader>`.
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
            // NeoForge 1.20.1 todavía era un fork de Forge con su propio artefacto.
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

    /// Versión del artefacto Maven para una versión del loader.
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

/// Parte numérica de una versión de Forge/NeoForge, sin sufijos (`-1.7.10`, `-beta`).
fn core_of(version: &str) -> &str {
    version.split(['-', '+']).next().unwrap_or(version)
}

/// Todas las `<version>` de un `maven-metadata.xml` (sin duplicados, en el orden del archivo).
fn parse_maven_versions(xml: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"<version>\s*([^<\s]+)\s*</version>").expect("regex"));
    let mut seen = std::collections::HashSet::new();
    re.captures_iter(xml)
        .map(|c| c[1].to_owned())
        .filter(|v| seen.insert(v.clone()))
        .collect()
}

/// Clave de orden (mayor = más nueva): números del núcleo y, a igualdad, sin sufijo gana.
fn sort_key(version: &str) -> (Vec<u64>, Reverse<usize>) {
    let core = core_of(version);
    let nums = core
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect();
    (nums, Reverse(version.len() - core.len()))
}

/// Prefijo de las versiones de NeoForge para una versión de Minecraft.
///
/// - `1.X.Y` → `X.Y.` (`1.21` → `21.0.`, `1.21.1` → `21.1.`).
/// - Versiones por año (`26.2`, `26.2.1`) → `26.2.0.` y `26.2.1.`: el esquema es
///   `<mc>.<compilación>`, con un `0` de parche si Minecraft no lo trae.
///
/// `None` para snapshots, pre-releases y cualquier cosa que no encaje.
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

/// Versiones del loader para `src.mc` a partir de las del `maven-metadata.xml`,
/// la más nueva primero. Devuelve solo la parte propia del loader.
fn filter_versions(src: &Source, all: &[String]) -> Vec<String> {
    let mut out: Vec<String> = if src.mc_prefixed {
        let prefix = format!("{}-", src.mc);
        all.iter()
            .filter_map(|v| v.strip_prefix(&prefix))
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        let Some(prefix) = neoforge_prefix(&src.mc) else {
            return Vec::new();
        };
        all.iter()
            // `+snapshot-N`/`+pre-N`: compilaciones para snapshots de Minecraft.
            .filter(|v| v.starts_with(&prefix) && !v.contains('+'))
            .cloned()
            .collect()
    };
    out.sort_by_key(|v| Reverse(sort_key(v)));
    out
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

/// Lista (más nueva primero) y promociones del loader. Error si no hay ninguna versión.
async fn load(core: &Core, src: &Source) -> Result<(Vec<String>, Promos)> {
    if src.flavor == Flavor::NeoForge && !src.mc_prefixed && neoforge_prefix(&src.mc).is_none() {
        return Err(Error::VersionNotFound(format!(
            "{} con NeoForge (solo hay compilaciones para versiones publicadas)",
            src.mc
        )));
    }
    let xml = fetch_text_cached(core, &src.metadata_url()).await?;
    let list = filter_versions(src, &parse_maven_versions(&xml));
    if list.is_empty() {
        return Err(Error::VersionNotFound(format!(
            "{} con {}",
            src.mc,
            src.flavor.name()
        )));
    }
    let promos = if src.flavor == Flavor::Forge {
        match core
            .http()
            .get_json_cached::<PromotionsFile>(FORGE_PROMOTIONS, LIST_TTL)
            .await
        {
            Ok(file) => promos_for(&file, &src.mc),
            Err(e) => {
                tracing::warn!(error = %e, "sin promociones de Forge; no se marca ninguna estable");
                Promos::default()
            }
        }
    } else {
        Promos::default()
    };
    Ok((list, promos))
}

pub async fn versions(core: &Core, flavor: Flavor, mc: &str) -> Result<Vec<LoaderVersion>> {
    let src = Source::new(flavor, mc)?;
    let (list, promos) = load(core, &src).await?;
    Ok(list
        .into_iter()
        .map(|version| LoaderVersion {
            stable: is_stable(flavor, &version, &promos),
            version,
        })
        .collect())
}

/// Forge: la recomendada, si no la última promocionada, si no la más nueva.
/// NeoForge: la más nueva que no sea beta.
pub async fn latest_stable(core: &Core, flavor: Flavor, mc: &str) -> Result<String> {
    let src = Source::new(flavor, mc)?;
    let (list, promos) = load(core, &src).await?;
    Ok(pick_default(flavor, &list, &promos))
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
        .expect("la lista no está vacía")
        .clone()
}

/// Dónde se guarda en caché el `maven-metadata.xml` de `url`.
fn xml_cache_path(core: &Core, url: &str) -> PathBuf {
    let hash = hex::encode(Sha256::digest(url.as_bytes()));
    core.paths()
        .http_cache_dir()
        .join(format!("{}.xml", &hash[..32]))
}

/// Si la copia en caché de `path` se puede usar sin pedir nada: es reciente o no hay red.
async fn cache_vale(core: &Core, path: &Path) -> bool {
    let fresh = tokio::fs::metadata(path)
        .await
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < LIST_TTL);
    fresh || core.http().is_offline()
}

/// Versiones del loader para `mc` según la copia en caché, sin tocar la red. `None` si no hay
/// copia utilizable (no existe, es vieja y hay red) o no lista ninguna para esa `mc`: quien
/// pregunta (`Core::validate_game`) no rechaza nada sin datos.
pub(crate) async fn cached_versions(core: &Core, flavor: Flavor, mc: &str) -> Option<Vec<String>> {
    let src = Source::new(flavor, mc).ok()?;
    let path = xml_cache_path(core, &src.metadata_url());
    let xml = tokio::fs::read_to_string(&path).await.ok()?;
    if !cache_vale(core, &path).await {
        return None;
    }
    let list = filter_versions(&src, &parse_maven_versions(&xml));
    (!list.is_empty()).then_some(list)
}

/// Para los tests: deja en caché un `maven-metadata.xml` de Forge con estas versiones
/// (`<mc>-<loader>`), como si el selector de versiones ya lo hubiera descargado.
#[cfg(test)]
pub(super) async fn sembrar_cache(core: &Core, versiones: &[&str]) {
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

/// GET de texto con caché en disco (30 min); sin red sirve la copia aunque esté vieja.
async fn fetch_text_cached(core: &Core, url: &str) -> Result<String> {
    let path = xml_cache_path(core, url);
    let cached = tokio::fs::read_to_string(&path).await.ok();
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
                tracing::warn!(%url, error = %e, "uso la copia en caché");
                Ok(body)
            }
            None => Err(e),
        },
    }
}

/// Pide `url` (sin mirar la caché) y guarda la respuesta en `path`.
async fn descargar_y_guardar(core: &Core, url: &str, path: &Path) -> Result<String> {
    let resp = core.http().send(|c| c.get(url)).await?;
    let body = crate::net::leer_texto(check_status(resp)?).await?;
    if let Err(e) = write_atomic(path, body.as_bytes()).await {
        tracing::warn!(%url, error = %e, "no se pudo guardar en caché");
    }
    Ok(body)
}

/// Como `cached_versions`, pero pidiendo la lista a la red aunque la copia sea reciente
/// (una versión recién publicada aún no está en ella). `None` si no hay red o falla: quien
/// pregunta no rechaza nada sin datos.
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
    let list = filter_versions(&src, &parse_maven_versions(&xml));
    (!list.is_empty()).then_some(list)
}

// ---------------------------------------------------------------------------
// Instalación
// ---------------------------------------------------------------------------

/// Instala el loader con su instalador oficial y devuelve el id de versión creado
/// (`1.20.1-forge-47.4.10`, `neoforge-21.1.77`…). Es idempotente: si el perfil y
/// las librerías generadas ya están en disco, no vuelve a ejecutar nada.
pub async fn install(
    core: &Core,
    flavor: Flavor,
    mc: &str,
    loader_version: &str,
    java: &Path,
) -> Result<String> {
    let src = Source::new(flavor, mc)?;
    let loader_version = single_segment(loader_version)?;
    let full = src.full_version(loader_version);
    let installer = ensure_installer(core, &src, &full).await?;
    install_from_jar(core, &src, &full, &installer, java).await
}

/// Id de versión si el loader ya está instalado completo (sin ejecutar Java ni usar la red).
pub async fn installed_id(
    core: &Core,
    flavor: Flavor,
    mc: &str,
    loader_version: &str,
) -> Result<Option<String>> {
    let src = Source::new(flavor, mc)?;
    let full = src.full_version(single_segment(loader_version)?);
    let installer = core
        .paths()
        .installers_dir()
        .join(src.installer_name(&full));
    if !tokio::fs::try_exists(&installer).await.unwrap_or(false) {
        return Ok(None);
    }
    let jar = installer.clone();
    let info = blocking(move || inspect_installer(&jar)).await?;
    let complete = matches!(missing_generated(core, &info.id).await?, Some(m) if m.is_empty());
    Ok(complete.then_some(info.id))
}

async fn install_from_jar(
    core: &Core,
    src: &Source,
    full: &str,
    installer: &Path,
    java: &Path,
) -> Result<String> {
    let jar = installer.to_path_buf();
    let info = blocking(move || inspect_installer(&jar)).await?;

    // Instaladores antiguos: se colocan los archivos sin ejecutar Java.
    if let Some(legacy) = &info.legacy {
        install_legacy(core, installer, &info.id, legacy).await?;
        return Ok(info.id);
    }

    if matches!(missing_generated(core, &info.id).await?, Some(m) if m.is_empty()) {
        return Ok(info.id);
    }
    run_installer(core, src, full, installer, java).await?;

    match missing_generated(core, &info.id).await? {
        None => Err(Error::InvalidInput(format!(
            "el instalador de {} terminó pero no creó la versión {} (revisa {})",
            src.flavor.name(),
            info.id,
            log_path(core, src, full).display()
        ))),
        Some(missing) if !missing.is_empty() => Err(Error::InvalidInput(format!(
            "el instalador de {} no generó estas librerías: {} (revisa {})",
            src.flavor.name(),
            missing.join(", "),
            log_path(core, src, full).display()
        ))),
        Some(_) => Ok(info.id),
    }
}

fn log_path(core: &Core, src: &Source, full: &str) -> PathBuf {
    core.paths()
        .installers_dir()
        .join(format!("{}-{full}-install.log", src.artifact))
}

/// Deja el instalador en `installers/`, comprobado con el SHA-1 que publica
/// Maven. Si ya estaba, se vuelve a comprobar (uno bajado sin verificar, o
/// sustituido después, no se ejecuta): si no coincide se borra y se baja otra
/// vez. El `.sha1` es obligatorio: los Maven de Forge y NeoForge siempre lo
/// publican y el instalador se ejecuta con Java, así que sin él no se ejecuta.
/// Si el `.sha1` da 404 y el jar también, la versión no existe
/// (`VersionNotFound`); si el jar existe, `InvalidInput`. Cualquier otra
/// respuesta al `.sha1` (403, 5xx) o un fallo de red devuelve el error de red
/// de `maven_sha1`. Solo con `--offline` se usa el que haya sin comprobarlo.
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
        // Sin `.sha1`: si tampoco hay jar, esa versión no existe; si lo hay, es
        // el `.sha1` el que falta y no se ejecuta sin comprobarlo.
        let jar = core.http().send(|c| c.head(&url)).await?;
        return Err(if jar.status() == reqwest::StatusCode::NOT_FOUND {
            Error::VersionNotFound(format!(
                "{} {full} (no tiene instalador)",
                src.flavor.name()
            ))
        } else {
            Error::InvalidInput(format!(
                "{url}.sha1: Maven no publica el SHA-1 del instalador de {}; no se ejecuta sin comprobarlo",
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
        tracing::warn!(path = %dest.display(), "el instalador no coincide con su SHA-1; se baja otra vez");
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
            "{} {full} (no tiene instalador)",
            src.flavor.name()
        ))),
        Err(e) => Err(e),
    }
}

/// Lo que se necesita saber de un instalador antes de ejecutarlo.
#[derive(Debug, Clone, PartialEq)]
struct InstallerInfo {
    /// Id de la versión que va a crear.
    id: String,
    legacy: Option<Legacy>,
}

/// Instalador antiguo: `install_profile.json` trae el perfil (`versionInfo`) y
/// apunta al jar universal dentro del propio instalador.
#[derive(Debug, Clone, PartialEq)]
struct Legacy {
    version_info: Value,
    /// Versión de Minecraft (`install.minecraft`).
    minecraft: Option<String>,
    /// Entrada del jar universal dentro del instalador (`install.filePath`).
    file_path: String,
    /// Ruta del universal en `libraries/` (de `install.path`).
    lib_path: String,
}

/// Lee una entrada del instalador si no pasa de `limit` bytes descomprimida.
fn read_zip_entry(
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
            "{}: {name} es demasiado grande; el instalador parece dañado: bórralo y vuelve a descargarlo",
            archive.display()
        )));
    }
    Ok(Some(buf))
}

fn inspect_installer(archive: &Path) -> Result<InstallerInfo> {
    let file = std::fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| {
        Error::InvalidInput(format!(
            "el instalador {} no es un zip válido ({e}); bórralo para volver a descargarlo",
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
                "instalador antiguo sin {what}: {}",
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
        });
    }

    // Formato moderno: `version.json` es lo que se escribe en `versions/<id>/`.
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
                "no se encontró el id de versión en el instalador {}",
                archive.display()
            ))
        })?;
    Ok(InstallerInfo { id, legacy: None })
}

/// Librerías del perfil instalado que genera el instalador (`url: None`) y que
/// faltan en disco. `None` si `versions/<id>/<id>.json` no existe.
async fn missing_generated(core: &Core, id: &str) -> Result<Option<Vec<String>>> {
    let Some(info) = core.installed_version_json(id).await? else {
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
        if !tokio::fs::try_exists(&dest).await.unwrap_or(false) {
            missing.push(lib.name);
        }
    }
    Ok(Some(missing))
}

async fn install_legacy(core: &Core, installer: &Path, id: &str, legacy: &Legacy) -> Result<()> {
    let universal = safe_join(&core.paths().libraries_dir(), &legacy.lib_path)?;
    let have_universal = tokio::fs::metadata(&universal)
        .await
        .is_ok_and(|m| m.len() > 0);
    if have_universal && core.installed_version_json(id).await?.is_some() {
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
                Error::InvalidInput(format!("{} no contiene {entry}", jar.display()))
            })
        })
        .await?;
        write_atomic(&universal, &bytes).await?;
    }

    // Sin `inheritsFrom` ni cliente propio el perfil no se podría instalar: se
    // apoya en el Minecraft vanilla del que nace.
    let mut profile = legacy.version_info.clone();
    if let Some(obj) = profile.as_object_mut()
        && !obj.contains_key("inheritsFrom")
        && !obj.contains_key("downloads")
        && let Some(mc) = &legacy.minecraft
    {
        obj.insert("inheritsFrom".into(), Value::String(mc.clone()));
    }
    let raw = serde_json::to_vec_pretty(&profile)
        .map_err(|e| Error::json("perfil del instalador antiguo", e))?;
    core.save_version_json(&raw).await?;
    Ok(())
}

/// Ejecuta `java -jar <instalador> --installClient <datos>`.
async fn run_installer(
    core: &Core,
    src: &Source,
    full: &str,
    installer: &Path,
    java: &Path,
) -> Result<()> {
    // El instalador baja librerías por su cuenta, fuera del cliente HTTP: con
    // `offline` no se puede ejecutar ni siquiera con todo lo demás en disco.
    if core.http().is_offline() {
        return Err(Error::Offline {
            url: src.installer_url(full),
        });
    }
    let paths = core.paths();
    let mc = &src.mc;

    // El instalador exige el Minecraft vanilla (JSON y jar) en `versions/<mc>/`.
    let vanilla = core.vanilla_version(mc).await?;
    let client = vanilla
        .downloads
        .as_ref()
        .and_then(|d| d.client.as_ref())
        .ok_or_else(|| Error::InvalidInput(format!("{mc} no tiene cliente descargable")))?;
    let client_task = DownloadTask {
        url: client.url.clone(),
        dest: paths.versions_dir().join(mc).join(format!("{mc}.jar")),
        sha1: client.sha1.clone(),
        size: client.size,
    };
    if !is_valid(&client_task, Verify::Size).await {
        download_one(core.http(), &client_task).await?;
    }

    let profiles = paths.root().join("launcher_profiles.json");
    if !tokio::fs::try_exists(&profiles).await.unwrap_or(false) {
        write_atomic(&profiles, PROFILES_STUB.as_bytes()).await?;
    }

    // Rutas absolutas: el instalador corre con otro directorio de trabajo.
    let canon = |p: &Path| std::fs::canonicalize(p).map_err(|e| Error::io(p, e));
    let root = canon(paths.root())?;
    let installers = paths.installers_dir();
    let installer = canon(installer)?;

    let log = log_path(core, src, full);
    let out = std::fs::File::create(&log).map_err(|e| Error::io(&log, e))?;
    let err = out.try_clone().map_err(|e| Error::io(&log, e))?;
    tracing::info!(
        loader = src.flavor.name(),
        version = full,
        "ejecutando el instalador"
    );
    let mut child = tokio::process::Command::new(java)
        .arg("-jar")
        .arg(&installer)
        .arg("--installClient")
        .arg(&root)
        .current_dir(&installers)
        .stdin(Stdio::null())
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
                "el instalador de {} no terminó en {} minutos (revisa {})",
                src.flavor.name(),
                INSTALL_TIMEOUT.as_secs() / 60,
                log.display()
            )));
        }
    };
    if !status.success() {
        let tail = tokio::fs::read_to_string(&log)
            .await
            .map(|t| {
                let lines: Vec<&str> = t.lines().rev().take(5).collect();
                lines.into_iter().rev().collect::<Vec<_>>().join(" | ")
            })
            .unwrap_or_default();
        return Err(Error::InvalidInput(format!(
            "el instalador de {} falló ({status}): {tail} (registro en {})",
            src.flavor.name(),
            log.display()
        )));
    }
    Ok(())
}

/// `fuzz_json_red`: `promotions_slim.json`. Las promociones de una Minecraft
/// salen de sus dos claves y, con ellas, la versión por defecto está en la lista.
#[cfg(any(test, fuzzing))]
pub(crate) fn promociones_para_fuzz(bytes: &[u8]) {
    use crate::json_red::leer;

    let Some(file) = leer::<PromotionsFile>(bytes, "promociones de Forge") else {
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

/// `fuzz_json_red`: un `maven-metadata.xml`. Las versiones salen sin repetir y
/// sin espacios ni `<`; las de cada Minecraft salen de la más nueva a la más
/// vieja y la elegida por defecto es una de ellas.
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
    use crate::testutil::{core, zip_bytes};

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
        // Sin sufijo antes que con sufijo cuando el número coincide.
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
        // Sin recomendada: la última promocionada; sin nada: la más nueva.
        let only_latest = Promos {
            recommended: None,
            latest: p.latest.clone(),
        };
        assert_eq!(pick_default(Flavor::Forge, &list, &only_latest), "47.4.26");
        assert_eq!(
            pick_default(Flavor::Forge, &list, &Promos::default()),
            "47.4.26"
        );
        // El número de las promociones casa con versiones con sufijo de rama.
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
            // Versiones por año: `<mc>.<compilación>`, con parche 0 implícito.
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
        // Las compilaciones de snapshots (`+snapshot-N`) no cuentan.
        assert!(list("26.1").is_empty());
        assert!(list("26.4-snapshot-3").is_empty());

        let none = Promos::default();
        assert!(!is_stable(Flavor::NeoForge, "21.1.100-beta", &none));
        assert!(is_stable(Flavor::NeoForge, "21.1.77", &none));
        assert_eq!(
            pick_default(Flavor::NeoForge, &list("1.21.1"), &none),
            "21.1.77"
        );
        // Solo betas: se elige la más nueva.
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

        // Sin version.json se usa `version` del perfil.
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
        // Comprimido ocupa unos KiB; descomprimido se leía entero en memoria.
        let tmp = tempfile::tempdir().unwrap();
        let jar = tmp.path().join("installer.jar");
        let mut big = br#"{"version":"x"}"#.to_vec();
        big.resize(MAX_JSON_BYTES as usize + 1, b' ');
        std::fs::write(&jar, zip_bytes(&[("install_profile.json", &big)])).unwrap();
        let err = inspect_installer(&jar).unwrap_err();
        assert!(err.to_string().contains("demasiado grande"), "{err}");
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
        // `java` no existe: el camino antiguo no debe ejecutarlo.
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

        // Idempotente: una segunda pasada no toca nada.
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
        std::fs::write(generated, b"x").unwrap();
        assert!(
            missing_generated(&core, "x-1")
                .await
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }

    /// El instalador oficial baja librerías de Maven por su cuenta, fuera del
    /// cliente HTTP: con `offline` no se lanza nunca, aunque falten las
    /// librerías generadas y todo lo demás esté en disco.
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
        // Minecraft vanilla ya instalado (JSON y jar).
        let vanilla = core.paths().versions_dir().join("1.20.1");
        std::fs::create_dir_all(&vanilla).unwrap();
        std::fs::write(
            vanilla.join("1.20.1.json"),
            r#"{"id":"1.20.1","downloads":{"client":{"url":"https://x/client.jar","sha1":"","size":4}}}"#,
        )
        .unwrap();
        std::fs::write(vanilla.join("1.20.1.jar"), b"jar!").unwrap();

        // Java falso: si llegara a ejecutarse, deja un marcador. Solo se puede
        // crear en Unix; en Windows el test comprueba únicamente la variante del error.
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

    /// Instalación real con el Java del sistema (Java 21 en el PATH). Descarga
    /// el cliente, el instalador y las librerías del loader, y luego los assets.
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
        let version = latest_stable(&core, flavor, mc).await.unwrap();
        eprintln!("{flavor:?} {mc}: instalando {version}");
        let id = install(&core, flavor, mc, &version, &java).await.unwrap();
        eprintln!("id instalado: {id}");
        assert!(id.contains(expect_prefix), "{id}");
        assert_eq!(
            missing_generated(&core, &id).await.unwrap().unwrap(),
            Vec::<String>::new()
        );
        // Segunda llamada: idempotente y sin ejecutar Java.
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
    /// 1.7.10 (instalador con `versionInfo`: sin Java, solo archivos) y 1.12.2 (formato moderno).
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
            let version = latest_stable(&core, Flavor::Forge, mc).await.unwrap();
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

        /// La lista sale sin duplicados, de la más nueva a la más vieja, y solo
        /// con versiones de esa versión de Minecraft.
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

        /// Instaladores con perfiles raros: error o un id, sin pánico.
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
                // La ruta del universal se valida al usarla.
                let _ = safe_join(tmp.path(), &l.lib_path);
            }
        }
    }

    /// Escribe un zip con las entradas dadas (`stored`: sin comprimir).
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

    /// Cambia un byte del CRC de la única entrada (cabecera local y directorio
    /// central): leerla hasta el final da «Invalid checksum»; quien corta antes
    /// del final no se entera.
    fn rompe_el_crc(path: &Path) {
        let mut bytes = std::fs::read(path).unwrap();
        // Directorio central: su desplazamiento está en el registro final
        // (sin comentario), a 16 bytes de su inicio; el CRC, a 16 de la cabecera.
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

        /// Una entrada del instalador se lee entera si descomprimida cabe en el
        /// límite (justo en él, uno menos, vacía) y da «demasiado grande» si no
        /// (uno más, el cuádruple), comprimida o no; una que no existe da `None`.
        /// Con el CRC roto, la que cabe falla al comprobarlo y la que no cabe da
        /// igual «demasiado grande»: nunca se lee más de `limit + 1` bytes.
        #[test]
        fn read_zip_entry_respeta_el_limite(
            limit in 1u64..300,
            caso in 0u8..6,
            seed in any::<u8>(),
            stored in any::<bool>(),
            crc_roto in any::<bool>(),
        ) {
            // Tamaño respecto al límite: 0, 1, uno menos, justo, uno más, el cuádruple.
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
        // Pocos casos: cada uno comprime y lee MiB, y el fallo no depende del
        // límite ni del tamaño exactos.
        #![proptest_config(config(24))]

        /// Y una bomba: unos KiB comprimidos, MiB descomprimidos (con el CRC
        /// roto o sin romper).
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
            // Cabe, se lee hasta el final y el CRC no cuadra.
            let err = got.unwrap_err().to_string();
            prop_assert!(!err.contains("demasiado grande"), "{err}");
        } else if data.len() as u64 <= limit {
            let read = got.unwrap();
            prop_assert_eq!(read.as_deref(), Some(data));
        } else {
            let err = got.unwrap_err().to_string();
            prop_assert!(err.contains("demasiado grande"), "{err}");
        }
        prop_assert!(
            read_zip_entry(&mut zip, "otra", &path, limit)
                .unwrap()
                .is_none()
        );
        Ok(())
    }

    /// `inspect_installer` aplica el tope a las dos entradas JSON: con
    /// `MAX_JSON_BYTES` se lee (relleno de espacios) y con uno más es error.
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
                    assert!(err.contains("demasiado grande"), "{entry}: {err}");
                }
            }
        }
    }
}

/// El instalador se ejecuta con Java: no llega a `installers/` ni se reutiliza
/// de `installers/` sin que su SHA-1 (el `.sha1` de Maven) lo haya comprobado.
/// Los Maven de Forge y NeoForge siempre lo publican, así que un 404 también
/// es un error.
#[cfg(test)]
mod instalador_verificado {
    use std::sync::Arc;
    use std::time::Duration;

    use proptest::prelude::*;
    use sha1::{Digest, Sha1};
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::net::RetryPolicy;
    use crate::proptest_util::config;
    use crate::{Options, secrets::MemoryStore};

    const JAR: &[u8] = b"PK instalador de prueba";
    const SUSTITUIDO: &[u8] = b"PK instalador sustituido";

    /// Lo que ya hay en `installers/` antes de pedirlo (un instalador bajado
    /// sin verificar por una versión anterior, o cambiado después).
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

    /// Qué contesta el Maven en `<instalador>.sha1`.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Sha1Resp {
        /// El SHA-1 correcto, solo.
        Bueno,
        /// El SHA-1 correcto seguido del nombre del archivo, como `sha1sum`.
        BuenoConNombre,
        /// Un SHA-1 bien formado que no es el del instalador.
        Otro,
        /// Texto que no es un SHA-1 (página de error con 200, vacío, corto, no hex).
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

    /// Pide el instalador (con `previo` ya en `installers/`) a un Maven de
    /// mentira que contesta `sha1_resp` al `.sha1`. Devuelve el resultado y
    /// dónde habría quedado.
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
            let bueno = hex::encode(Sha1::digest(JAR));
            let (status, body) = match sha1_resp {
                Sha1Resp::Bueno => (200, bueno.clone()),
                Sha1Resp::BuenoConNombre => {
                    (200, format!("{bueno}  {}\n", src.installer_name(&full)))
                }
                Sha1Resp::Otro => (200, hex::encode(Sha1::digest(b"otro"))),
                Sha1Resp::Basura(t) => (200, t.to_owned()),
                Sha1Resp::Estado(s) => (s, String::new()),
            };
            Mock::given(method("GET"))
                .and(path(format!("{jar_path}.sha1")))
                .respond_with(ResponseTemplate::new(status).set_body_string(body))
                .mount(&server)
                .await;
            // Sin `method`: vale para el GET de la descarga y el HEAD de la comprobación.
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

    /// El caso de la ficha: el Maven responde 503 al `.sha1` y 200 al `.jar`.
    #[test]
    fn sha1_con_503_no_instala_sin_verificar() {
        let (res, dest, _dir) = intenta(Sha1Resp::Estado(503), true, Previo::Ninguno);
        assert!(res.is_err(), "se instaló sin verificar: {res:?}");
        assert!(!dest.exists());
    }

    /// De punta a punta: con el Maven sin `.sha1`, `install` falla diciendo por
    /// qué y el «java» de mentira (que dejaría una marca) no llega a lanzarse.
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

    /// Un `.sha1` vacío (200) tampoco vale como «no hay hash».
    #[test]
    fn sha1_vacio_no_instala_sin_verificar() {
        let (res, dest, _dir) = intenta(Sha1Resp::Basura(""), true, Previo::Ninguno);
        assert!(res.is_err(), "se instaló sin verificar: {res:?}");
        assert!(!dest.exists());
    }

    /// Sin `.sha1` publicado (404) el instalador no se instala: error claro.
    #[test]
    fn sha1_inexistente_no_instala() {
        let (res, dest, _dir) = intenta(Sha1Resp::Estado(404), true, Previo::Ninguno);
        let e = res.expect_err("se instaló sin verificar");
        assert_eq!(e.kind(), "invalid_input", "{e:?}");
        assert!(e.to_string().contains("SHA-1"), "mensaje poco claro: {e}");
        assert!(!dest.exists());
    }

    /// Una versión que no existe (ni `.sha1` ni jar, todo 404) sigue dando
    /// `VersionNotFound`, no un error de `.sha1` que despista.
    #[test]
    fn version_inexistente_es_version_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let res = rt().block_on(async {
            let server = MockServer::start().await; // nada montado: todo 404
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

    /// Un 5xx o un 403 al `.sha1` es un error de red (`http_status`), no
    /// `invalid_input`: no se sabe si el `.sha1` existe.
    #[test]
    fn sha1_con_503_o_403_es_error_de_red() {
        for status in [503, 403] {
            let (res, _dest, _dir) = intenta(Sha1Resp::Estado(status), true, Previo::Ninguno);
            let e = res.expect_err("no debía instalarse");
            assert_eq!(e.kind(), "http_status", "{status}: {e:?}");
        }
    }

    /// El caso del PR: `installers/` tiene un jar sustituido y el `.sha1` publica
    /// el hash bueno. No se devuelve ese jar: se baja el bueno.
    #[test]
    fn instalador_previo_incorrecto_se_baja_otra_vez() {
        let (res, dest, _dir) = intenta(Sha1Resp::Bueno, true, Previo::Sustituido);
        assert_eq!(res.unwrap(), dest);
        assert_eq!(std::fs::read(&dest).unwrap(), JAR);
    }

    /// Si tampoco el que se baja coincide, no queda ni el previo ni el nuevo.
    #[test]
    fn instalador_previo_incorrecto_y_descarga_incorrecta_no_deja_nada() {
        let (res, dest, _dir) = intenta(Sha1Resp::Bueno, false, Previo::Sustituido);
        assert!(res.is_err(), "se devolvió sin verificar: {res:?}");
        assert!(!dest.exists());
    }

    /// El previo correcto se reutiliza (no hace falta que el Maven sirva el jar).
    #[test]
    fn instalador_previo_correcto_se_reutiliza() {
        let (res, dest, _dir) = intenta(Sha1Resp::BuenoConNombre, false, Previo::Bueno);
        assert_eq!(res.unwrap(), dest);
        assert_eq!(std::fs::read(&dest).unwrap(), JAR);
    }

    /// Sin `.sha1` publicado (404) tampoco se usa el que hay.
    #[test]
    fn instalador_previo_sin_sha1_publicado_no_se_usa() {
        let (res, _dest, _dir) = intenta(Sha1Resp::Estado(404), true, Previo::Sustituido);
        assert!(res.is_err(), "se usó sin verificar: {res:?}");
    }

    /// Con el `.sha1` en 503 no se da por bueno un previo sin comprobar.
    #[test]
    fn instalador_previo_con_sha1_503_no_se_usa() {
        let (res, _dest, _dir) = intenta(Sha1Resp::Estado(503), true, Previo::Sustituido);
        assert!(res.is_err(), "se usó sin verificar: {res:?}");
    }

    proptest! {
        #![proptest_config(config(24))]

        /// Sea cual sea lo que haya ya en `installers/` y lo que conteste el
        /// Maven: si se devuelve el instalador, su SHA-1 es el que publica el
        /// Maven (sin `.sha1`, ni 404, no hay instalador). Cuando el hash publicado
        /// es el bueno y se puede conseguir el jar, siempre se devuelve; con
        /// uno que no es de ese jar no se devuelve ni queda nada en `installers/`.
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
                        // El hash publicado no es el de ningún jar: se borró el previo.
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
