//! Instancias «Bedrock» (docs/bedrock.md). Shard no incluye, no descarga ni modifica el
//! juego, y no guarda cuentas: cada motor hace su propio login. Shard detecta el motor que
//! el usuario tiene, ofrece instalarlo (con verificación, si el motor la permite) y lo abre.
//!
//! La instancia guarda el motor en `game.loader_version` y la versión del juego en `game.mc`:
//! [`LATEST`] («la que tenga el motor»), [`PREVIEW`] o una build concreta si el motor deja
//! elegir. No tiene Java, `game/` ni mods: los mundos viven donde los guarda el motor.
//!
//! Dos formas de abrir ([`Launch`]):
//! - **Proceso propio**: Shard ve el PID, el log y el código de salida.
//! - **Entrega**: Shard abre el juego (URI o app) y deja de seguirlo.

pub mod blockintosh;
pub mod bol;
pub mod content;
pub mod curseforge;
pub mod host;
pub mod mcpelauncher;
#[cfg(test)]
mod tests;
pub mod windows_store;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::instance::{GameVersion, Instance, LoaderKind, NewInstance};
use crate::launcher::Core;
use crate::notice::{self, Notice};
use crate::{Error, Result};

pub use host::{Host, Os};

/// `game.mc` de una instancia que usa la versión que tenga el motor.
pub const LATEST: &str = "latest";
/// `game.mc` de una instancia que abre la versión Preview (si el motor la tiene).
pub const PREVIEW: &str = "preview";

/// Motores que Shard sabe abrir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineId {
    /// El juego de la Microsoft Store (Windows).
    WindowsStore,
    /// Port de la versión de Windows para Linux (github.com/Wyze3306/BedrockOnLinux).
    BedrockOnLinux,
    /// Port de la versión de Windows para macOS (blockintosh.multision.dev).
    Blockintosh,
    /// La versión de Android con la licencia de Google Play (Linux y macOS).
    Mcpelauncher,
}

/// Todos, en el orden en que se muestran.
pub const ENGINES: [EngineId; 4] = [
    EngineId::WindowsStore,
    EngineId::BedrockOnLinux,
    EngineId::Blockintosh,
    EngineId::Mcpelauncher,
];

/// El motor con el que se crea una instancia Bedrock si no se elige: el primero de `ENGINES`
/// que sirve en este sistema y no es la vía Android. `None` en un sistema sin ninguno.
pub fn default_engine(os: Os) -> Option<EngineId> {
    ENGINES
        .into_iter()
        .find(|e| e.available_on(os) && !e.android())
}

impl EngineId {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineId::WindowsStore => "windows_store",
            EngineId::BedrockOnLinux => "bedrock_on_linux",
            EngineId::Blockintosh => "blockintosh",
            EngineId::Mcpelauncher => "mcpelauncher",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        ENGINES
            .into_iter()
            .find(|e| e.as_str().eq_ignore_ascii_case(s.trim()))
    }

    pub fn parse_or_err(s: &str) -> Result<Self> {
        Self::parse(s).ok_or_else(|| {
            let ids: Vec<_> = ENGINES.iter().map(|e| e.as_str()).collect();
            Error::InvalidInput(format!(
                "unknown Bedrock engine: '{s}' (valid: {})",
                ids.join(", ")
            ))
        })
    }

    /// Nombre para mostrar.
    pub fn name(self) -> &'static str {
        match self {
            EngineId::WindowsStore => "Microsoft Store",
            EngineId::BedrockOnLinux => "BedrockOnLinux",
            EngineId::Blockintosh => "Blockintosh",
            EngineId::Mcpelauncher => "mcpelauncher",
        }
    }

    /// Funciona en este sistema.
    pub fn available_on(self, os: Os) -> bool {
        match self {
            EngineId::WindowsStore => os == Os::Windows,
            EngineId::BedrockOnLinux => os == Os::Linux,
            EngineId::Blockintosh => os == Os::Mac,
            EngineId::Mcpelauncher => matches!(os, Os::Linux | Os::Mac),
        }
    }

    /// Deja elegir la build desde Shard. En los demás la elige el motor (o la Store).
    pub fn chooses_version(self) -> bool {
        self == EngineId::BedrockOnLinux
    }

    /// Cómo se abre: proceso propio o entrega.
    pub fn launch_kind(self) -> LaunchKind {
        match self {
            EngineId::BedrockOnLinux => LaunchKind::Process,
            EngineId::WindowsStore | EngineId::Blockintosh | EngineId::Mcpelauncher => {
                LaunchKind::Handoff
            }
        }
    }

    /// Shard instala packs y mundos en este motor. Blockintosh los guarda por perfil (Shard no
    /// sabe cuál usa la instancia) y en macOS mcpelauncher tampoco se toca: se importan desde
    /// la app del motor (docs/bedrock.md, «Contenido»).
    pub fn installs_content(self, os: Os) -> bool {
        !matches!(
            (self, os),
            (EngineId::Blockintosh, _) | (EngineId::Mcpelauncher, Os::Mac)
        )
    }

    /// Usa la licencia de Android, que va por detrás de la versión actual.
    pub fn android(self) -> bool {
        self == EngineId::Mcpelauncher
    }

    /// Versión del motor con la que se probó el contrato (argumentos, salida). Si la
    /// detectada es de otra serie mayor, se avisa y se deja intentar igual.
    pub fn tested_version(self) -> Option<&'static str> {
        match self {
            EngineId::BedrockOnLinux => Some("3.0.2"),
            EngineId::Blockintosh => Some("0.7.1"),
            EngineId::Mcpelauncher => Some("1.8.8"),
            EngineId::WindowsStore => None,
        }
    }

    /// Cómo instalarlo si no está.
    pub fn install_hint(self) -> InstallHint {
        match self {
            EngineId::WindowsStore => InstallHint::Store {
                uri: windows_store::store_uri(false),
            },
            EngineId::BedrockOnLinux => InstallHint::Verified {
                url: "https://github.com/Wyze3306/BedrockOnLinux/releases/latest".into(),
            },
            EngineId::Blockintosh => InstallHint::Verified {
                url: "https://blockintosh.multision.dev".into(),
            },
            EngineId::Mcpelauncher => InstallHint::Page {
                url: "https://mcpelauncher.readthedocs.io/en/latest/getting_started/index.html"
                    .into(),
            },
        }
    }
}

impl std::fmt::Display for EngineId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Id de producto de Minecraft for Windows en la Microsoft Store.
pub const STORE_PRODUCT_ID: &str = "9NBLGGH2JHXJ";
/// Id de producto de Minecraft Preview for Windows (otra ficha, otro paquete).
pub const PREVIEW_STORE_PRODUCT_ID: &str = "9P5X4QVLC2XR";

/// Aviso fijo de la vía Android.
pub const ANDROID_WARNING: &str = "This build lags behind the current version: you may not be able to join \
                                   Realms or up-to-date servers.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchKind {
    /// Shard lanza el proceso y lo sigue (log, código de salida, tiempo de juego).
    Process,
    /// Shard abre el juego y deja de seguirlo.
    Handoff,
}

/// Cómo está instalado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// Un ejecutable en el `PATH` (paquete del sistema).
    Path,
    Flatpak,
    AppImage,
    /// Una app de macOS (`.app`).
    App,
    /// Paquete de la Microsoft Store.
    Store,
}

/// Un motor encontrado en el sistema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Detected {
    /// Ejecutable, AppImage o `.app`; en un Flatpak, el id de la app.
    pub path: PathBuf,
    /// Versión del motor (o del paquete de Minecraft en la Store), si se pudo leer.
    pub version: Option<String>,
    pub via: Via,
    /// Solo la Store: versión del paquete de Preview, que se instala aparte. `version` es
    /// siempre la de Minecraft; si solo está Preview, `version` es `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_version: Option<String>,
}

/// Cómo se instala un motor que falta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InstallHint {
    /// Shard lo descarga y lo comprueba (`shard bedrock install <motor>`).
    Verified { url: String },
    /// Ficha de la Microsoft Store.
    Store { uri: String },
    /// Página con las instrucciones («Cómo instalar»).
    Page { url: String },
}

/// Estado de un motor, para `shard bedrock engines` y el selector de la UI.
#[derive(Debug, Clone, Serialize)]
pub struct EngineStatus {
    pub id: EngineId,
    pub name: &'static str,
    /// Funciona en este sistema.
    pub available: bool,
    pub detected: Option<Detected>,
    pub install: InstallHint,
    pub chooses_version: bool,
    pub launch: LaunchKind,
    /// Aviso fijo del motor (vía Android).
    pub warning: Option<&'static str>,
    /// Aviso sobre lo detectado: la versión es de otra serie mayor que la probada, o (Store)
    /// un paquete registrado cuyos archivos no están.
    pub version_warning: Option<String>,
    /// El mismo aviso con su tipo estable (para que la UI lo traduzca).
    pub version_warning_notice: Option<Notice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Release,
    Preview,
}

/// Una versión del juego que el motor puede instalar o abrir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameBuild {
    pub id: String,
    pub channel: Channel,
    /// Ya está instalada en el motor.
    pub installed: bool,
}

/// Cómo abrir una instancia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// Proceso propio: Shard lo sigue como a Java. `setup` son los argumentos (del mismo
    /// programa) que se ejecutan antes y tienen que terminar bien: dejar elegida la build.
    Process {
        program: PathBuf,
        args: Vec<String>,
        setup: Option<Vec<String>>,
    },
    /// Entrega: Shard lo abre y deja de seguirlo.
    Handoff(Handoff),
}

/// Lo que se abre en una entrega.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    /// URIs (`minecraft:`) que se prueban en orden hasta que el sistema acepta uno.
    Uri(Vec<String>),
    /// Una app de macOS por su bundle id (`open -b`).
    Bundle(String),
    /// Una app o un programa concreto (`open -a` en macOS; directo en los demás).
    App(PathBuf),
    /// Un programa con sus argumentos que sigue solo (`flatpak run <id>`); Shard no lo espera.
    Program(PathBuf, Vec<String>),
}

impl std::fmt::Display for Handoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Handoff::Uri(u) => f.write_str(&u.join(" or ")),
            Handoff::Bundle(b) => write!(f, "open -b {b}"),
            Handoff::App(p) => write!(f, "{}", p.display()),
            Handoff::Program(p, args) => {
                write!(f, "{}", p.display())?;
                args.iter().try_for_each(|a| write!(f, " {a}"))
            }
        }
    }
}

/// Motor de una instancia Bedrock (su `loader_version`).
pub fn engine_of(game: &GameVersion) -> Result<EngineId> {
    match (game.loader, game.loader_version.as_deref()) {
        (LoaderKind::Bedrock, Some(e)) => EngineId::parse_or_err(e),
        (LoaderKind::Bedrock, None) => Err(Error::InvalidInput(
            "a Bedrock instance needs an engine: use `shard instance create <name> --bedrock <engine>`"
                .into(),
        )),
        (other, _) => Err(Error::InvalidInput(format!(
            "not a Bedrock instance (it is {})",
            other.as_str()
        ))),
    }
}

/// Reglas de una instancia Bedrock que no necesitan mirar el sistema: el motor existe, y
/// solo un motor que deja elegir acepta una build concreta.
pub fn check_game(game: &GameVersion) -> Result<()> {
    let engine = engine_of(game)?;
    let mc = game.mc.as_str();
    if mc.trim().is_empty() {
        return Err(Error::InvalidInput(
            "the Bedrock version is missing (`latest` = whatever the engine has)".into(),
        ));
    }
    if mc != LATEST && mc != PREVIEW && !engine.chooses_version() {
        return Err(Error::InvalidInput(format!(
            "{engine} does not let Shard pick the version: use `{LATEST}` or `{PREVIEW}`"
        )));
    }
    Ok(())
}

/// Serie mayor de una versión (`3.0.2` → `3`, `v0.7.1-beta.85` → `0.7`). En `0.x` la serie
/// incluye el segundo número: en esa etapa cada menor puede romper.
fn series(v: &str) -> Option<String> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let mut parts = v.split(['.', '-', '+', ' ']);
    let major = parts.next()?.parse::<u32>().ok()?;
    if major == 0 {
        let minor = parts.next()?.parse::<u32>().ok()?;
        Some(format!("0.{minor}"))
    } else {
        Some(major.to_string())
    }
}

/// Aviso si `detected` es de otra serie mayor que la probada.
pub fn version_warning(engine: EngineId, detected: Option<&str>) -> Option<Notice> {
    let tested = engine.tested_version()?;
    let found = detected?;
    let (a, b) = (series(tested)?, series(found)?);
    (a != b).then(|| notice::bedrock_version_untested(engine, tested, found))
}

impl Core {
    /// Datos de Shard para los motores (`bedrock/`): AppImages instalados, etc.
    pub fn bedrock_dir(&self) -> PathBuf {
        self.paths().root().join("bedrock")
    }

    fn bedrock_host(&self) -> Host {
        Host::current(self.bedrock_dir())
    }

    /// Todos los motores, con lo que se sabe de cada uno en este sistema.
    pub async fn bedrock_engines(&self) -> Vec<EngineStatus> {
        engines_with(&self.bedrock_host()).await
    }

    /// Estado de un motor.
    pub async fn bedrock_engine(&self, engine: EngineId) -> EngineStatus {
        status(engine, &self.bedrock_host()).await
    }

    /// Versiones que el motor puede abrir. Vacía si el motor no deja elegir.
    pub async fn bedrock_versions(&self, engine: EngineId) -> Result<Vec<GameBuild>> {
        let host = self.bedrock_host();
        if !engine.chooses_version() {
            return Ok(Vec::new());
        }
        let detected = installed(engine, &host).await?;
        host::versions(engine, &host, &detected).await
    }

    /// Crea una instancia Bedrock. `build` = `None` usa la versión que tenga el motor.
    pub async fn create_bedrock_instance(
        &self,
        name: &str,
        engine: EngineId,
        build: Option<&str>,
    ) -> Result<Instance> {
        self.create_instance(NewInstance {
            name: name.to_owned(),
            game: GameVersion {
                mc: build.unwrap_or(LATEST).to_owned(),
                loader: LoaderKind::Bedrock,
                loader_version: Some(engine.as_str().to_owned()),
            },
        })
        .await
    }

    /// Cómo abrir la instancia. Falla si el motor no sirve en este sistema o no está.
    pub async fn bedrock_launch(&self, instance: &Instance) -> Result<Launch> {
        let host = self.bedrock_host();
        let engine = engine_of(&instance.game)?;
        let detected = match engine {
            // Minecraft y Preview son paquetes distintos: cada instancia pide el suyo.
            EngineId::WindowsStore if engine.available_on(host.os) => {
                windows_store::detect_for(&host, instance).await?
            }
            _ => installed(engine, &host).await?,
        };
        host::launch(engine, &host, &detected, instance).await
    }

    /// Instala un motor que Shard sabe descargar y comprobar (`InstallHint::Verified`).
    /// Devuelve el motor ya detectado.
    pub async fn install_bedrock_engine(&self, engine: EngineId) -> Result<Detected> {
        self.install_bedrock_engine_from(engine, None).await
    }

    /// Como [`Self::install_bedrock_engine`], con otra URL de la release (tests).
    pub(crate) async fn install_bedrock_engine_from(
        &self,
        engine: EngineId,
        url: Option<&str>,
    ) -> Result<Detected> {
        let host = self.bedrock_host();
        if !engine.available_on(host.os) {
            return Err(Error::InvalidInput(format!(
                "{engine} does not work on this system"
            )));
        }
        match engine {
            EngineId::BedrockOnLinux => {
                self.install_bol(&host, url.unwrap_or(bol::LATEST_RELEASE_URL))
                    .await?
            }
            EngineId::Blockintosh => {
                self.install_blockintosh(&host, url.unwrap_or(blockintosh::appcast_url()))
                    .await?
            }
            other => {
                return Err(Error::InvalidInput(format!(
                    "Shard does not install {other}: {}",
                    match other.install_hint() {
                        InstallHint::Store { uri } => uri,
                        InstallHint::Page { url } | InstallHint::Verified { url } => url,
                    }
                )));
            }
        }
        host::detect(engine, &host).await.ok_or_else(|| {
            Error::InvalidInput(format!(
                "{engine} was installed but does not answer --version"
            ))
        })
    }

    /// Baja el zip de Blockintosh de su feed de Sparkle, comprueba su firma Ed25519 con la
    /// clave publicada y lo deja en `/Applications` (o `~/Applications`). Desde ahí Sparkle
    /// lo actualiza. La firma es del archivo entero: el zip (~900 MB) se tiene en memoria.
    async fn install_blockintosh(&self, host: &Host, appcast_url: &str) -> Result<()> {
        use crate::events::{Event, ProgressUnit, TaskGuard};
        let appcast = {
            let resp = self.http().send(|c| c.get(appcast_url)).await?;
            crate::net::leer_texto(crate::net::check_status(resp)?).await?
        };
        let item = blockintosh::newest(&appcast).ok_or_else(|| {
            Error::VersionNotFound("Blockintosh: the appcast has no versions".into())
        })?;
        let task_id = crate::install::next_task_id();
        let tarea = TaskGuard::new(&self.inner.events, task_id);
        let result = async {
            let mut resp = crate::net::check_status(self.http().send(|c| c.get(&item.url)).await?)?;
            let mut data = Vec::with_capacity(item.length.min(2 << 30) as usize);
            while let Some(chunk) = resp.chunk().await? {
                data.extend_from_slice(&chunk);
                self.inner.events.emit(Event::Progress {
                    task_id,
                    owner: None,
                    stage: "bedrock_engine_download".into(),
                    done: data.len() as u64,
                    total: item.length,
                    unit: ProgressUnit::Bytes,
                });
            }
            blockintosh::verify(&data, &item.signature, blockintosh::PUBLIC_KEY)?;
            let dir = host.data.join("downloads");
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| Error::io(&dir, e))?;
            let zip = dir.join(format!(
                "Blockintosh-{}-build{}.zip",
                item.version, item.build
            ));
            tokio::fs::write(&zip, &data)
                .await
                .map_err(|e| Error::io(&zip, e))?;
            drop(data);
            let r = blockintosh::unpack(host, &zip).await;
            let _ = tokio::fs::remove_file(&zip).await;
            r
        }
        .await;
        tarea.finish(&result);
        result
    }

    /// Baja el AppImage de la release estable y lo comprueba contra su `SHA256SUMS`, que no
    /// va firmado: la confianza es la de HTTPS de GitHub, como la primera descarga de
    /// cualquiera. Después el AppImage se actualiza solo.
    async fn install_bol(&self, host: &Host, release_url: &str) -> Result<()> {
        use crate::events::{Event, ProgressUnit, TaskGuard};
        let release: bol::Release = self.http().get_json(release_url).await?;
        let (appimage, sums) = bol::pick(&release).ok_or_else(|| {
            Error::VersionNotFound(format!(
                "BedrockOnLinux {} has no AppImage or no SHA256SUMS",
                release.tag_name
            ))
        })?;
        let sums_text = {
            let resp = self
                .http()
                .send(|c| c.get(&sums.browser_download_url))
                .await?;
            crate::net::leer_texto(crate::net::check_status(resp)?).await?
        };
        let sha256 =
            bol::sum_of(&sums_text, &appimage.name).ok_or_else(|| Error::SignatureInvalid {
                what: format!("{} (not listed in {})", appimage.name, sums.name),
            })?;
        let dest = host.data.join(bol::APPIMAGE);
        let task_id = crate::install::next_task_id();
        let tarea = TaskGuard::new(&self.inner.events, task_id);
        let events = self.inner.events.clone();
        let result = async {
            crate::download::download_sha256(
                self.http(),
                &crate::download::Sha256File {
                    url: &appimage.browser_download_url,
                    sha256: &sha256,
                    size: (appimage.size > 0).then_some(appimage.size),
                },
                &dest,
                |done, total| {
                    events.emit(Event::Progress {
                        task_id,
                        owner: None,
                        stage: "bedrock_engine_download".into(),
                        done,
                        total,
                        unit: ProgressUnit::Bytes,
                    })
                },
            )
            .await?;
            bol::make_executable(&dest)
        }
        .await;
        tarea.finish(&result);
        result
    }

    /// Carpeta de los mundos de la instancia, si el motor la tiene en un sitio conocido.
    pub async fn bedrock_worlds_dir(&self, instance: &Instance) -> Result<Option<PathBuf>> {
        let host = self.bedrock_host();
        let engine = engine_of(&instance.game)?;
        if !engine.available_on(host.os) {
            return Ok(None);
        }
        let detected = host::detect(engine, &host).await;
        Ok(host::worlds_dir(engine, &host, detected.as_ref(), instance))
    }
}

/// [`Core::bedrock_engines`] con un sistema dado (tests).
pub async fn engines_with(host: &Host) -> Vec<EngineStatus> {
    let mut out = Vec::with_capacity(ENGINES.len());
    for e in ENGINES {
        out.push(status(e, host).await);
    }
    out
}

async fn status(engine: EngineId, host: &Host) -> EngineStatus {
    let available = engine.available_on(host.os);
    let (detected, store_warning) = match engine {
        // Una sola consulta a PowerShell da el estado de los dos paquetes.
        EngineId::WindowsStore if available => {
            let p = windows_store::probe(host).await;
            (p.detected(), p.warning())
        }
        _ if available => (host::detect(engine, host).await, None),
        _ => (None, None),
    };
    // La app de Mac de mcpelauncher (mcpelauncher-swift) numera aparte: no se compara.
    let version_notice = store_warning.or_else(|| {
        detected
            .as_ref()
            .filter(|d| !(engine == EngineId::Mcpelauncher && d.via == Via::App))
            .and_then(|d| version_warning(engine, d.version.as_deref()))
    });
    EngineStatus {
        id: engine,
        name: engine.name(),
        available,
        detected,
        install: host::install_hint(engine, host),
        chooses_version: engine.chooses_version(),
        launch: engine.launch_kind(),
        warning: engine.android().then_some(ANDROID_WARNING),
        version_warning: version_notice.as_ref().map(|n| n.message.clone()),
        version_warning_notice: version_notice,
    }
}

/// El motor detectado, o el error que explica por qué no se puede usar.
async fn installed(engine: EngineId, host: &Host) -> Result<Detected> {
    if !engine.available_on(host.os) {
        return Err(Error::InvalidInput(format!(
            "{engine} does not work on this system"
        )));
    }
    host::detect(engine, host).await.ok_or_else(|| {
        Error::InvalidInput(format!(
            "{engine} is not installed ({})",
            match host::install_hint(engine, host) {
                InstallHint::Verified { .. } => format!(
                    "install it with `shard bedrock install {}`",
                    engine.as_str()
                ),
                InstallHint::Store { uri } => format!("install it from the Microsoft Store: {uri}"),
                InstallHint::Page { url } => format!("how to install it: {url}"),
            }
        ))
    })
}
