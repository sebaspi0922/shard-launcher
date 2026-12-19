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
use crate::fsutil::{blocking, read_json, write_json_std};
use crate::install::next_task_id;
use crate::launcher::Core;
use crate::{Error, Result};

/// `/releases/latest` es la última release que no es prerelease; GitHub
/// redirige el asset a su CDN.
pub const MANIFEST_URL: &str =
    "https://github.com/sebaspi0922/shard-launcher/releases/latest/download/latest.json";
/// Sustituye `MANIFEST_URL` (pruebas con un servidor local).
pub const MANIFEST_URL_ENV: &str = "SHARD_UPDATE_URL";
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
    /// La estable con esos cuatro números (mayor, menor, parche, revisión).
    #[cfg(test)]
    fn estable(n: [u64; 4]) -> Self {
        Version(n, Pre::default())
    }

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

/// `0.2.0`, `0.2.0.r5` si hay revisión o `0.2.0-beta.1`: como la escribe el
/// manifiesto.
impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c, r] = self.0;
        write!(f, "{a}.{b}.{c}")?;
        for (i, id) in self.1.0.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match id {
                Ident::Num(n) => write!(f, "{n}")?,
                Ident::Texto(t) => f.write_str(t)?,
            }
        }
        if r != 0 {
            write!(f, ".r{r}")?;
        }
        Ok(())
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
    std::env::var(MANIFEST_URL_ENV)
        .ok()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| MANIFEST_URL.to_owned())
}

impl Core {
    /// Consulta el manifiesto. `None` si su versión no supera `current`, la
    /// de este programa ni la que este proceso ya instaló.
    pub async fn check_update(
        &self,
        current: &str,
        package: &Package,
    ) -> Result<Option<UpdateInfo>> {
        self.check_update_from(&manifest_url(), current, package, version_propia()?)
            .await
    }

    /// `propia` es la versión de este programa (un parámetro para que los
    /// tests no dependan de la del workspace).
    async fn check_update_from(
        &self,
        url: &str,
        current: &str,
        package: &Package,
        propia: Version,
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
        if latest <= self.version_minima(package, current_v, propia).await {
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

    /// La versión que hay que superar para ofrecer o instalar algo: la mayor
    /// entre `current` (la declarada), `propia` (la de este programa, que no
    /// viene de fuera: `current` es un campo público de `UpdateInfo`), la
    /// que este proceso ya dejó en el AppImage de `package` (hasta reiniciar
    /// no corre, pero ya está en disco) y la que dejó cualquier proceso, si
    /// sigue siendo ese mismo archivo (ver [`Instalada`]). Así ni un `current`
    /// bajo ni un manifiesto viejo bajan de versión.
    async fn version_minima(
        &self,
        package: &Package,
        current: Version,
        propia: Version,
    ) -> Version {
        let declarada = current.max(propia);
        let Package::AppImage { path } = package else {
            return declarada;
        };
        let en_memoria = self
            .inner
            .instaladas
            .lock()
            .expect("candado de instaladas")
            .get(&clave_ruta(path))
            .cloned();
        let guardada = self.version_guardada(path).await;
        [en_memoria, guardada]
            .into_iter()
            .flatten()
            .fold(declarada, Version::max)
    }

    /// La versión anotada en disco para `path`, si el archivo sigue siendo el
    /// que se anotó. Un archivo ausente o ilegible no cuenta: es como si
    /// nunca se hubiera instalado nada.
    async fn version_guardada(&self, path: &Path) -> Option<Version> {
        let anotada = read_json::<Instalada>(&self.inner.paths.update_installed_file())
            .await
            .ok()
            .flatten()?;
        let path = path.to_owned();
        blocking(move || Ok(anotada.vale_para(&path)))
            .await
            .ok()
            .flatten()
    }

    /// Anota en disco lo que acaba de quedar en `destino`. Es un refuerzo: si
    /// no se puede escribir, la instalación ya está hecha y la memoria sigue
    /// protegiendo a este proceso. Sin `.await`: va pegado al `rename`, y
    /// cancelar no puede dejar el AppImage nuevo sin anotar.
    fn anotar_instalada(&self, destino: &Path, version: &Version) {
        let Ok(mtime_ns) = mtime_ns(destino) else {
            return;
        };
        let anotada = Instalada {
            version: version.to_string(),
            path: destino.to_owned(),
            mtime_ns,
        };
        let _ = write_json_std(&self.inner.paths.update_installed_file(), &anotada);
    }

    /// Descarga, verifica y pone el AppImage nuevo en lugar del actual.
    /// Devuelve la ruta del AppImage (la misma); hay que reiniciar para usarlo.
    pub async fn install_update(&self, info: &UpdateInfo) -> Result<PathBuf> {
        self.install_update_with_key(info, PUBLIC_KEY, version_propia()?)
            .await
    }

    async fn install_update_with_key(
        &self,
        info: &UpdateInfo,
        public_key: &str,
        propia: Version,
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
        // Una instalación a la vez: comprobar que la versión sube y anotarla
        // tras el `rename` tiene que ser atómico, o dos instalaciones sobre el
        // mismo archivo (una rápida y mayor, otra lenta y menor) acabarían
        // las dos y quedaría en disco la menor.
        let _turno = self.inner.instalando.lock().await;
        // `UpdateInfo` tiene campos públicos y no tiene por qué venir de
        // `check_update`: no se baja de versión ni se reinstala la misma.
        // Se compara con la mayor entre la declarada, la de este programa y
        // la que este proceso ya instaló en esa ruta sin reiniciar.
        let Some(current) = Version::parse(&info.current) else {
            return Err(Error::UpdateRejected(format!(
                "versión instalada no válida: {}",
                info.current
            )));
        };
        let minima = self.version_minima(&info.package, current, propia).await;
        let new = match Version::parse(&info.version) {
            Some(new) if new > minima => new,
            _ => {
                return Err(Error::UpdateRejected(format!(
                    "la versión {} no es mayor que la instalada ({minima})",
                    info.version
                )));
            }
        };
        // Firma y comentario se comprueban antes de descargar nada.
        let signature = parse_signature(&artifact.signature, &info.version, &key)?;
        // El archivo que se sustituye de verdad: sin `..` ni enlaces, que
        // son otra forma de llamar al mismo archivo (y la clave de lo ya
        // instalado).
        let destino = clave_ruta(path);
        let name = destino
            .file_name()
            .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?
            .to_string_lossy()
            .into_owned();
        let dir = destino
            .parent()
            .ok_or_else(|| Error::InvalidPath(path.display().to_string()))?;
        // Junto al actual, para que el cambio sea un `rename` atómico.
        let tmp = dir.join(format!(".{name}.update"));

        let task_id = next_task_id();
        let events = self.inner.events.clone();
        let progress = move |done: u64, total: u64| {
            events.emit(Event::Progress {
                task_id,
                owner: None,
                stage: "update".into(),
                done,
                total,
                unit: ProgressUnit::Bytes,
            });
        };
        // Si se suelta el future a medias (la interfaz cancela), no quedan ni
        // el `.update` (con SHA-256 bueno pero sin verificar) ni la tarea
        // abierta. En el camino normal se desarman.
        let borrar_tmp = AlSoltar(Some(|| {
            let _ = std::fs::remove_file(&tmp);
        }));
        let events = self.inner.events.clone();
        let cerrar_tarea = AlSoltar(Some(move || {
            events.emit(Event::TaskFinished {
                task_id,
                ok: false,
                message: None,
            });
        }));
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
            #[cfg(test)]
            tests::pausa_antes_de_verificar(&tmp).await;
            blocking(move || verify_file(&file, &key, &signature)).await?;
            make_executable(&tmp)?;
            std::fs::rename(&tmp, &destino).map_err(|e| Error::io(&destino, e))?;
            borrar_tmp.desarmar();
            self.anotar_instalada(&destino, &new);
            let mut instaladas = self.inner.instaladas.lock().expect("candado de instaladas");
            let v = instaladas
                .entry(destino.clone())
                .or_insert_with(|| new.clone());
            if *v < new {
                *v = new;
            }
            Ok::<(), Error>(())
        }
        .await;
        cerrar_tarea.desarmar();
        self.inner.events.emit(Event::TaskFinished {
            task_id,
            ok: result.is_ok(),
            message: result.as_ref().err().map(|e| e.to_string()),
        });
        result.map(|()| path.clone())
    }
}

/// Hace lo suyo al soltarse salvo que se desarme antes.
struct AlSoltar<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> AlSoltar<F> {
    fn desarmar(mut self) {
        self.0 = None;
    }
}

impl<F: FnOnce()> Drop for AlSoltar<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

/// La versión de este programa. Un `Err` solo si el workspace tuviera una
/// versión que [`Version`] no lee (lo comprueba un test).
fn version_propia() -> Result<Version> {
    Version::parse(env!("CARGO_PKG_VERSION")).ok_or_else(|| {
        Error::UpdateRejected(format!(
            "versión propia no válida: {}",
            env!("CARGO_PKG_VERSION")
        ))
    })
}

/// Ruta única de un archivo para usarla de clave: la canónica si existe; si
/// no, la canónica de su carpeta más el nombre. Así `a/../x`, un enlace y la
/// ruta directa son la misma clave. Si ni la carpeta se resuelve, la ruta tal cual.
fn clave_ruta(path: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(path) {
        return c;
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match (std::fs::canonicalize(dir), path.file_name()) {
        (Ok(dir), Some(name)) => dir.join(name),
        _ => path.to_path_buf(),
    }
}

/// Lo último que el actualizador dejó en un AppImage, en
/// `update-installed.json`: lo leen los demás procesos (la CLI, otra ventana)
/// para no bajar de versión con un manifiesto viejo. Solo vale mientras el
/// AppImage sea el mismo archivo (ruta y fecha de modificación): si alguien
/// pone otro a mano, lo anotado deja de contar y no lo bloquea.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Instalada {
    version: String,
    path: PathBuf,
    /// Fecha de modificación del AppImage justo tras instalarlo, en ns.
    mtime_ns: u64,
}

impl Instalada {
    /// La versión anotada, si `appimage` es el archivo que se anotó.
    fn vale_para(&self, appimage: &Path) -> Option<Version> {
        if clave_ruta(appimage) != self.path || mtime_ns(&self.path).ok()? != self.mtime_ns {
            return None;
        }
        Version::parse(&self.version)
    }
}

/// Fecha de modificación de `path` en nanosegundos desde la época Unix.
fn mtime_ns(path: &Path) -> Result<u64> {
    let ns = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_err(|e| Error::io(path, e))?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| Error::InvalidInput(format!("fecha anterior a 1970: {e}")))?
        .as_nanos();
    u64::try_from(ns).map_err(|_| Error::InvalidInput("fecha fuera de rango".into()))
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

/// `fuzz_json_red`: un `latest.json`. Si se lee, se escribe y se vuelve a leer
/// igual; solo se ofrecen los enlaces `https://`; y las firmas ilegibles son un
/// error y no un pánico.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    use crate::json_red::{acotado, ida_y_vuelta_bytes, leer};

    let Some(m) = leer::<Manifest>(bytes, "latest.json") else {
        return;
    };
    ida_y_vuelta_bytes(&m);
    if let Some(u) = https_only(m.notes_url.clone()) {
        assert!(u.starts_with("https://"));
    }
    let _ = Version::parse(&m.version);
    for a in m.files.values() {
        if let Err(e) = parse_signature(&a.signature, &m.version, PUBLIC_KEY) {
            acotado(&e.to_string(), bytes, "firma de la actualización");
        }
    }
}

#[cfg(test)]
mod cancelar;
#[cfg(test)]
mod props;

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

    /// La versión «propia» en los tests: la más baja, para que solo cuenten
    /// `current` y lo instalado (y los fixtures no dependan de la del workspace).
    fn propia() -> Version {
        Version::parse("0.0.0").unwrap()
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
        for s in orden {
            assert_eq!(v(s).to_string(), s);
        }
        assert_eq!(v("v0.2.0-beta.1+abc"), v("0.2.0-beta.1"));
        assert_eq!(v("0.2.0-beta.1+abc").to_string(), "0.2.0-beta.1");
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
            ("0.2.0-beta.1", "0.1.4", false),
            ("0.2.0-beta.1", "0.2.0-beta.1", false),
            ("0.2.0-beta.2", "0.2.0-beta.1", false),
            ("0.2.0-beta.1", "0.2.0-beta.2", true),
            ("0.2.0-beta.1", "0.2.0", true),
            ("0.2.0", "0.2.0-beta.1", false),
            ("0.2.0", "0.2.0-rc.1", false),
            ("0.1.4", "0.2.0-beta.1", true),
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
                .check_update_from(&url, instalada, &Package::Unpackaged, propia())
                .await
                .unwrap();
            assert_eq!(
                r.is_some(),
                avisa,
                "{instalada} con el manifiesto {manifiesto}"
            );
            // La de este programa cuenta igual que la declarada.
            let r = core
                .check_update_from(&url, "0.0.0", &Package::Unpackaged, v(instalada))
                .await
                .unwrap();
            assert_eq!(
                r.is_some(),
                avisa,
                "programa {instalada}, manifiesto {manifiesto}"
            );
        }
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

        // Con la versión propia fija: los fixtures no dependen de la del workspace.
        let url = manifest_url();
        let app = Package::AppImage { path: "/x".into() };
        let info = core
            .check_update_from(&url, "0.1.0.r5", &app, propia())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(info.version, "0.2.0");
        assert!(info.can_install());
        assert!(
            core.check_update_from(&url, "0.2.0", &app, propia())
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            core.check_update_from(&url, "0.2.0.r1", &app, propia())
                .await
                .unwrap()
                .is_none()
        );

        let dev = core
            .check_update_from(&url, "0.1.0", &Package::Unpackaged, propia())
            .await
            .unwrap()
            .unwrap();
        assert!(!dev.can_install());
        assert_eq!(dev.download_url(), DOWNLOAD_PAGE);

        // Cada paquete enlaza el suyo y no se instala desde la app.
        for p in &others {
            let info = core
                .check_update_from(&url, "0.1.0", p, propia())
                .await
                .unwrap()
                .unwrap();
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
            .check_update_from(&url, "0.1.0", &Package::Flatpak, propia())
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
            .install_update_with_key(&info, &test_key(), propia())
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
        reject(
            core.install_update_with_key(&info, &test_key(), propia())
                .await,
        );

        // Firma válida, pero con la clave de releases y no la de prueba.
        let info = appimage_info(
            app.clone(),
            format!("{}/bueno", server.uri()),
            "payload.minisig",
        );
        reject(
            core.install_update_with_key(&info, PUBLIC_KEY, propia())
                .await,
        );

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
        reject(
            core.install_update_with_key(&info, &test_key(), propia())
                .await,
        );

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

    /// Cuenta cuántas peticiones llegaron al servidor.
    async fn peticiones(server: &MockServer) -> usize {
        server.received_requests().await.unwrap().len()
    }

    /// Pedidos del AppImage, sin contar las consultas del manifiesto.
    async fn descargas(server: &MockServer) -> usize {
        let pedidos = server.received_requests().await.unwrap();
        pedidos
            .iter()
            .filter(|r| r.url.path() == "/Shard.AppImage")
            .count()
    }

    /// `.update` en los que la instalación se para tras descargar y antes de
    /// verificar, para cancelarla en esa ventana.
    static PAUSAS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

    pub(super) async fn pausa_antes_de_verificar(tmp: &Path) {
        let pausar = PAUSAS.lock().unwrap().iter().any(|p| p == tmp);
        if pausar {
            std::future::pending::<()>().await;
        }
    }

    // Cancelar (soltar el future) con el `.update` ya escrito y sin verificar
    // no lo deja en disco ni deja la tarea sin su `TaskFinished`.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn cancelar_no_deja_el_update_ni_la_tarea_abierta() {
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
        let update = clave_ruta(&app).with_file_name(".Shard.AppImage.update");
        PAUSAS.lock().unwrap().push(update.clone());
        let mut eventos = core.subscribe();

        let info = appimage_info(
            app.clone(),
            format!("{}/Shard.AppImage", server.uri()),
            "payload.minisig",
        );
        let clave = test_key();
        let escrito = async {
            while !update.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            r = core.install_update_with_key(&info, &clave, propia()) => {
                panic!("debía pararse antes de verificar: {r:?}")
            }
            () = escrito => {}
        }

        assert_eq!(restos(tmp.path()), Vec::<String>::new());
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "versión vieja");
        let (mut tarea, mut cerrada) = (None, None);
        while let Ok(ev) = eventos.try_recv() {
            match ev {
                Event::Progress { task_id, .. } => tarea = Some(task_id),
                Event::TaskFinished { task_id, ok, .. } => cerrada = Some((task_id, ok)),
                _ => {}
            }
        }
        let tarea = tarea.expect("la descarga avisa de su progreso");
        assert_eq!(cerrada, Some((tarea, false)));
    }

    /// Restos del archivo temporal junto al AppImage.
    fn restos(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".update"))
            .collect()
    }

    // Las firmas de los fixtures son de `linux-x86_64-appimage`.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn solo_instala_la_version_que_la_firma_nombra() {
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

        // La firma es de la 0.2.0: ninguna otra forma de escribir la versión
        // (ni otra versión, mayor o menor) la hace valer, y se rechaza antes
        // de descargar. Estas se leen y suben sobre la instalada (0.1.0.r5):
        // quien las rechaza es la firma, que no las nombra.
        let firma_no_la_nombra = [
            "v0.2.0", "0.2.0+x", "0.2.0.r0", "0.2.1", "0.2.0 ", " 0.2.0", "0.3.0",
        ];
        // Estas ni se leen o no suben: las frena antes la guarda de versión.
        // Se dejan aquí para que no se instalen por ningún camino.
        let versiones_que_no_valen = ["0.1.9", "0.2.0-beta", "0.2", ""];
        for otra in firma_no_la_nombra.into_iter().chain(versiones_que_no_valen) {
            let mut info = appimage_info(app.clone(), url.clone(), "payload.minisig");
            info.version = otra.into();
            match core
                .install_update_with_key(&info, &test_key(), propia())
                .await
            {
                Err(Error::UpdateRejected(_)) => {}
                other => panic!("{otra:?}: se esperaba rechazo: {other:?}"),
            }
        }
        assert_eq!(peticiones(&server).await, 0, "no debía descargar nada");
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "versión vieja");
        assert_eq!(restos(tmp.path()), Vec::<String>::new());

        // Control: con la versión que nombra la firma sí se instala.
        let info = appimage_info(app.clone(), url, "payload.minisig");
        core.install_update_with_key(&info, &test_key(), propia())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));
    }

    // Una firma buena de una versión que no es mayor que la instalada no
    // vale: nunca se baja de versión, aunque llegue una `UpdateInfo` que no
    // salió de `check_update` (sus campos son públicos).
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn no_instala_una_version_que_no_sube() {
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

        // Firma de la 0.1.9 (válida), pero ya se tiene la 0.1.9 o una mayor.
        for actual in [
            "0.1.9", "0.1.9.r0", "v0.1.9+x", "0.1.9.r1", "0.2.0", "0.2.0.r7", "1.0.0",
        ] {
            let mut info = appimage_info(app.clone(), url.clone(), "payload-0.1.9.minisig");
            info.version = "0.1.9".into();
            info.current = actual.into();
            match core
                .install_update_with_key(&info, &test_key(), propia())
                .await
            {
                Err(Error::UpdateRejected(_)) => {}
                other => panic!("desde {actual}: se esperaba rechazo: {other:?}"),
            }
        }

        // Si la instalada no se lee, no se puede saber si la nueva sube: se
        // rechaza. «0.3.0-beta» es una prerrelease de la 0.3.0, y la 0.1.9
        // sería una bajada.
        for actual in [
            "0.3.0-beta",
            "",
            "dev",
            "1.0",
            "1.0.0-rc.1",
            "0.1.8.x",
            "0.1.8.r",
        ] {
            let mut info = appimage_info(app.clone(), url.clone(), "payload-0.1.9.minisig");
            info.version = "0.1.9".into();
            info.current = actual.into();
            match core
                .install_update_with_key(&info, &test_key(), propia())
                .await
            {
                Err(Error::UpdateRejected(_)) => {}
                other => panic!("desde {actual:?}: se esperaba rechazo: {other:?}"),
            }
        }
        assert_eq!(peticiones(&server).await, 0, "no debía descargar nada");
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "versión vieja");
        assert_eq!(restos(tmp.path()), Vec::<String>::new());

        // Control: desde una menor, la misma firma sí instala. Un `Core` por
        // caso: el mismo recordaría la 0.1.9 recién puesta.
        for actual in ["0.1.8", "0.1.8.r99", "0.0.1"] {
            let nuevo = Core::open(Options {
                data_dir: Some(tmp.path().join(format!("datos-{actual}"))),
                secrets: Some(std::sync::Arc::new(crate::secrets::MemoryStore::default())),
                ..Options::default()
            })
            .await
            .unwrap();
            let mut info = appimage_info(app.clone(), url.clone(), "payload-0.1.9.minisig");
            info.version = "0.1.9".into();
            info.current = actual.into();
            nuevo
                .install_update_with_key(&info, &test_key(), propia())
                .await
                .unwrap_or_else(|e| panic!("desde {actual}: {e}"));
            assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));
            std::fs::write(&app, "versión vieja").unwrap();
        }
    }

    // Sin reiniciar, `current` sigue siendo la versión que corre, no la que
    // hay en disco: tras instalar la 0.2.0, una 0.1.9 bien firmada (mayor que
    // la que corre) no puede sustituirla.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn no_baja_de_lo_que_acaba_de_instalar_sin_reiniciar() {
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

        let mut nueva = appimage_info(app.clone(), url.clone(), "payload.minisig");
        nueva.current = "0.1.0".into();
        core.install_update_with_key(&nueva, &test_key(), propia())
            .await
            .unwrap();
        assert_eq!(peticiones(&server).await, 1);
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));

        // Misma ejecución: la 0.1.9 sube sobre la 0.1.0 que corre, pero ya
        // está la 0.2.0 en disco. Tampoco se reinstala la misma 0.2.0.
        let mut baja = appimage_info(app.clone(), url.clone(), "payload-0.1.9.minisig");
        baja.version = "0.1.9".into();
        baja.current = "0.1.0".into();
        let misma = nueva.clone();
        for info in [baja, misma] {
            match core
                .install_update_with_key(&info, &test_key(), propia())
                .await
            {
                // Nombra la versión con la que compara (la recordada), no `current`.
                Err(Error::UpdateRejected(m)) => assert!(m.contains("(0.2.0)"), "{m}"),
                otro => panic!("{}: se esperaba rechazo: {otro:?}", info.version),
            }
        }
        assert_eq!(peticiones(&server).await, 1, "no debía pedir nada más");
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));
        assert_eq!(restos(tmp.path()), Vec::<String>::new());

        // El mismo archivo con otro nombre (`..`, o un enlace) tampoco baja.
        std::fs::create_dir(tmp.path().join("sub")).unwrap();
        let mut otros_nombres = vec![tmp.path().join("sub").join("..").join("Shard.AppImage")];
        #[cfg(unix)]
        {
            let enlace = tmp.path().join("sub").join("enlace.AppImage");
            std::os::unix::fs::symlink(&app, &enlace).unwrap();
            otros_nombres.push(enlace);
        }
        for ruta in otros_nombres {
            let mut baja = appimage_info(ruta.clone(), url.clone(), "payload-0.1.9.minisig");
            baja.version = "0.1.9".into();
            baja.current = "0.1.0".into();
            match core
                .install_update_with_key(&baja, &test_key(), propia())
                .await
            {
                Err(Error::UpdateRejected(_)) => {}
                otro => panic!("{}: se esperaba rechazo: {otro:?}", ruta.display()),
            }
            // La consulta tampoco la ofrece.
            let package = Package::AppImage { path: ruta.clone() };
            assert_eq!(
                core.version_minima(&package, Version::parse("0.1.0").unwrap(), propia())
                    .await,
                Version::parse("0.2.0").unwrap(),
                "{}",
                ruta.display()
            );
        }
        assert_eq!(peticiones(&server).await, 1, "no debía pedir nada más");
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));

        // Otro AppImage (otra ruta) no hereda lo recordado.
        let otro = tmp.path().join("Otro.AppImage");
        std::fs::write(&otro, "versión vieja").unwrap();
        let mut info = appimage_info(otro.clone(), url, "payload-0.1.9.minisig");
        info.version = "0.1.9".into();
        info.current = "0.1.0".into();
        core.install_update_with_key(&info, &test_key(), propia())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&otro).unwrap(), fixture("payload.AppImage"));
    }

    // Instalar a través de un enlace sustituye el archivo al que apunta, no
    // el enlace, y lo anota con la ruta real: por la ruta real tampoco baja.
    #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn instalar_por_un_enlace_sustituye_el_destino() {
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
        let enlace = tmp.path().join("enlace.AppImage");
        std::os::unix::fs::symlink(&app, &enlace).unwrap();
        let url = format!("{}/Shard.AppImage", server.uri());

        let mut nueva = appimage_info(enlace.clone(), url.clone(), "payload.minisig");
        nueva.current = "0.1.0".into();
        let devuelta = core
            .install_update_with_key(&nueva, &test_key(), propia())
            .await
            .unwrap();
        assert_eq!(devuelta, enlace);
        assert!(std::fs::symlink_metadata(&enlace).unwrap().is_symlink());
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));

        let mut baja = appimage_info(app.clone(), url, "payload-0.1.9.minisig");
        baja.version = "0.1.9".into();
        baja.current = "0.1.0".into();
        match core
            .install_update_with_key(&baja, &test_key(), propia())
            .await
        {
            Err(Error::UpdateRejected(_)) => {}
            otro => panic!("se esperaba rechazo: {otro:?}"),
        }
        assert_eq!(restos(tmp.path()), Vec::<String>::new());
    }

    // Dos instalaciones a la vez sobre el mismo AppImage: la lenta y menor no
    // puede acabar la última y dejar en disco una bajada. Se serializan: la
    // segunda ve lo que dejó la primera y se rechaza antes de descargar.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn dos_instalaciones_a_la_vez_no_bajan() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(url_path("/rapida.AppImage"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(fixture("payload.AppImage")))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(url_path("/lenta.AppImage"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(fixture("payload.AppImage"))
                    .set_delay(std::time::Duration::from_millis(300)),
            )
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let app = tmp.path().join("Shard.AppImage");
        std::fs::write(&app, "versión vieja").unwrap();

        let mut sube = appimage_info(
            app.clone(),
            format!("{}/rapida.AppImage", server.uri()),
            "payload.minisig",
        );
        sube.current = "0.1.0".into();
        let mut baja = appimage_info(
            app.clone(),
            format!("{}/lenta.AppImage", server.uri()),
            "payload-0.1.9.minisig",
        );
        baja.version = "0.1.9".into();
        baja.current = "0.1.0".into();

        let key = test_key();
        let (a, b) = tokio::join!(
            core.install_update_with_key(&sube, &key, propia()),
            core.install_update_with_key(&baja, &key, propia()),
        );
        a.unwrap();
        match b {
            Err(Error::UpdateRejected(_)) => {}
            otro => panic!("la 0.1.9 debía rechazarse: {otro:?}"),
        }
        assert_eq!(peticiones(&server).await, 1, "la rechazada no descarga");
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));
        assert_eq!(restos(tmp.path()), Vec::<String>::new());
        assert_eq!(
            core.version_minima(&sube.package, Version::parse("0.1.0").unwrap(), propia())
                .await,
            Version::parse("0.2.0").unwrap()
        );
    }

    // `check_update` tampoco ofrece lo que no supera lo ya instalado.
    #[tokio::test]
    async fn la_consulta_no_ofrece_lo_que_no_supera_lo_instalado() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let app = Package::AppImage {
            path: tmp.path().join("Shard.AppImage"),
        };
        let otro = Package::AppImage {
            path: tmp.path().join("Otro.AppImage"),
        };
        // El mismo archivo por otro nombre (`..`) es la misma clave.
        std::fs::create_dir(tmp.path().join("sub")).unwrap();
        let por_otro_nombre = Package::AppImage {
            path: tmp.path().join("sub").join("..").join("Shard.AppImage"),
        };
        core.inner.instaladas.lock().unwrap().insert(
            clave_ruta(&tmp.path().join("Shard.AppImage")),
            Version::parse("0.2.0").unwrap(),
        );

        let url = format!("{}/latest.json", server.uri());
        for (manifiesto, avisa) in [
            ("0.1.9", false),
            ("0.2.0", false),
            ("0.2.0.r1", true),
            ("0.3.0", true),
        ] {
            server.reset().await;
            Mock::given(method("GET"))
                .and(url_path("/latest.json"))
                .respond_with(ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"schema": 1, "version": manifiesto, "files": {}}),
                ))
                .mount(&server)
                .await;
            for p in [&app, &por_otro_nombre] {
                let r = core
                    .check_update_from(&url, "0.1.0", p, propia())
                    .await
                    .unwrap();
                assert_eq!(
                    r.is_some(),
                    avisa,
                    "{manifiesto} sobre lo instalado en {p:?}"
                );
            }
            // Sin paquete instalable por la app o en otra ruta, solo cuenta la que corre.
            for p in [&otro, &Package::Unpackaged] {
                let r = core
                    .check_update_from(&url, "0.1.0", p, propia())
                    .await
                    .unwrap();
                assert!(r.is_some(), "{manifiesto} en {p:?}");
            }
        }
    }

    #[test]
    fn la_version_propia_se_lee() {
        assert_eq!(
            version_propia().unwrap().to_string(),
            env!("CARGO_PKG_VERSION")
        );
    }

    // `current` es un campo público de `UpdateInfo`: declararlo bajo no deja
    // instalar una versión bien firmada por debajo de la de este programa,
    // ni la consulta la ofrece.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn no_baja_de_la_version_de_este_programa() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(url_path("/Shard.AppImage"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(fixture("payload.AppImage")))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(url_path("/latest.json"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"schema": 1, "version": "0.1.9", "files": {}}),
                ),
            )
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let app = tmp.path().join("Shard.AppImage");
        std::fs::write(&app, "versión vieja").unwrap();
        let url = format!("{}/Shard.AppImage", server.uri());
        let manifiesto = format!("{}/latest.json", server.uri());

        // Firma buena de la 0.1.9, `current` declarado 0.1.0 y este programa
        // en la 0.1.9 o más.
        let mut info = appimage_info(app.clone(), url, "payload-0.1.9.minisig");
        info.version = "0.1.9".into();
        info.current = "0.1.0".into();
        for programa in ["0.1.9", "0.2.0", "0.2.0.r3"] {
            let programa = Version::parse(programa).unwrap();
            match core
                .install_update_with_key(&info, &test_key(), programa.clone())
                .await
            {
                // El mensaje nombra la versión con la que de verdad compara.
                Err(Error::UpdateRejected(m)) => {
                    assert!(m.contains(&format!("({programa})")), "{programa}: {m}")
                }
                otro => panic!("{programa}: se esperaba rechazo: {otro:?}"),
            }
            let r = core
                .check_update_from(&manifiesto, "0.1.0", &info.package, programa.clone())
                .await
                .unwrap();
            assert!(r.is_none(), "{programa}: la consulta la ofrece");
        }
        let descargas = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == "/Shard.AppImage")
            .count();
        assert_eq!(descargas, 0, "no debía descargar nada");
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "versión vieja");
        assert_eq!(restos(tmp.path()), Vec::<String>::new());

        // Control: con este programa por debajo, la misma sí se instala.
        core.install_update_with_key(&info, &test_key(), Version::parse("0.1.8").unwrap())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));
    }

    // El caso real de #255: la interfaz instala la 0.2.0 y otro proceso (otra
    // `shard update --install`) trae un manifiesto viejo pero bien firmado. Es
    // otro `Core` sobre la misma carpeta de datos: no comparte memoria.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn otro_proceso_no_baja_de_lo_que_se_instalo() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(url_path("/Shard.AppImage"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(fixture("payload.AppImage")))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(url_path("/latest.json"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"schema": 1, "version": "0.1.9", "files": {}}),
                ),
            )
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Shard.AppImage");
        std::fs::write(&app, "versión vieja").unwrap();
        let url = format!("{}/Shard.AppImage", server.uri());
        let manifiesto = format!("{}/latest.json", server.uri());

        let mut nueva = appimage_info(app.clone(), url.clone(), "payload.minisig");
        nueva.current = "0.1.0".into();
        core(tmp.path())
            .await
            .install_update_with_key(&nueva, &test_key(), propia())
            .await
            .unwrap();

        let otro = core(tmp.path()).await;
        let mut baja = appimage_info(app.clone(), url, "payload-0.1.9.minisig");
        baja.version = "0.1.9".into();
        baja.current = "0.1.0".into();
        match otro
            .install_update_with_key(&baja, &test_key(), propia())
            .await
        {
            Err(Error::UpdateRejected(m)) => assert!(m.contains("(0.2.0)"), "{m}"),
            r => panic!("se esperaba rechazo: {r:?}"),
        }
        let oferta = otro
            .check_update_from(&manifiesto, "0.1.0", &baja.package, propia())
            .await
            .unwrap();
        assert!(oferta.is_none(), "la consulta ofrece una bajada");
        assert_eq!(descargas(&server).await, 1, "no debía descargar de nuevo");
        assert_eq!(std::fs::read(&app).unwrap(), fixture("payload.AppImage"));
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    /// Lo que anota la instalación, a mano: `app` con la fecha fija de 2001.
    fn anota(core: &Core, app: &Path, version: &str, mtime_extra: u64, path: &Path) {
        let f = std::fs::File::options().write(true).open(app).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .unwrap();
        drop(f);
        let anotada = Instalada {
            version: version.into(),
            path: clave_ruta(path),
            mtime_ns: mtime_ns(app).unwrap() + mtime_extra,
        };
        std::fs::write(
            core.paths().update_installed_file(),
            serde_json::to_vec(&anotada).unwrap(),
        )
        .unwrap();
    }

    fn paquete(path: &Path) -> Package {
        Package::AppImage {
            path: path.to_owned(),
        }
    }

    // Lo anotado por otro proceso solo vale mientras el AppImage sea el
    // mismo: otra fecha, otra ruta, una versión ilegible o un archivo roto o
    // ausente se comportan como antes de existir el archivo.
    #[tokio::test]
    async fn lo_anotado_solo_vale_para_el_mismo_appimage() {
        let tmp = tempfile::tempdir().unwrap();
        let core = core(tmp.path()).await;
        let app = tmp.path().join("Shard.AppImage");
        let otro = tmp.path().join("Otro.AppImage");
        std::fs::write(&app, "a").unwrap();
        std::fs::write(&otro, "b").unwrap();
        let actual = v("0.1.0");

        // Sin archivo.
        assert_eq!(
            core.version_minima(&paquete(&app), actual.clone(), propia())
                .await,
            actual
        );
        // El mismo archivo: cuenta.
        anota(&core, &app, "0.2.0", 0, &app);
        assert_eq!(
            core.version_minima(&paquete(&app), actual.clone(), propia())
                .await,
            v("0.2.0")
        );
        // También por otro nombre del mismo archivo (`..`).
        std::fs::create_dir(tmp.path().join("sub")).unwrap();
        let rodeo = tmp.path().join("sub").join("..").join("Shard.AppImage");
        assert_eq!(
            core.version_minima(&paquete(&rodeo), actual.clone(), propia())
                .await,
            v("0.2.0")
        );
        // Otra fecha: lo reinstalaron a mano.
        anota(&core, &app, "0.2.0", 1, &app);
        assert_eq!(
            core.version_minima(&paquete(&app), actual.clone(), propia())
                .await,
            actual
        );
        // Otra ruta: lo anotado es de otro AppImage.
        anota(&core, &app, "0.2.0", 0, &app);
        assert_eq!(
            core.version_minima(&paquete(&otro), actual.clone(), propia())
                .await,
            actual
        );
        // Versión que no se lee.
        anota(&core, &app, "dos", 0, &app);
        assert_eq!(
            core.version_minima(&paquete(&app), actual.clone(), propia())
                .await,
            actual
        );
        // Archivo roto o con otra forma.
        for basura in ["", "{", "[]", "{\"version\": 2}", "\u{0}\u{1}"] {
            std::fs::write(core.paths().update_installed_file(), basura).unwrap();
            assert_eq!(
                core.version_minima(&paquete(&app), actual.clone(), propia())
                    .await,
                actual,
                "{basura:?}"
            );
        }
        // Un AppImage que ya no existe no cuenta, y tampoco rompe nada.
        anota(&core, &app, "0.2.0", 0, &app);
        std::fs::remove_file(&app).unwrap();
        assert_eq!(
            core.version_minima(&paquete(&app), actual.clone(), propia())
                .await,
            actual
        );
        // Lo declarado y lo propio siguen mandando si son mayores.
        anota(&core, &otro, "0.2.0", 0, &otro);
        assert_eq!(
            core.version_minima(&paquete(&otro), v("0.3.0"), propia())
                .await,
            v("0.3.0")
        );
        assert_eq!(
            core.version_minima(&paquete(&otro), actual.clone(), v("0.4.0"))
                .await,
            v("0.4.0")
        );
    }

    // Si Sebas pone otro AppImage a mano (otra fecha), lo que se anotó al
    // instalar la 0.2.0 ya no lo bloquea: se puede instalar una 0.1.9 firmada.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn una_reinstalacion_a_mano_no_queda_bloqueada() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(url_path("/Shard.AppImage"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(fixture("payload.AppImage")))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Shard.AppImage");
        std::fs::write(&app, "versión vieja").unwrap();
        let url = format!("{}/Shard.AppImage", server.uri());
        let mut nueva = appimage_info(app.clone(), url.clone(), "payload.minisig");
        nueva.current = "0.1.0".into();
        core(tmp.path())
            .await
            .install_update_with_key(&nueva, &test_key(), propia())
            .await
            .unwrap();

        // Otro AppImage en la misma ruta, con su propia fecha.
        std::fs::write(&app, "puesto a mano").unwrap();
        let f = std::fs::File::options().write(true).open(&app).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        drop(f);

        let otro = core(tmp.path()).await;
        let mut baja = appimage_info(app.clone(), url, "payload-0.1.9.minisig");
        baja.version = "0.1.9".into();
        baja.current = "0.1.0".into();
        otro.install_update_with_key(&baja, &test_key(), propia())
            .await
            .unwrap();
        assert_eq!(peticiones(&server).await, 2);
    }

    #[derive(Debug, Clone, Copy)]
    enum Caso {
        Mismo,
        OtraFecha,
        OtraRuta,
        VersionIlegible,
    }

    // Con versiones cualquiera: si lo anotado vale para este AppImage, nunca
    // se instala algo menor o igual que max(actual, propia, anotada); si no
    // vale (otra fecha, otra ruta, versión ilegible), solo cuentan actual y
    // propia. La consulta es la misma `version_minima` que usa la instalación.
    #[test]
    fn nunca_instala_menos_que_lo_anotado() {
        use proptest::prelude::*;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let core = rt.block_on(core(tmp.path()));
        let app = tmp.path().join("Shard.AppImage");
        let otro = tmp.path().join("Otro.AppImage");
        std::fs::write(&app, "viejo").unwrap();
        std::fs::write(&otro, "otro").unwrap();

        // Estables, con revisión y pre-releases (que no llevan revisión).
        let version = || {
            let pre = prop::sample::select(&["", "", "beta.1", "beta.2", "rc.1"][..]);
            (0u64..4, 0u64..4, 0u64..4, 0u64..3, pre).prop_map(|(a, b, c, r, pre)| {
                if pre.is_empty() {
                    Version::estable([a, b, c, r])
                } else {
                    Version::parse(&format!("{a}.{b}.{c}-{pre}")).unwrap()
                }
            })
        };
        let caso = prop_oneof![
            Just(Caso::Mismo),
            Just(Caso::OtraFecha),
            Just(Caso::OtraRuta),
            Just(Caso::VersionIlegible),
        ];
        let mut runner = proptest::test_runner::TestRunner::new(crate::proptest_util::config(96));
        runner
            .run(
                &(version(), version(), version(), version(), caso),
                |(actual, propia, anotada, nueva, caso)| {
                    let (mtime_extra, ruta, texto) = match caso {
                        Caso::Mismo => (0, &app, anotada.to_string()),
                        Caso::OtraFecha => (1, &app, anotada.to_string()),
                        Caso::OtraRuta => (0, &otro, anotada.to_string()),
                        Caso::VersionIlegible => (0, &app, "x.y".to_owned()),
                    };
                    anota(&core, &app, &texto, mtime_extra, ruta);
                    let esperada = match caso {
                        Caso::Mismo => actual.clone().max(propia.clone()).max(anotada),
                        _ => actual.clone().max(propia.clone()),
                    };
                    let minima = rt.block_on(core.version_minima(
                        &paquete(&app),
                        actual.clone(),
                        propia.clone(),
                    ));
                    prop_assert_eq!(&minima, &esperada);

                    // La instalación lo respeta: rechaza sin descargar si no sube.
                    let mut info = appimage_info(
                        app.clone(),
                        "http://127.0.0.1:9/Shard.AppImage".into(),
                        "payload.minisig",
                    );
                    info.current = actual.to_string();
                    info.version = nueva.to_string();
                    let r = rt.block_on(core.install_update_with_key(&info, &test_key(), propia));
                    let rechazo_por_version = matches!(
                        &r,
                        Err(Error::UpdateRejected(m)) if m.contains("no es mayor que la instalada")
                    );
                    prop_assert_eq!(rechazo_por_version, nueva <= esperada, "{:?}", r);
                    if nueva <= esperada {
                        let Err(Error::UpdateRejected(m)) = r else {
                            unreachable!()
                        };
                        prop_assert!(m.contains(&format!("({esperada})")), "{}", m);
                    }
                    prop_assert_eq!(std::fs::read_to_string(&app).unwrap(), "viejo");
                    Ok(())
                },
            )
            .unwrap();
    }
}
