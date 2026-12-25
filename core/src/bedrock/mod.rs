//! "Bedrock" instances (docs/bedrock.md). Shard does not include, download or modify the
//! game, and does not store accounts: each engine does its own login. Shard detects the
//! engine the user has, offers to install it (with verification, if the engine allows it)
//! and opens it.
//!
//! The instance stores the engine in `game.loader_version` and the game version in
//! `game.mc`: [`LATEST`] ("whichever the engine has"), [`PREVIEW`] or a specific build if the
//! engine lets you choose. It has no Java, `game/` or mods: worlds live where the engine
//! stores them.
//!
//! Two ways to open ([`Launch`]):
//! - **Own process**: Shard sees the PID, the log and the exit code.
//! - **Handoff**: Shard opens the game (URI or app) and stops following it.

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

/// `game.mc` of an instance that uses whichever version the engine has.
pub const LATEST: &str = "latest";
/// `game.mc` of an instance that opens the Preview version (if the engine has it).
pub const PREVIEW: &str = "preview";

/// Engines that Shard knows how to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineId {
    /// The Microsoft Store game (Windows).
    WindowsStore,
    /// Port of the Windows version for Linux (github.com/Wyze3306/BedrockOnLinux).
    BedrockOnLinux,
    /// Port of the Windows version for macOS (blockintosh.multision.dev).
    Blockintosh,
    /// The Android version with the Google Play license (Linux and macOS).
    Mcpelauncher,
}

/// All of them, in the order they are shown.
pub const ENGINES: [EngineId; 4] = [
    EngineId::WindowsStore,
    EngineId::BedrockOnLinux,
    EngineId::Blockintosh,
    EngineId::Mcpelauncher,
];

/// The engine with which a Bedrock instance is created if none is chosen: the first of
/// `ENGINES` that works on this system and is not the Android route. `None` on a system with
/// none.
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

    /// Display name.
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

    /// Lets you choose the build from Shard. In the others the engine (or the Store) chooses it.
    pub fn chooses_version(self) -> bool {
        self == EngineId::BedrockOnLinux
    }

    /// How it is opened: own process or handoff.
    pub fn launch_kind(self) -> LaunchKind {
        match self {
            EngineId::BedrockOnLinux => LaunchKind::Process,
            EngineId::WindowsStore | EngineId::Blockintosh | EngineId::Mcpelauncher => {
                LaunchKind::Handoff
            }
        }
    }

    /// Shard installs packs and worlds in this engine. Blockintosh stores them per profile
    /// (Shard does not know which one the instance uses) and on macOS mcpelauncher is not
    /// touched either: they are imported from the engine's app (docs/bedrock.md, «Contenido»).
    pub fn installs_content(self, os: Os) -> bool {
        !matches!(
            (self, os),
            (EngineId::Blockintosh, _) | (EngineId::Mcpelauncher, Os::Mac)
        )
    }

    /// It uses the Android license, which lags behind the current version.
    pub fn android(self) -> bool {
        self == EngineId::Mcpelauncher
    }

    /// Engine version with which the contract (arguments, output) was tested. If the detected
    /// one is of another major series, a warning is shown and it is still allowed to try.
    pub fn tested_version(self) -> Option<&'static str> {
        match self {
            EngineId::BedrockOnLinux => Some("3.0.2"),
            EngineId::Blockintosh => Some("0.7.1"),
            EngineId::Mcpelauncher => Some("1.8.8"),
            EngineId::WindowsStore => None,
        }
    }

    /// How to install it if it is not there.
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
/// Product id of Minecraft Preview for Windows (another listing, another package).
pub const PREVIEW_STORE_PRODUCT_ID: &str = "9P5X4QVLC2XR";

/// Fixed warning of the Android route.
pub const ANDROID_WARNING: &str = "This build lags behind the current version: you may not be able to join \
                                   Realms or up-to-date servers.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchKind {
    /// Shard launches the process and follows it (log, exit code, play time).
    Process,
    /// Shard opens the game and stops following it.
    Handoff,
}

/// How it is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// An executable in the `PATH` (system package).
    Path,
    Flatpak,
    AppImage,
    /// A macOS app (`.app`).
    App,
    /// Paquete de la Microsoft Store.
    Store,
}

/// An engine found on the system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Detected {
    /// Executable, AppImage or `.app`; in a Flatpak, the app id.
    pub path: PathBuf,
    /// Engine version (or of the Minecraft package in the Store), if it could be read.
    pub version: Option<String>,
    pub via: Via,
    /// Store only: version of the Preview package, which is installed separately. `version` is
    /// always Minecraft's; if only Preview is there, `version` is `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_version: Option<String>,
}

/// How a missing engine is installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InstallHint {
    /// Shard downloads and checks it (`shard bedrock install <motor>`).
    Verified { url: String },
    /// Ficha de la Microsoft Store.
    Store { uri: String },
    /// Page with the instructions («Cómo instalar», "How to install").
    Page { url: String },
}

/// State of an engine, for `shard bedrock engines` and the UI selector.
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
    /// Fixed warning of the engine (Android route).
    pub warning: Option<&'static str>,
    /// Warning about what was detected: the version is of a major series other than the tested
    /// one, or (Store) a registered package whose files are not there.
    pub version_warning: Option<String>,
    /// The same warning with its stable type (so that the UI translates it).
    pub version_warning_notice: Option<Notice>,
    /// BedrockOnLinux, when detected: whether the last `play` Shard followed said Xbox Live is
    /// signed out, or its `setup` had no account (`shard bedrock login` fixes it). Omitted for
    /// the other engines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in_needed: Option<bool>,
}

/// What `shard bedrock login` returns.
#[derive(Debug, Clone, Serialize)]
pub struct BolLogin {
    pub engine: EngineId,
    /// BedrockOnLinux already had an account linked: it opened no window.
    pub already_linked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Release,
    Preview,
}

/// A game version that the engine can install or open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GameBuild {
    pub id: String,
    pub channel: Channel,
    /// It is already installed in the engine.
    pub installed: bool,
}

/// How to open an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// Own process: Shard follows it like Java. `setup` are the arguments (of the same program)
    /// that run first and must end well: leaving the build selected.
    Process {
        program: PathBuf,
        args: Vec<String>,
        setup: Option<Vec<String>>,
    },
    /// Handoff: Shard opens it and stops following it.
    Handoff(Handoff),
}

/// What is opened in a handoff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    /// URIs (`minecraft:`) that are tried in order until the system accepts one.
    Uri(Vec<String>),
    /// A macOS app by its bundle id (`open -b`).
    Bundle(String),
    /// A specific app or program (`open -a` on macOS; directly on the others).
    App(PathBuf),
    /// A program with its arguments that keeps going on its own (`flatpak run <id>`); Shard does
    /// not wait for it.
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

/// Engine of a Bedrock instance (its `loader_version`).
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

/// Rules of a Bedrock instance that do not need to look at the system: the engine exists,
/// and only an engine that lets you choose accepts a specific build.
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

/// Major series of a version (`3.0.2` → `3`, `v0.7.1-beta.85` → `0.7`). In `0.x` the series
/// includes the second number: at that stage each minor may break.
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

/// Warning if `detected` is of a major series other than the tested one.
pub fn version_warning(engine: EngineId, detected: Option<&str>) -> Option<Notice> {
    let tested = engine.tested_version()?;
    let found = detected?;
    let (a, b) = (series(tested)?, series(found)?);
    (a != b).then(|| notice::bedrock_version_untested(engine, tested, found))
}

impl Core {
    /// Shard data for the engines (`bedrock/`): installed AppImages, etc.
    pub fn bedrock_dir(&self) -> PathBuf {
        self.paths().root().join("bedrock")
    }

    pub(crate) fn bedrock_host(&self) -> Host {
        Host::current(self.bedrock_dir())
    }

    /// All the engines, with what is known about each one on this system.
    pub async fn bedrock_engines(&self) -> Vec<EngineStatus> {
        engines_with(&self.bedrock_host()).await
    }

    /// Estado de un motor.
    pub async fn bedrock_engine(&self, engine: EngineId) -> EngineStatus {
        status(engine, &self.bedrock_host()).await
    }

    /// Versions the engine can open. Empty if the engine does not let you choose.
    pub async fn bedrock_versions(&self, engine: EngineId) -> Result<Vec<GameBuild>> {
        let host = self.bedrock_host();
        if !engine.chooses_version() {
            return Ok(Vec::new());
        }
        let detected = installed(engine, &host).await?;
        host::versions(engine, &host, &detected).await
    }

    /// Creates a Bedrock instance. `build` = `None` uses whichever version the engine has.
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
                extra: Default::default(),
            },
        })
        .await
    }

    /// How to open the instance. Fails if the engine does not work on this system or is not
    /// there.
    pub async fn bedrock_launch(&self, instance: &Instance) -> Result<Launch> {
        let host = self.bedrock_host();
        let engine = engine_of(&instance.game)?;
        let detected = match engine {
            // Minecraft and Preview are different packages: each instance asks for its own.
            EngineId::WindowsStore if engine.available_on(host.os) => {
                windows_store::detect_for(&host, instance).await?
            }
            _ => installed(engine, &host).await?,
        };
        host::launch(engine, &host, &detected, instance).await
    }

    /// Installs an engine that Shard knows how to download and check (`InstallHint::Verified`).
    /// Returns the engine already detected.
    pub async fn install_bedrock_engine(&self, engine: EngineId) -> Result<Detected> {
        self.install_bedrock_engine_from(engine, None).await
    }

    /// Like [`Self::install_bedrock_engine`], with another release URL (tests).
    pub(crate) async fn install_bedrock_engine_from(
        &self,
        engine: EngineId,
        url: Option<&str>,
    ) -> Result<Detected> {
        let host = self.bedrock_host();
        if !engine.available_on(host.os) {
            return Err(Error::InvalidInput(format!("{engine} {OTHER_SYSTEM}")));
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

    /// Downloads Blockintosh's zip from its Sparkle feed, checks its Ed25519 signature with the
    /// published key and leaves it in `/Applications` (or `~/Applications`). From there Sparkle
    /// updates it. The signature covers the whole file: the zip (~900 MB) is held in memory.
    async fn install_blockintosh(&self, host: &Host, appcast_url: &str) -> Result<()> {
        use crate::events::{Event, ProgressUnit, TaskGuard};
        let appcast = {
            let resp = self.http().send(|c| c.get(appcast_url)).await?;
            crate::net::leer_texto(crate::net::check_status(resp)?).await?
        };
        let macos = blockintosh::macos_version(host).await;
        let Some(item) = blockintosh::newest(&appcast, macos.as_ref()) else {
            let newest = blockintosh::newest(&appcast, None);
            return Err(match newest.and_then(|i| i.minimum_macos) {
                Some(minimum) => Error::InvalidInput(format!(
                    "{}{minimum} or later: update macOS and try again",
                    blockintosh::NEEDS_MACOS
                )),
                None => Error::VersionNotFound("Blockintosh: the appcast has no versions".into()),
            });
        };
        let task_id = crate::install::next_task_id();
        let tarea = TaskGuard::new(&self.inner.events, task_id);
        let result = async {
            let data = crate::download::retrying(self.http(), &item.url, || async {
                let resp = self.http().send(|c| c.get(&item.url)).await?;
                let mut resp = crate::net::check_status(resp)?;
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
                Ok(data)
            })
            .await?;
            blockintosh::verify(&data, &item.signature, blockintosh::PUBLIC_KEY)?;
            let dir = host.data.join("downloads");
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| Error::io(&dir, e))?;
            // Deleted also if the disk fills while it is written.
            let zip = crate::fsutil::BorraAlSoltar(dir.join(format!(
                "Blockintosh-{}-build{}.zip",
                item.version, item.build
            )));
            tokio::fs::write(&zip.0, &data)
                .await
                .map_err(|e| Error::io(&zip.0, e))?;
            drop(data);
            blockintosh::unpack(host, &zip.0).await
        }
        .await;
        tarea.finish(&result);
        result
    }

    /// Downloads the AppImage of the stable release and checks it against its `SHA256SUMS`,
    /// which is not signed: the trust is that of GitHub's HTTPS, like anyone's first download.
    /// After that the AppImage updates itself.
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
            // It only gets its name once it is on the disk and can be run: what has that name
            // counts as installed.
            let part = crate::fsutil::BorraAlSoltar(crate::download::part_path(&dest));
            crate::download::download_sha256(
                self.http(),
                &crate::download::Sha256File {
                    url: &appimage.browser_download_url,
                    sha256: &sha256,
                    size: (appimage.size > 0).then_some(appimage.size),
                },
                &part.0,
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
            bol::make_executable(&part.0)?;
            let file = tokio::fs::File::open(&part.0)
                .await
                .map_err(|e| Error::io(&part.0, e))?;
            file.sync_all().await.map_err(|e| Error::io(&part.0, e))?;
            tokio::fs::rename(&part.0, &dest)
                .await
                .map_err(|e| Error::io(&dest, e))
        }
        .await;
        tarea.finish(&result);
        result
    }

    /// The Xbox notice of an instance: BedrockOnLinux only, when its last `play` said Xbox Live
    /// is signed out or its `setup` had no account to download the game. Only the marker is read
    /// (no engine probe): if the engine went away, the button says so (`invalid_input`)
    /// and [`Core::bedrock_login`] removes the marker.
    pub async fn bedrock_sign_in_needed(&self, instance: &Instance) -> bool {
        engine_of(&instance.game).ok() == Some(EngineId::BedrockOnLinux)
            && bol::sign_in_needed(&self.bedrock_dir())
    }

    /// Signs BedrockOnLinux in to Xbox Live: `bedrock-on-linux login`, which opens its own
    /// Microsoft window and waits for the person ([`bol::login`]; `on_line` gets what it
    /// prints). If that account was already linked and the last launch still needed one, also the
    /// account that downloads the game ([`bol::store_login`]). On success the notice goes away, and also if the engine is not there any more
    /// (`invalid_input`): nothing could clear it then, and a later `play` sets it again. The
    /// UI starts one at a time; Shard does not coordinate processes (the app and the CLI).
    pub async fn bedrock_login(&self, mut on_line: impl FnMut(&str) + Send) -> Result<BolLogin> {
        let engine = EngineId::BedrockOnLinux;
        // `offline` first, then the engine: `--offline` gives `offline` on every system, which
        // the CLI tests rely on (cli_un_documento.rs).
        if self.http().is_offline() {
            return Err(Error::Offline {
                url: "bedrock-on-linux login".into(),
            });
        }
        let host = self.bedrock_host();
        let clear = async || {
            if let Err(e) = bol::set_sign_in_needed(&self.bedrock_dir(), false).await {
                tracing::warn!(error = %e, "could not clear the Xbox sign-in notice");
            }
        };
        let detected = match installed(engine, &host).await {
            Ok(d) => d,
            Err(e) => {
                clear().await;
                return Err(e);
            }
        };
        let mut already_linked = bol::login(&host, &detected, &mut on_line).await?;
        if already_linked && bol::sign_in_needed(&self.bedrock_dir()) {
            already_linked = bol::store_login(&host, &detected, &mut on_line).await?;
        }
        clear().await;
        Ok(BolLogin {
            engine,
            already_linked,
        })
    }

    /// Worlds folder of the instance, if the engine has it in a known place.
    pub async fn bedrock_worlds_dir(&self, instance: &Instance) -> Result<Option<PathBuf>> {
        let host = self.bedrock_host();
        let engine = engine_of(&instance.game)?;
        if !engine.available_on(host.os) {
            return Ok(None);
        }
        let detected = host::detect(engine, &host).await;
        Ok(host::worlds_dir(engine, &host, detected.as_ref(), instance).await)
    }
}

/// [`Core::bedrock_engines`] with a given system (tests).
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
        // A single PowerShell query gives the state of both packages.
        EngineId::WindowsStore if available => {
            let p = windows_store::probe(host).await;
            (p.detected(), p.warning())
        }
        _ if available => (host::detect(engine, host).await, None),
        _ => (None, None),
    };
    // mcpelauncher's Mac app (mcpelauncher-swift) numbers separately: it is not compared.
    let version_notice = store_warning.or_else(|| {
        detected
            .as_ref()
            .filter(|d| !(engine == EngineId::Mcpelauncher && d.via == Via::App))
            .and_then(|d| version_warning(engine, d.version.as_deref()))
    });
    let sign_in_needed = (engine == EngineId::BedrockOnLinux && detected.is_some())
        .then(|| bol::sign_in_needed(&host.data));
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
        sign_in_needed,
    }
}

/// Part of the error of an engine, or a Minecraft of the Store, that is not there: the app tells it
/// apart from other `invalid_input`.
pub const NOT_INSTALLED: &str = "is not installed";

/// Part of the error of an engine of another system (an instance whose data folder was moved): the
/// app tells it apart too.
pub const OTHER_SYSTEM: &str = "does not work on this system";

/// The detected engine, or the error that explains why it cannot be used.
pub(crate) async fn installed(engine: EngineId, host: &Host) -> Result<Detected> {
    if !engine.available_on(host.os) {
        return Err(Error::InvalidInput(format!("{engine} {OTHER_SYSTEM}")));
    }
    host::detect(engine, host).await.ok_or_else(|| {
        Error::InvalidInput(format!(
            "{engine} {NOT_INSTALLED} ({})",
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
