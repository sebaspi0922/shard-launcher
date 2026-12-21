//! Actualizaciones de la app (decisión D8 en `docs/decisiones.md`).
//!
//! `latest.json`, un asset de la última release de GitHub, describe la última
//! versión y, por paquete, un archivo con su SHA-256 y su firma minisign. El comentario
//! confiable de la firma es `shard <versión> <paquete>`, así que una firma
//! vieja no sirve para otra versión ni para otro paquete. Solo el AppImage se
//! sustituye solo; con los demás paquetes (Windows, macOS, tar.gz…) se avisa
//! y se enlaza la descarga de su mismo paquete. Lo genera `tools/shard-release`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::download::{Sha256File, download_sha256};
use crate::events::{Event, ProgressUnit};
use crate::install::next_task_id;
use crate::launcher::Core;
use crate::{Error, Result};

/// `/releases/latest` es la última release que no es prerelease; GitHub
/// redirige el asset a su CDN. Es la que lee el canal estable.
pub const MANIFEST_URL: &str =
    "https://github.com/sebaspi0922/shard-launcher/releases/latest/download/latest.json";
/// Sustituye `MANIFEST_URL` en los dos canales (pruebas con un servidor local).
pub const MANIFEST_URL_ENV: &str = "SHARD_UPDATE_URL";
/// Las releases, pre-releases incluidas (las más nuevas primero; los borradores solo
/// salen con un token). El canal beta toma la versión más alta entre ellas.
pub const RELEASES_URL: &str =
    "https://api.github.com/repos/sebaspi0922/shard-launcher/releases?per_page=20";
/// Sustituye `RELEASES_URL` (pruebas con un servidor local).
pub const RELEASES_URL_ENV: &str = "SHARD_UPDATE_RELEASES_URL";

/// Qué releases ofrece la app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// Solo la release que GitHub marca como la última (nunca una pre-release).
    #[default]
    Stable,
    /// La release más nueva, pre-releases incluidas (`0.2.0-beta.2`, `0.2.0-rc.1`).
    Beta,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            _ => None,
        }
    }
}

/// `update_channel` de `settings.json`: uno que esta versión no conoce es el estable, en
/// vez de dejar ilegible todo el archivo.
pub(crate) fn channel_or_stable<'de, D>(d: D) -> std::result::Result<UpdateChannel, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str()
        .and_then(UpdateChannel::parse)
        .unwrap_or_default())
}

/// Una release de la lista de GitHub: solo lo que usa el canal beta.
#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

/// El `latest.json` de la versión más alta entre las releases que traen uno. No cuentan
/// los borradores ni un tag que no es una versión.
fn newest_manifest(releases: &[Release]) -> Option<&str> {
    releases
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let version = Version::parse(&r.tag_name)?;
            let asset = r.assets.iter().find(|a| a.name == "latest.json")?;
            Some((version, asset.browser_download_url.as_str()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, url)| url)
}
/// Página de descargas, para paquetes sin archivo propio en el manifiesto.
pub const DOWNLOAD_PAGE: &str = "https://shardlauncher.com/#descargas";
pub const MANIFEST_SCHEMA: u32 = 1;
/// Clave pública de las releases (`tools/release/minisign.pub`). La privada
/// no está en el repo.
const PUBLIC_KEY: &str = "RWTLW8OLAxXyOGc7p26uK1VvUU1tMhX5hXlp0giPdPQmmNk7ovoIEhIp";

/// `latest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub version: String,
    #[serde(default)]
    pub pub_date: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub notes_url: Option<String>,
    /// Clave: `linux-x86_64-appimage`, `windows-x86_64-nsis`, `macos-universal-dmg`…
    #[serde(default)]
    pub files: BTreeMap<String, Artifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub url: String,
    pub size: u64,
    /// En hexadecimal.
    pub sha256: String,
    /// Contenido del `.minisig`.
    pub signature: String,
}

/// Cómo está instalada la app que pregunta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Package {
    /// `path` es el archivo `.AppImage` (variable `APPIMAGE`).
    AppImage {
        path: PathBuf,
    },
    Flatpak,
    /// Paquete de pacman (`/usr/lib/shard`).
    Arch,
    /// Instalador NSIS de Windows (deja `Uninstall.exe` junto al ejecutable).
    WindowsInstaller,
    /// ZIP o `.tar.gz` descomprimido (carpeta `Shard-<versión>-<sistema>-<arq>`).
    Archive,
    /// `Shard.app` del DMG de macOS.
    MacApp,
    /// Compilación propia o sin empaquetar.
    Unpackaged,
}

impl Package {
    /// Detecta el paquete por el entorno y la ruta del ejecutable.
    pub fn detect() -> Self {
        if let Some(path) = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()) {
            return Package::AppImage { path: path.into() };
        }
        if std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists() {
            return Package::Flatpak;
        }
        let Ok(exe) = std::env::current_exe().and_then(std::fs::canonicalize) else {
            return Package::Unpackaged;
        };
        if exe.starts_with("/usr/lib/shard") {
            return Package::Arch;
        }
        let uninstaller = exe.with_file_name("Uninstall.exe").is_file();
        Package::from_exe(&exe, uninstaller).unwrap_or(Package::Unpackaged)
    }

    /// Paquete según dónde está el ejecutable; `uninstaller` dice si hay un
    /// `Uninstall.exe` al lado.
    fn from_exe(exe: &Path, uninstaller: bool) -> Option<Self> {
        let dir = exe.parent()?;
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        if name(dir).as_deref() == Some("MacOS")
            && dir
                .parent()
                .and_then(Path::parent)
                .and_then(Path::extension)
                .is_some_and(|e| e == "app")
        {
            return Some(Package::MacApp);
        }
        if uninstaller {
            return Some(Package::WindowsInstaller);
        }
        name(dir)
            .is_some_and(|n| n.starts_with("Shard-"))
            .then_some(Package::Archive)
    }

    /// Clave del archivo de este paquete en el manifiesto.
    pub fn artifact_key(&self) -> Option<String> {
        self.artifact_key_for(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// Clave en el sistema `os` y la arquitectura `arch` (los nombres de
    /// `std::env::consts`). Deben coincidir con `KINDS` de `tools/shard-release`.
    pub fn artifact_key_for(&self, os: &str, arch: &str) -> Option<String> {
        let kind = match self {
            Package::AppImage { .. } => "appimage",
            Package::Flatpak => "flatpak",
            Package::Arch => "arch",
            Package::WindowsInstaller => "nsis",
            Package::Archive if os == "windows" => "zip",
            Package::Archive => "tar",
            // El DMG es universal: sirve en las dos arquitecturas.
            Package::MacApp => return Some("macos-universal-dmg".into()),
            Package::Unpackaged => return None,
        };
        Some(format!("{os}-{arch}-{kind}"))
    }
}

/// Versión del paquete: `0.1.0`, `0.1.0.r23` (la revisión es el número de
/// commits) o `0.2.0-beta.1` (pre-release de semver). Se ignora un sufijo
/// `+…` y una `v` inicial. Se ordena como semver: `0.2.0-beta.1 <
/// 0.2.0-beta.2 < 0.2.0-rc.1 < 0.2.0 < 0.2.0.r1`. Una pre-release no lleva
/// revisión, así que comparar los cuatro números antes que la pre-release
/// da ese orden.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u64; 4], Pre);

/// Identificadores de la pre-release (`beta.1` → `[beta, 1]`). Vacía en una
/// versión estable, que va después de todas sus pre-releases.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pre(Vec<Ident>);

/// Los numéricos se comparan como números y van antes que los de texto
/// (el orden de las variantes), como en semver.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    Num(u64),
    Texto(String),
}

impl Ord for Pre {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self.0.is_empty(), other.0.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.0.cmp(&other.0),
        }
    }
}

impl PartialOrd for Pre {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Pre {
    /// `beta.1`: identificadores no vacíos de `[0-9A-Za-z-]`; los numéricos
    /// sin ceros a la izquierda (semver).
    fn parse(s: &str) -> Option<Self> {
        s.split('.')
            .map(|id| {
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    None
                } else if !id.bytes().all(|b| b.is_ascii_digit()) {
                    Some(Ident::Texto(id.to_owned()))
                } else if id.len() > 1 && id.starts_with('0') {
                    None
                } else {
                    id.parse().ok().map(Ident::Num)
                }
            })
            .collect::<Option<_>>()
            .map(Pre)
    }
}

impl Version {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('v');
        let s = s.split('+').next().unwrap_or_default();
        let (s, pre) = match s.split_once('-') {
            Some((s, pre)) => (s, Pre::parse(pre)?),
            None => (s, Pre::default()),
        };
        let mut parts = s.split('.');
        let mut out = [0u64; 4];
        for slot in out.iter_mut().take(3) {
            *slot = parts.next()?.parse().ok()?;
        }
        if let Some(rev) = parts.next() {
            // `0.2.0.r3-beta` no existe: la revisión es de las estables.
            if !pre.0.is_empty() {
                return None;
            }
            out[3] = rev.strip_prefix('r')?.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        Some(Version(out, pre))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub version: String,
    pub current: String,
    pub pub_date: Option<String>,
    pub notes: Option<String>,
    pub notes_url: Option<String>,
    pub package: Package,
    /// Archivo para el paquete actual, si el manifiesto lo trae.
    pub artifact: Option<Artifact>,
}

impl UpdateInfo {
    /// Se puede instalar desde la app (solo AppImage).
    pub fn can_install(&self) -> bool {
        matches!(self.package, Package::AppImage { .. }) && self.artifact.is_some()
    }

    /// Enlace para descargarla a mano.
    pub fn download_url(&self) -> &str {
        self.artifact
            .as_ref()
            .map(|a| a.url.as_str())
            .filter(|u| u.starts_with("https://"))
            .unwrap_or(DOWNLOAD_PAGE)
    }
}

/// Los enlaces del manifiesto se abren en el navegador del sistema y el
/// manifiesto no va firmado: solo valen los `https://`.
fn https_only(url: Option<String>) -> Option<String> {
    url.filter(|u| u.starts_with("https://"))
}

pub fn manifest_url() -> String {
    env_url(MANIFEST_URL_ENV).unwrap_or_else(|| MANIFEST_URL.to_owned())
}

/// Dónde está el `latest.json` de un canal.
#[derive(Debug, PartialEq, Eq)]
enum ManifestAt {
    Url(String),
    /// En la release más nueva de esta lista.
    NewestIn(String),
}

/// El estable lee `/releases/latest` y el beta la lista de releases; `SHARD_UPDATE_URL`
/// sustituye a los dos.
fn manifest_at(
    channel: UpdateChannel,
    manifest_env: Option<String>,
    releases_env: Option<String>,
) -> ManifestAt {
    match (channel, manifest_env) {
        (_, Some(url)) => ManifestAt::Url(url),
        (UpdateChannel::Stable, None) => ManifestAt::Url(MANIFEST_URL.to_owned()),
        (UpdateChannel::Beta, None) => {
            ManifestAt::NewestIn(releases_env.unwrap_or_else(|| RELEASES_URL.to_owned()))
        }
    }
}

fn env_url(var: &str) -> Option<String> {
    std::env::var(var).ok().filter(|u| !u.trim().is_empty())
}

impl Core {
    /// Consulta el manifiesto del canal de los ajustes. `None` si `current` ya es la
    /// última versión.
    pub async fn check_update(
        &self,
        current: &str,
        package: &Package,
    ) -> Result<Option<UpdateInfo>> {
        let channel = self.settings().await.update_channel;
        self.check_update_on(channel, current, package).await
    }

    /// Como [`Core::check_update`], en `channel`. Pasar de beta a estable nunca baja: se
    /// queda la versión que hay hasta que una estable la supere.
    pub async fn check_update_on(
        &self,
        channel: UpdateChannel,
        current: &str,
        package: &Package,
    ) -> Result<Option<UpdateInfo>> {
        let at = manifest_at(
            channel,
            env_url(MANIFEST_URL_ENV),
            env_url(RELEASES_URL_ENV),
        );
        self.check_update_at(at, current, package).await
    }

    async fn check_update_at(
        &self,
        at: ManifestAt,
        current: &str,
        package: &Package,
    ) -> Result<Option<UpdateInfo>> {
        let url = match at {
            ManifestAt::Url(url) => url,
            ManifestAt::NewestIn(releases) => self.beta_manifest_url(&releases).await?,
        };
        self.check_update_from(&url, current, package).await
    }

    /// El `latest.json` de la release más nueva de la lista en `releases`.
    async fn beta_manifest_url(&self, releases: &str) -> Result<String> {
        let list: Vec<Release> = self.http().get_json(releases).await?;
        newest_manifest(&list)
            .map(str::to_owned)
            .ok_or_else(|| Error::UpdateRejected("ninguna release trae latest.json".into()))
    }

    async fn check_update_from(
        &self,
        url: &str,
        current: &str,
        package: &Package,
    ) -> Result<Option<UpdateInfo>> {
        let current_v = Version::parse(current)
            .ok_or_else(|| Error::InvalidInput(format!("versión actual no válida: {current}")))?;
        let manifest: Manifest = self.http().get_json(url).await?;
        if manifest.schema != MANIFEST_SCHEMA {
            return Err(Error::UpdateRejected(format!(
                "formato de manifiesto desconocido ({})",
                manifest.schema
            )));
        }
        let latest = Version::parse(&manifest.version).ok_or_else(|| {
            Error::UpdateRejected(format!("versión no válida: {}", manifest.version))
        })?;
        if latest <= current_v {
            return Ok(None);
        }
        let artifact = package
            .artifact_key()
            .and_then(|k| manifest.files.get(&k).cloned());
        Ok(Some(UpdateInfo {
            version: manifest.version,
            current: current.to_owned(),
            pub_date: manifest.pub_date,
            notes: manifest.notes,
            notes_url: https_only(manifest.notes_url),
            package: package.clone(),
            artifact,
        }))
    }

    /// Descarga, verifica y pone el AppImage nuevo en lugar del actual.
    /// Devuelve la ruta del AppImage (la misma); hay que reiniciar para usarlo.
    pub async fn install_update(&self, info: &UpdateInfo) -> Result<PathBuf> {
        self.install_update_with_key(info, PUBLIC_KEY).await
    }

    async fn install_update_with_key(
        &self,
        info: &UpdateInfo,
        public_key: &str,
    ) -> Result<PathBuf> {
        let Package::AppImage { path } = &info.package else {
            return Err(Error::InvalidInput(
                "solo el AppImage se actualiza desde la app".into(),
            ));
        };
        let (Some(key), Some(artifact)) = (info.package.artifact_key(), &info.artifact) else {
            return Err(Error::UpdateRejected(
                "el manifiesto no trae AppImage para esta plataforma".into(),
            ));
        };
        // Firma y comentario se comprueban antes de descargar nada.
        let signature = parse_signature(&artifact.signature, &info.version, &key)?;
        let name = path
            .file_name()
            .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?
            .to_string_lossy()
            .into_owned();
        let dir = path
            .parent()
            .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
        // Junto al actual, para que el cambio sea un `rename` atómico.
        let tmp = dir.join(format!(".{name}.update"));

        let task_id = next_task_id();
        let events = self.inner.events.clone();
        let progress = move |done: u64, total: u64| {
            events.emit(Event::Progress {
                task_id,
                stage: "update".into(),
                done,
                total,
                unit: ProgressUnit::Bytes,
            });
        };
        let result = async {
            download_sha256(
                self.http(),
                &Sha256File {
                    url: &artifact.url,
                    sha256: &artifact.sha256,
                    size: Some(artifact.size),
                },
                &tmp,
                progress,
            )
            .await?;
            let key = public_key.to_owned();
            let file = tmp.clone();
            tokio::task::spawn_blocking(move || verify_file(&file, &key, &signature))
                .await
                .map_err(|e| Error::InvalidInput(format!("tarea interrumpida: {e}")))??;
            make_executable(&tmp)?;
            std::fs::rename(&tmp, path).map_err(|e| Error::io(path, e))
        }
        .await;
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        self.inner.events.emit(Event::TaskFinished {
            task_id,
            ok: result.is_ok(),
            message: result.as_ref().err().map(|e| e.to_string()),
        });
        result.map(|()| path.clone())
    }
}

/// Comprueba que `path` es el archivo que firma `signature` para la versión
/// `version` del paquete `key` (lo que hace `install_update` tras descargar).
pub fn verify_artifact(
    path: &Path,
    signature: &str,
    version: &str,
    key: &str,
    public_key: &str,
) -> Result<()> {
    verify_file(path, public_key, &parse_signature(signature, version, key)?)
}

/// Comentario confiable que debe llevar la firma.
pub fn expected_comment(version: &str, key: &str) -> String {
    format!("shard {version} {key}")
}

fn parse_signature(text: &str, version: &str, key: &str) -> Result<minisign_verify::Signature> {
    let signature = minisign_verify::Signature::decode(text)
        .map_err(|e| Error::UpdateRejected(format!("firma ilegible: {e}")))?;
    let expected = expected_comment(version, key);
    if signature.trusted_comment() != expected {
        return Err(Error::UpdateRejected(format!(
            "la firma es de «{}», no de «{expected}»",
            signature.trusted_comment()
        )));
    }
    Ok(signature)
}

fn verify_file(
    path: &Path,
    public_key: &str,
    signature: &minisign_verify::Signature,
) -> Result<()> {
    use std::io::Read;
    let pk = minisign_verify::PublicKey::from_base64(public_key)
        .map_err(|e| Error::UpdateRejected(format!("clave pública no válida: {e}")))?;
    let mut verifier = pk
        .verify_stream(signature)
        .map_err(|e| Error::UpdateRejected(format!("firma no válida: {e}")))?;
    let mut file = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| Error::io(path, e))?;
        if n == 0 {
            break;
        }
        verifier.update(&buf[..n]);
    }
    verifier
        .finalize()
        .map_err(|e| Error::UpdateRejected(format!("firma no válida: {e}")))
}

fn make_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| Error::io(path, e))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;
    use wiremock::matchers::{method, path as url_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/tests/fixtures/update/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    fn fixture_str(name: &str) -> String {
        String::from_utf8(fixture(name)).unwrap()
    }

    fn test_key() -> String {
        fixture_str("test.pub").trim().to_owned()
    }

    #[test]
    fn solo_se_abren_enlaces_https() {
        // El manifiesto no va firmado: su URL acaba en el navegador del sistema.
        let mut info = appimage_info("/x/Shard.AppImage".into(), "x".into(), "payload.minisig");
        for bad in [
            "file:///C:/Windows/System32/calc.exe",
            "ms-msdt:/id",
            "http://a.b/c",
        ] {
            info.artifact.as_mut().unwrap().url = bad.into();
            assert_eq!(info.download_url(), DOWNLOAD_PAGE, "{bad}");
            assert_eq!(https_only(Some(bad.into())), None, "{bad}");
        }
        info.artifact.as_mut().unwrap().url = "https://dl.shardlauncher.com/a.zip".into();
        assert_eq!(info.download_url(), "https://dl.shardlauncher.com/a.zip");
        assert!(https_only(Some("https://shardlauncher.com/novedades".into())).is_some());
    }

    const PAYLOAD_SHA256: &str = "eff5b8865347b3811efb86683e68491956fe8cb758df5ea3cb119611c64e953e";

    async fn core(dir: &Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.join("datos")),
            secrets: Some(std::sync::Arc::new(crate::secrets::MemoryStore::default())),
            ..Options::default()
        })
        .await
        .unwrap()
    }

    fn appimage_info(path: PathBuf, url: String, signature: &str) -> UpdateInfo {
        UpdateInfo {
            version: "0.2.0".into(),
            current: "0.1.0.r5".into(),
            pub_date: None,
            notes: None,
            notes_url: None,
            package: Package::AppImage { path },
            artifact: Some(Artifact {
                url,
                size: fixture("payload.AppImage").len() as u64,
                sha256: PAYLOAD_SHA256.into(),
                signature: fixture_str(signature),
            }),
        }
    }

    #[test]
    fn versiones_con_revision() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("0.1.0.r23") > v("0.1.0.r9"));
        assert!(v("0.1.0.r1") > v("0.1.0"));
        assert!(v("0.2.0") > v("0.1.0.r99"));
        assert_eq!(v("v0.1.0+1"), v("0.1.0"));
        for bad in ["", "0.1", "0.1.0.23", "0.1.0.r", "0.1.0.r1.x", "a.b.c"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    // Pre-releases con el orden de semver: los identificadores numéricos
    // como números, antes que los de texto, y la estable después de todas.
    #[test]
    fn versiones_con_prerelease() {
        let v = |s| Version::parse(s).unwrap();
        let orden = [
            "0.1.4",
            "0.1.4.r23",
            "0.1.5",
            "0.2.0-alpha",
            "0.2.0-alpha.1",
            "0.2.0-beta",
            "0.2.0-beta.1",
            "0.2.0-beta.2",
            "0.2.0-beta.10",
            "0.2.0-beta.x",
            "0.2.0-rc.1",
            "0.2.0",
            "0.2.0.r1",
            "0.2.1-beta.1",
        ];
        for par in orden.windows(2) {
            assert!(v(par[0]) < v(par[1]), "{} < {}", par[0], par[1]);
        }
        assert_eq!(v("v0.2.0-beta.1+abc"), v("0.2.0-beta.1"));
        for bad in [
            "dev",
            "0.1.4-",
            "0.1.4-beta..1",
            "0.1.4-beta.",
            "0.1.4-.beta",
            "0.1.4-beta.01",
            "0.1.4-beta_1",
            "0.1.4-beta.99999999999999999999",
            "0.1.4.r3-beta",
            "0.1.4-beta.r3.x y",
            "-beta",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    // El aviso con pre-releases instaladas o en el manifiesto: nunca baja.
    #[tokio::test]
    async fn el_aviso_con_prereleases_no_baja() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let url = format!("{}/latest.json", server.uri());
        for (instalada, manifiesto, avisa) in [
            ("0.2.0-beta.1", "0.1.5", false),
            ("0.2.0-beta.1", "0.2.0-beta.1", false),
            ("0.2.0-beta.2", "0.2.0-beta.1", false),
            ("0.2.0-beta.1", "0.2.0-beta.2", true),
            ("0.2.0-beta.1", "0.2.0", true),
            ("0.2.0", "0.2.0-beta.1", false),
            ("0.2.0", "0.2.0-rc.1", false),
            ("0.1.5", "0.2.0-beta.2", true),
            ("0.1.5", "0.1.4", false),
        ] {
            server.reset().await;
            Mock::given(method("GET"))
                .and(url_path("/latest.json"))
                .respond_with(ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"schema": 1, "version": manifiesto, "files": {}}),
                ))
                .mount(&server)
                .await;
            let r = core
                .check_update_from(&url, instalada, &Package::Unpackaged)
                .await
                .unwrap();
            assert_eq!(
                r.is_some(),
                avisa,
                "{instalada} con el manifiesto {manifiesto}"
            );
        }
    }

    fn release(tag: &str, draft: bool, base: &str) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag, "draft": draft, "prerelease": tag.contains('-'),
            "assets": [
                {"name": "SHA256SUMS.txt", "browser_download_url": format!("{base}/download/{tag}/SHA256SUMS.txt")},
                {"name": "latest.json", "browser_download_url": format!("{base}/download/{tag}/latest.json")}
            ]
        })
    }

    #[test]
    fn cada_canal_lee_su_manifiesto() {
        assert_eq!(
            manifest_at(UpdateChannel::Stable, None, None),
            ManifestAt::Url(MANIFEST_URL.into())
        );
        assert_eq!(
            manifest_at(UpdateChannel::Beta, None, None),
            ManifestAt::NewestIn(RELEASES_URL.into())
        );
        assert_eq!(
            manifest_at(UpdateChannel::Beta, None, Some("http://x/r".into())),
            ManifestAt::NewestIn("http://x/r".into())
        );
        assert_eq!(
            manifest_at(UpdateChannel::Beta, Some("http://x/l".into()), None),
            ManifestAt::Url("http://x/l".into())
        );
    }

    /// El beta toma la versión más alta, no la release más nueva: GitHub las lista por
    /// fecha. No cuentan los borradores, los tags que no son versiones ni las releases sin
    /// `latest.json`.
    #[test]
    fn beta_toma_la_version_mas_alta_con_manifiesto() {
        let b = "https://h";
        let mut sin_manifiesto = release("v0.4.0", false, b);
        sin_manifiesto["assets"].as_array_mut().unwrap().pop();
        let list: Vec<Release> = serde_json::from_value(serde_json::json!([
            release("v0.3.0", true, b),
            sin_manifiesto,
            release("nightly", false, b),
            release("v0.1.5", false, b),
            release("v0.2.0-rc.1", false, b),
            release("v0.2.0-beta.2", false, b),
            release("v0.1.4", false, b),
        ]))
        .unwrap();
        assert_eq!(
            newest_manifest(&list),
            Some("https://h/download/v0.2.0-rc.1/latest.json")
        );
        let list: Vec<Release> = serde_json::from_value(serde_json::json!([
            release("v0.2.0-beta.2", false, b),
            release("v0.2.0", false, b),
            release("v0.2.0-rc.1", false, b),
        ]))
        .unwrap();
        assert_eq!(
            newest_manifest(&list),
            Some("https://h/download/v0.2.0/latest.json")
        );
        assert_eq!(newest_manifest(&[]), None);
    }

    /// El estable solo ve `latest` (nunca una pre-release); el beta ve también las
    /// pre-releases; volver de beta a estable se queda en la versión que hay hasta que una
    /// estable la supere.
    #[tokio::test]
    async fn canales_estable_y_beta_sin_bajar() {
        let server = MockServer::start().await;
        let base = server.uri();
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let manifest = |version: &str| {
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"schema": 1, "version": version, "files": {}}))
        };
        let releases = format!("{base}/releases");
        let estable = format!("{base}/latest/latest.json");
        let mount = |path: String, r: ResponseTemplate| {
            Mock::given(method("GET"))
                .and(url_path(path))
                .respond_with(r)
        };
        let montar = |latest: &'static str, tags: Vec<&'static str>| {
            let (server, base) = (&server, base.clone());
            async move {
                server.reset().await;
                mount("/latest/latest.json".into(), manifest(latest))
                    .mount(server)
                    .await;
                let list: Vec<_> = tags.iter().map(|t| release(t, false, &base)).collect();
                mount(
                    "/releases".into(),
                    ResponseTemplate::new(200).set_body_json(list),
                )
                .mount(server)
                .await;
                for t in tags {
                    mount(format!("/download/{t}/latest.json"), manifest(&t[1..]))
                        .mount(server)
                        .await;
                }
            }
        };
        let check = |at: ManifestAt, current: &'static str| {
            let core = &core;
            async move {
                core.check_update_at(at, current, &Package::Unpackaged)
                    .await
                    .unwrap()
                    .map(|i| i.version)
            }
        };
        let estable = || ManifestAt::Url(estable.clone());
        let beta = || ManifestAt::NewestIn(releases.clone());

        // 0.1.5 publicada como la última y la 0.2.0-beta.2 como pre-release.
        montar("0.1.5", vec!["v0.2.0-beta.2", "v0.1.5", "v0.1.4"]).await;
        assert_eq!(check(estable(), "0.1.4").await.as_deref(), Some("0.1.5"));
        assert_eq!(
            check(estable(), "0.1.5").await,
            None,
            "estable: sin pre-releases"
        );
        assert_eq!(
            check(beta(), "0.1.5").await.as_deref(),
            Some("0.2.0-beta.2")
        );
        // Con la beta instalada, de vuelta al estable: se queda, no se ofrece nada más bajo.
        assert_eq!(check(estable(), "0.2.0-beta.2").await, None);
        assert_eq!(check(beta(), "0.2.0-beta.2").await, None);

        // La estable la supera: los dos canales la ofrecen.
        montar("0.2.0", vec!["v0.2.0", "v0.2.0-rc.1", "v0.2.0-beta.2"]).await;
        assert_eq!(
            check(estable(), "0.2.0-beta.2").await.as_deref(),
            Some("0.2.0")
        );
        assert_eq!(
            check(beta(), "0.2.0-beta.2").await.as_deref(),
            Some("0.2.0")
        );
    }

    #[test]
    fn canal_desconocido_en_settings_es_estable() {
        let leer = |json: &str| {
            serde_json::from_str::<crate::settings::Settings>(json)
                .unwrap()
                .update_channel
        };
        assert_eq!(leer("{}"), UpdateChannel::Stable);
        assert_eq!(leer(r#"{"update_channel": "beta"}"#), UpdateChannel::Beta);
        assert_eq!(
            leer(r#"{"update_channel": "nightly"}"#),
            UpdateChannel::Stable
        );
        assert_eq!(leer(r#"{"update_channel": 3}"#), UpdateChannel::Stable);
    }

    #[test]
    fn detecta_el_paquete_por_la_ruta() {
        let from = |exe: &str, uninstaller| Package::from_exe(Path::new(exe), uninstaller);
        assert_eq!(
            from("/Applications/Shard.app/Contents/MacOS/shard-ui", false),
            Some(Package::MacApp)
        );
        assert_eq!(
            from("/Users/a/AppData/Local/Programs/Shard/shard-ui.exe", true),
            Some(Package::WindowsInstaller)
        );
        assert_eq!(
            from(
                "/Users/a/Downloads/Shard-0.1.1-windows-x86_64/shard-ui.exe",
                false
            ),
            Some(Package::Archive)
        );
        assert_eq!(
            from("/home/a/Shard-0.1.1-linux-x86_64/shard-ui", false),
            Some(Package::Archive)
        );
        assert_eq!(from("/home/a/shard/target/release/shard-ui", false), None);
    }

    /// Rutas de verdad de Windows, con `\` (solo separa carpetas en Windows).
    #[cfg(windows)]
    #[test]
    fn detecta_el_paquete_por_la_ruta_de_windows() {
        let from = |exe: &str, uninstaller| Package::from_exe(Path::new(exe), uninstaller);
        assert_eq!(
            from(
                r"C:\Users\a\AppData\Local\Programs\Shard\shard-ui.exe",
                true
            ),
            Some(Package::WindowsInstaller)
        );
        assert_eq!(
            from(
                r"C:\Users\a\Downloads\Shard-0.1.1-windows-x86_64\shard-ui.exe",
                false
            ),
            Some(Package::Archive)
        );
        assert_eq!(
            from(r"C:\src\shard\target\release\shard-ui.exe", false),
            None
        );
    }

    #[test]
    fn claves_del_manifiesto_por_plataforma() {
        // Las cinco que el workflow de releases exige en latest.json.
        let key = |p: Package, os, arch| p.artifact_key_for(os, arch).unwrap();
        let appimage = Package::AppImage { path: "/x".into() };
        assert_eq!(key(appimage, "linux", "x86_64"), "linux-x86_64-appimage");
        assert_eq!(key(Package::Archive, "linux", "x86_64"), "linux-x86_64-tar");
        assert_eq!(
            key(Package::WindowsInstaller, "windows", "x86_64"),
            "windows-x86_64-nsis"
        );
        assert_eq!(
            key(Package::Archive, "windows", "x86_64"),
            "windows-x86_64-zip"
        );
        for arch in ["x86_64", "aarch64"] {
            assert_eq!(key(Package::MacApp, "macos", arch), "macos-universal-dmg");
        }
        assert_eq!(
            Package::Unpackaged.artifact_key_for("linux", "x86_64"),
            None
        );
    }

    #[test]
    fn clave_de_release_valida() {
        assert!(minisign_verify::PublicKey::from_base64(PUBLIC_KEY).is_ok());
        let in_repo = std::fs::read_to_string(format!(
            "{}/../tools/release/minisign.pub",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        assert_eq!(in_repo.lines().last().unwrap().trim(), PUBLIC_KEY);
    }

    #[tokio::test]
    async fn consulta_el_manifiesto() {
        let server = MockServer::start().await;
        let key = Package::AppImage { path: "/x".into() }
            .artifact_key()
            .unwrap();
        let file = |url: String| serde_json::json!({"url": url, "size": 1, "sha256": "00", "signature": "x"});
        // Los paquetes de Windows y macOS, con la clave del sistema donde corre
        // la prueba (CI la corre en los tres).
        let others = [Package::WindowsInstaller, Package::Archive, Package::MacApp];
        let mut files = serde_json::Map::new();
        files.insert(key.clone(), file(format!("{}/a", server.uri())));
        for p in &others {
            let k = p.artifact_key().unwrap();
            files.insert(k.clone(), file(format!("https://dl.example/{k}")));
        }
        let manifest = serde_json::json!({
            "schema": 1, "version": "0.2.0", "notes": "Novedades", "files": files
        });
        // Como GitHub: el enlace de la release redirige al archivo.
        Mock::given(method("GET"))
            .and(url_path("/latest.json"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/cdn/latest.json", server.uri())),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(url_path("/cdn/latest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&manifest))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        // SAFETY: solo esta prueba usa la variable.
        unsafe { std::env::set_var(MANIFEST_URL_ENV, format!("{}/latest.json", server.uri())) };

        let app = Package::AppImage { path: "/x".into() };
        let info = core.check_update("0.1.0.r5", &app).await.unwrap().unwrap();
        assert_eq!(info.version, "0.2.0");
        assert!(info.can_install());
        assert!(core.check_update("0.2.0", &app).await.unwrap().is_none());
        assert!(core.check_update("0.2.0.r1", &app).await.unwrap().is_none());

        let dev = core
            .check_update("0.1.0", &Package::Unpackaged)
            .await
            .unwrap()
            .unwrap();
        assert!(!dev.can_install());
        assert_eq!(dev.download_url(), DOWNLOAD_PAGE);

        // Cada paquete enlaza el suyo y no se instala desde la app.
        for p in &others {
            let info = core.check_update("0.1.0", p).await.unwrap().unwrap();
            let k = p.artifact_key().unwrap();
            assert_eq!(
                info.download_url(),
                format!("https://dl.example/{k}"),
                "{p:?}"
            );
            assert!(!info.can_install(), "{p:?}");
        }
        // Si al manifiesto le falta la clave, la página de descargas.
        let missing = core
            .check_update("0.1.0", &Package::Flatpak)
            .await
            .unwrap()
            .unwrap();
        assert!(missing.artifact.is_none());
        assert_eq!(missing.download_url(), DOWNLOAD_PAGE);
        unsafe { std::env::remove_var(MANIFEST_URL_ENV) };
    }

    // La firma nombra el paquete con el sistema donde corre (`linux-…-appimage`):
    // el AppImage solo existe en Linux.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn instala_el_appimage_firmado() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(url_path("/Shard.AppImage"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(fixture("payload.AppImage")))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let app = tmp.path().join("Shard.AppImage");
        std::fs::write(&app, "versión vieja").unwrap();
        let url = format!("{}/Shard.AppImage", server.uri());

        let info = appimage_info(app.clone(), url, "payload.minisig");
        let out = core
            .install_update_with_key(&info, &test_key())
            .await
            .unwrap();
        assert_eq!(out, app);
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&app).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        // Sin restos del archivo temporal.
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".update"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[tokio::test]
    async fn rechaza_firmas_ajenas_o_de_otra_version() {
        let server = MockServer::start().await;
        let mut tampered = fixture("payload.AppImage");
        tampered[20] ^= 1;
        Mock::given(method("GET"))
            .and(url_path("/bueno"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(fixture("payload.AppImage")))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(url_path("/alterado"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(tampered.clone()))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let app = tmp.path().join("Shard.AppImage");
        std::fs::write(&app, "versión vieja").unwrap();
        let reject = |r: Result<PathBuf>| match r {
            Err(Error::UpdateRejected(_)) => {}
            other => panic!("se esperaba rechazo: {other:?}"),
        };

        // Firma de otra versión (comentario confiable distinto).
        let info = appimage_info(
            app.clone(),
            format!("{}/bueno", server.uri()),
            "payload-0.1.9.minisig",
        );
        reject(core.install_update_with_key(&info, &test_key()).await);

        // Firma válida, pero con la clave de releases y no la de prueba.
        let info = appimage_info(
            app.clone(),
            format!("{}/bueno", server.uri()),
            "payload.minisig",
        );
        reject(core.install_update_with_key(&info, PUBLIC_KEY).await);

        // Archivo alterado con el SHA-256 que le corresponde: lo para la firma.
        let mut info = appimage_info(
            app.clone(),
            format!("{}/alterado", server.uri()),
            "payload.minisig",
        );
        {
            use sha2::Digest;
            info.artifact.as_mut().unwrap().sha256 = hex::encode(sha2::Sha256::digest(&tampered));
        }
        reject(core.install_update_with_key(&info, &test_key()).await);

        assert_eq!(std::fs::read_to_string(&app).unwrap(), "versión vieja");
        let leftovers = std::fs::read_dir(tmp.path())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(".update")
            })
            .count();
        assert_eq!(leftovers, 0);
    }
}
