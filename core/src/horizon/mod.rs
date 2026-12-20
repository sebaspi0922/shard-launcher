//! Instancias «Horizon»: el cliente de Minecraft en Rust de horizon-rust,
//! lanzado con su Launch API (HORIZON-PLAN.md, docs/horizon.md).
//!
//! Disco:
//! - `horizon/builds/<tag>/`: la build tal cual sale del archivo (no se separa);
//!   `horizon/builds/<tag>.json` dice de dónde vino y qué contestó `--launch-api`.
//! - `horizon/prepared/<tag>/`: los recursos que escribe `horizon-prepare`.
//! - `horizon/server/<mc>.jar`: el jar del servidor que pide la primera preparación.
//!
//! La sesión llega a `horizon-client` por stdin, nunca por argumentos.

pub mod api;
pub mod graphics;
pub mod release;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

use crate::auth::{AccountKind, AuthError};
use crate::download::{DownloadTask, Sha256File, Verify};
use crate::events::{Event, ProgressUnit, TaskGuard};
use crate::fsutil::{blocking, now_secs, read_json, write_json};
use crate::install::next_task_id;
use crate::instance::{GameVersion, Instance, LoaderKind, NewInstance};
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

pub use api::{BuildContent, BuildInfo};

/// Lo que puede tardar `--launch-api` (no arranca nada).
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// Mensajes de `horizon-prepare` que se guardan para el informe.
const KEPT_MESSAGES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildSource {
    /// Release descargada con la firma de Horizon comprobada.
    Release,
    /// Carpeta o archivo local: nadie comprobó su firma.
    Import,
}

/// Una build instalada.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstalledBuild {
    pub tag: String,
    pub source: BuildSource,
    /// SHA-256 del archivo descargado (solo releases).
    pub sha256: Option<String>,
    pub installed_at: i64,
    pub info: BuildInfo,
    #[serde(skip_deserializing)]
    pub dir: PathBuf,
}

/// Resultado de `install_horizon_build`.
#[derive(Debug, Clone, Serialize)]
pub struct BuildInstall {
    pub tag: String,
    pub dry_run: bool,
    /// Ya estaba en disco: no se bajó nada.
    pub already_installed: bool,
    pub url: Option<String>,
    pub sha256: Option<String>,
    pub size: Option<u64>,
    pub build: Option<InstalledBuild>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrepareReport {
    pub tag: String,
    pub output: PathBuf,
    /// Ya estaba al día (`--check`): no se preparó.
    pub up_to_date: bool,
    pub dry_run: bool,
    /// Últimos mensajes de `horizon-prepare` (incluye avisos como el del asset index).
    pub messages: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HorizonUpdate {
    pub instance_id: String,
    pub dry_run: bool,
    pub from: Option<String>,
    pub to: String,
    pub updated: bool,
}

/// Nombre de un ejecutable de la build en esta plataforma.
pub(crate) fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

impl Core {
    fn horizon_dir(&self) -> PathBuf {
        self.paths().root().join("horizon")
    }

    fn horizon_build_dir(&self, tag: &str) -> Result<PathBuf> {
        Ok(self.horizon_dir().join("builds").join(single_segment(tag)?))
    }

    fn horizon_build_meta(&self, tag: &str) -> Result<PathBuf> {
        Ok(self
            .horizon_dir()
            .join("builds")
            .join(format!("{}.json", single_segment(tag)?)))
    }

    /// Recursos preparados de una build.
    pub fn horizon_prepared_dir(&self, tag: &str) -> Result<PathBuf> {
        Ok(self
            .horizon_dir()
            .join("prepared")
            .join(single_segment(tag)?))
    }

    /// Builds instaladas, de la más nueva a la más vieja.
    pub async fn horizon_builds(&self) -> Result<Vec<InstalledBuild>> {
        let dir = self.horizon_dir().join("builds");
        let mut out = Vec::new();
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(Error::io(&dir, e)),
        };
        while let Some(entry) = entries.next_entry().await.map_err(|e| Error::io(&dir, e))? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(tag) = name.strip_suffix(".json")
                && let Ok(b) = self.horizon_build(tag).await
            {
                out.push(b);
            }
        }
        out.sort_by_key(|b| std::cmp::Reverse(b.installed_at));
        Ok(out)
    }

    /// Una build instalada; `version_not_found` si no está.
    pub async fn horizon_build(&self, tag: &str) -> Result<InstalledBuild> {
        let dir = self.horizon_build_dir(tag)?;
        let mut build: InstalledBuild = read_json(&self.horizon_build_meta(tag)?)
            .await?
            .ok_or_else(|| Error::VersionNotFound(format!("Horizon {tag} (not installed)")))?;
        if !tokio::fs::try_exists(dir.join(exe("horizon-client")))
            .await
            .unwrap_or(false)
        {
            return Err(Error::VersionNotFound(format!(
                "Horizon {tag} (the build folder is missing)"
            )));
        }
        build.dir = dir;
        Ok(build)
    }

    /// Pregunta a la build qué Launch API habla, qué Minecraft y qué Java necesita.
    pub async fn probe_horizon(&self, dir: &Path) -> Result<BuildInfo> {
        let client = run_launch_api(&dir.join(exe("horizon-client"))).await?;
        let prepare = run_launch_api(&dir.join(exe("horizon-prepare"))).await?;
        BuildInfo::from_replies(&client, &prepare)
    }

    /// Descarga e instala una build (`latest` o un tag) con su firma comprobada.
    pub async fn install_horizon_build(&self, wanted: &str, dry_run: bool) -> Result<BuildInstall> {
        self.install_horizon_build_with(wanted, dry_run, release::RELEASE_KEYS)
            .await
    }

    pub(crate) async fn install_horizon_build_with(
        &self,
        wanted: &str,
        dry_run: bool,
        keys: &[&str],
    ) -> Result<BuildInstall> {
        if wanted != "latest"
            && let Ok(build) = self.horizon_build(wanted).await
        {
            return Ok(BuildInstall {
                tag: build.tag.clone(),
                dry_run,
                already_installed: true,
                url: None,
                sha256: build.sha256.clone(),
                size: None,
                build: Some(build),
            });
        }
        let archive = release::platform_archive().ok_or_else(|| {
            Error::HorizonIncompatible("Horizon publishes no builds for this platform".into())
        })?;
        let url = self
            .settings()
            .await
            .horizon_releases_url
            .unwrap_or_else(|| release::DEFAULT_RELEASES_URL.to_owned());
        let releases: Vec<release::Release> =
            self.http().get_json(&format!("{url}?per_page=100")).await?;
        let release::Pick {
            release: chosen,
            version: tag,
            signature,
        } = release::pick(&releases, wanted, archive).ok_or_else(|| {
            Error::VersionNotFound(format!(
                "Horizon {wanted} (no release with a signed {archive})"
            ))
        })?;
        single_segment(&tag)?;
        if let Ok(build) = self.horizon_build(&tag).await {
            return Ok(BuildInstall {
                tag,
                dry_run,
                already_installed: true,
                url: None,
                sha256: build.sha256.clone(),
                size: None,
                build: Some(build),
            });
        }
        let asset = chosen.asset(archive).expect("pick checked the archive");
        let sums = self
            .get_text(
                &chosen
                    .asset(release::SUMS)
                    .expect("pick")
                    .browser_download_url,
            )
            .await?;
        let sig = self
            .get_text(&chosen.asset(signature).expect("pick").browser_download_url)
            .await?;
        let list = release::verify_sums(&tag, sums.as_bytes(), &sig, keys)?;
        let sha256 = list
            .into_iter()
            .find(|(name, _)| name == archive)
            .map(|(_, hex)| hex)
            .ok_or_else(|| Error::SignatureInvalid {
                what: format!(
                    "{archive}: not listed in the signed {} of {tag}",
                    release::SUMS
                ),
            })?;
        let mut plan = BuildInstall {
            tag: tag.clone(),
            dry_run,
            already_installed: false,
            url: Some(asset.browser_download_url.clone()),
            sha256: Some(sha256.clone()),
            size: Some(asset.size),
            build: None,
        };
        if dry_run {
            return Ok(plan);
        }

        let downloads = self.horizon_dir().join("downloads");
        tokio::fs::create_dir_all(&downloads)
            .await
            .map_err(|e| Error::io(&downloads, e))?;
        let file = downloads.join(format!("{tag}-{archive}"));
        let task_id = next_task_id();
        let tarea = TaskGuard::new(&self.inner.events, task_id);
        let events = self.inner.events.clone();
        let result = async {
            crate::download::download_sha256(
                self.http(),
                &Sha256File {
                    url: &asset.browser_download_url,
                    sha256: &sha256,
                    size: (asset.size > 0).then_some(asset.size),
                },
                &file,
                |done, total| {
                    events.emit(Event::Progress {
                        task_id,
                        owner: None,
                        stage: "horizon_download".into(),
                        done,
                        total,
                        unit: ProgressUnit::Bytes,
                    })
                },
            )
            .await?;
            let result = self
                .unpack_and_register(&file, &tag, BuildSource::Release, Some(sha256.clone()))
                .await;
            let _ = tokio::fs::remove_file(&file).await;
            result
        }
        .await;
        tarea.finish(&result);
        plan.build = Some(result?);
        Ok(plan)
    }

    pub(crate) async fn get_text(&self, url: &str) -> Result<String> {
        if self.http().is_offline() {
            return Err(Error::Offline { url: url.into() });
        }
        let resp = self.http().send(|c| c.get(url)).await?;
        crate::net::leer_texto(crate::net::check_status(resp)?).await
    }

    /// Importa una build local (carpeta como `horizon-launcher/versions/<tag>` o
    /// su `.tar.gz`/`.zip`). No tiene firma comprobada: queda como `import`.
    pub async fn import_horizon_build(
        &self,
        path: &Path,
        tag: Option<String>,
        dry_run: bool,
    ) -> Result<InstalledBuild> {
        let meta = tokio::fs::metadata(path)
            .await
            .map_err(|e| Error::io(path, e))?;
        let tag = match tag {
            Some(t) => t,
            None => default_import_tag(path)?,
        };
        single_segment(&tag)?;
        if self.horizon_build(&tag).await.is_ok() {
            return Err(Error::InvalidInput(format!(
                "Horizon build {tag} already exists; pick another tag with --tag"
            )));
        }
        if dry_run {
            let info = if meta.is_dir() {
                Some(self.probe_horizon(path).await?)
            } else {
                None
            };
            return Ok(InstalledBuild {
                tag,
                source: BuildSource::Import,
                sha256: None,
                installed_at: now_secs(),
                // Un archivo sin desempaquetar no se puede consultar.
                info: info.unwrap_or_else(|| BuildInfo {
                    launch_api: String::new(),
                    horizon: None,
                    minecraft: String::new(),
                    java_major: 0,
                    client_options: Vec::new(),
                    prepare_options: Vec::new(),
                    content: None,
                }),
                dir: path.to_path_buf(),
            });
        }
        if meta.is_dir() {
            let staging = self.staging_dir(&tag).await?;
            let (from, to) = (path.to_path_buf(), staging.clone());
            if let Err(e) = blocking(move || copy_dir(&from, &to)).await {
                let _ = tokio::fs::remove_dir_all(&staging).await;
                return Err(e);
            }
            self.register_staged(&staging, &tag, BuildSource::Import, None)
                .await
        } else {
            self.unpack_and_register(path, &tag, BuildSource::Import, None)
                .await
        }
    }

    async fn staging_dir(&self, tag: &str) -> Result<PathBuf> {
        let staging = self
            .horizon_dir()
            .join("builds")
            .join(format!(".{tag}.{:08x}.tmp", fastrand::u32(..)));
        tokio::fs::create_dir_all(&staging)
            .await
            .map_err(|e| Error::io(&staging, e))?;
        Ok(staging)
    }

    async fn unpack_and_register(
        &self,
        archive: &Path,
        tag: &str,
        source: BuildSource,
        sha256: Option<String>,
    ) -> Result<InstalledBuild> {
        let staging = self.staging_dir(tag).await?;
        let (from, to) = (archive.to_path_buf(), staging.clone());
        if let Err(e) = blocking(move || unpack(&from, &to)).await {
            let _ = tokio::fs::remove_dir_all(&staging).await;
            return Err(e);
        }
        self.register_staged(&staging, tag, source, sha256).await
    }

    /// Consulta la build desempaquetada en `staging` y la deja en su sitio.
    async fn register_staged(
        &self,
        staging: &Path,
        tag: &str,
        source: BuildSource,
        sha256: Option<String>,
    ) -> Result<InstalledBuild> {
        let result = async {
            // Los archivos oficiales traen una carpeta raíz (`horizon-linux-x86_64/`).
            let root = build_root(staging).await?;
            let info = self.probe_horizon(&root).await?;
            let dest = self.horizon_build_dir(tag)?;
            let _ = tokio::fs::remove_dir_all(&dest).await;
            tokio::fs::rename(&root, &dest)
                .await
                .map_err(|e| Error::io(&dest, e))?;
            let build = InstalledBuild {
                tag: tag.to_owned(),
                source,
                sha256,
                installed_at: now_secs(),
                info,
                dir: dest,
            };
            write_json(&self.horizon_build_meta(tag)?, &build).await?;
            Ok(build)
        }
        .await;
        let _ = tokio::fs::remove_dir_all(staging).await;
        result
    }

    /// Crea una instancia Horizon con la build `build` (`latest`, un tag ya
    /// instalado o uno por descargar).
    pub async fn create_horizon_instance(
        &self,
        name: &str,
        build: &str,
        dry_run: bool,
    ) -> Result<(Option<Instance>, BuildInstall)> {
        let install = self.install_horizon_build(build, dry_run).await?;
        let Some(b) = &install.build else {
            return Ok((None, install));
        };
        if dry_run {
            return Ok((None, install));
        }
        let instance = self
            .create_instance(NewInstance {
                name: name.to_owned(),
                game: GameVersion {
                    mc: b.info.minecraft.clone(),
                    loader: LoaderKind::Horizon,
                    loader_version: Some(b.tag.clone()),
                },
            })
            .await?;
        Ok((Some(instance), install))
    }

    /// Cambia la instancia a la build más reciente. La anterior se queda en
    /// disco hasta que se borre a mano (por si la nueva no arranca).
    pub async fn update_horizon_instance(
        &self,
        instance_id: &str,
        dry_run: bool,
    ) -> Result<HorizonUpdate> {
        let instance = self.get_instance(instance_id).await?;
        if instance.game.loader != LoaderKind::Horizon {
            return Err(Error::InvalidInput(format!(
                "{} is not a Horizon instance",
                instance.id
            )));
        }
        let install = self.install_horizon_build("latest", dry_run).await?;
        let from = instance.game.loader_version.clone();
        let updated = from.as_deref() != Some(install.tag.as_str());
        if updated && !dry_run {
            let b = install
                .build
                .as_ref()
                .expect("without dry_run there is a build");
            let (tag, mc) = (b.tag.clone(), b.info.minecraft.clone());
            self.update_instance(&instance.id, |i| {
                i.game.loader_version = Some(tag);
                i.game.mc = mc;
            })
            .await?;
        }
        Ok(HorizonUpdate {
            instance_id: instance.id,
            dry_run,
            from,
            to: install.tag,
            updated,
        })
    }

    /// `horizon-prepare --check`: los recursos de la build están completos y al día.
    pub async fn horizon_prepared(&self, build: &InstalledBuild) -> Result<bool> {
        let output = self.horizon_prepared_dir(&build.tag)?;
        let status = Command::new(build.dir.join(exe("horizon-prepare")))
            .arg("--check")
            .arg("--output")
            .arg(&output)
            .current_dir(&build.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|e| Error::io(&build.dir, e))?;
        Ok(status.success())
    }

    /// Prepara los recursos de la build con los archivos de Minecraft de Shard.
    /// Hace falta una cuenta Microsoft (la que tiene el juego): es la que
    /// justifica bajar el jar del servidor.
    pub async fn prepare_horizon(
        &self,
        tag: &str,
        account: Option<&str>,
        dry_run: bool,
    ) -> Result<PrepareReport> {
        let build = self.horizon_build(tag).await?;
        let output = self.horizon_prepared_dir(tag)?;
        if self.horizon_prepared(&build).await? {
            return Ok(PrepareReport {
                tag: tag.to_owned(),
                output,
                up_to_date: true,
                dry_run,
                messages: Vec::new(),
            });
        }
        let owner = self.resolve(account).await?;
        if owner.kind != AccountKind::Msa {
            return Err(AuthError::MicrosoftRequired.into());
        }
        if dry_run {
            return Ok(PrepareReport {
                tag: tag.to_owned(),
                output,
                up_to_date: false,
                dry_run,
                messages: Vec::new(),
            });
        }
        let mc = &build.info.minecraft;
        let installed = self.install_version(mc, Verify::Size).await?;
        let java = self.java_for(build.info.java_major, None).await?;
        let server = installed
            .version
            .downloads
            .as_ref()
            .and_then(|d| d.server.clone())
            .ok_or_else(|| {
                Error::HorizonIncompatible(format!("the JSON of {mc} has no server jar"))
            })?;
        let server_jar = self.horizon_dir().join("server").join(format!("{mc}.jar"));
        let task = DownloadTask {
            url: server.url,
            dest: server_jar.clone(),
            sha1: server.sha1,
            size: server.size,
        };
        if !crate::download::is_valid(&task, Verify::Full).await {
            crate::download::download_one(self.http(), &task).await?;
        }

        // `horizon-prepare --prepare` es un programa ajeno: no se puede
        // garantizar que no abra conexiones, así que con `offline` no se lanza.
        // `--check` (`horizon_prepared`) y `--launch-api` (`run_launch_api`) no
        // se bloquean: son modos locales (el primero solo recibe la carpeta ya
        // preparada, el segundo solo imprime un JSON) y sin ellos ni se podría
        // arrancar ni registrar una build ya lista. La invariante los da por
        // locales; no hay forma de comprobarlo en un programa ajeno.
        if self.http().is_offline() {
            return Err(Error::Offline {
                url: "horizon-prepare --prepare".into(),
            });
        }
        let pinned_json = self.horizon_pinned_version_json(&build, mc).await?;
        let mut cmd = Command::new(build.dir.join(exe("horizon-prepare")));
        cmd.arg("--prepare")
            .arg("--minecraft-dir")
            .arg(self.paths().root())
            .arg("--server-jar")
            .arg(&server_jar)
            .arg("--output")
            .arg(&output);
        if let Some(json) = &pinned_json {
            cmd.arg("--version-json").arg(json);
        }
        if build.info.prepare_takes("--java-home")
            && let Some(home) = java.parent().and_then(Path::parent)
        {
            cmd.arg("--java-home").arg(home);
        }
        if build.info.prepare_takes("--complete") {
            cmd.arg("--complete");
        }
        let json_progress = build.info.prepare_takes("--progress");
        if json_progress {
            cmd.args(["--progress", "json"]);
        }
        let messages = self.run_prepare(cmd, &build.dir, json_progress).await?;
        Ok(PrepareReport {
            tag: tag.to_owned(),
            output,
            up_to_date: false,
            dry_run,
            messages,
        })
    }

    /// El JSON de la versión que `horizon-prepare` acepta. Mojang republica el JSON de
    /// una versión (el índice de assets, a veces librerías; los jars no) y una build solo conoce los
    /// que había al publicarse: los fija su `research-lock.json` y rechaza el que Shard
    /// bajó después (26.3 el 17-dic-2026, `8a56e718…`, en la nightly del 13-dic). Como
    /// hace horizon-launcher, se baja de Mojang el que fija la build, por su SHA-1, con
    /// las librerías que pida y falten, y se le pasa con `--version-json`. `None` si el
    /// de Shard ya lo acepta, si la build no tiene esa opción o si su lock no se entiende
    /// (entonces decide `horizon-prepare`, como antes).
    async fn horizon_pinned_version_json(
        &self,
        build: &InstalledBuild,
        mc: &str,
    ) -> Result<Option<PathBuf>> {
        if !build.info.prepare_takes("--version-json") {
            return Ok(None);
        }
        let lock: Option<serde_json::Value> = read_json(&build.dir.join("research-lock.json"))
            .await
            .ok()
            .flatten();
        let Some(pinned) = lock.as_ref().and_then(|l| api::pinned_version_jsons(l, mc)) else {
            return Ok(None);
        };
        let ours = self
            .paths()
            .versions_dir()
            .join(single_segment(mc)?)
            .join(format!("{mc}.json"));
        if let Ok(sha1) = crate::download::sha1_file(&ours).await
            && pinned.contains(&sha1)
        {
            return Ok(None);
        }
        let sha1 = &pinned[0];
        let task = DownloadTask {
            url: api::version_json_url(sha1, mc),
            dest: self
                .horizon_dir()
                .join("versions")
                .join(single_segment(mc)?)
                .join(format!("{sha1}.json")),
            sha1: Some(sha1.clone()),
            size: None,
        };
        if !crate::download::is_valid(&task, Verify::Full).await {
            crate::download::download_one(self.http(), &task).await?;
        }
        let version: crate::meta::VersionInfo = read_json(&task.dest)
            .await?
            .ok_or_else(|| Error::io(&task.dest, std::io::ErrorKind::NotFound.into()))?;
        let platform = crate::meta::rules::Platform::current();
        let features = crate::meta::rules::Features::new();
        let libs: Vec<_> = version
            .libraries
            .iter()
            .flat_map(|l| l.resolve(&platform, &features))
            .collect();
        let concurrency = self.settings().await.max_concurrent_downloads;
        crate::download::download_all(
            self.http(),
            self.library_downloads(&libs)?,
            concurrency,
            // `horizon-prepare` comprueba el SHA-1 de cada una: una a medias con el tamaño
            // justo la haría fallar siempre.
            Verify::Full,
            |_, _| {},
        )
        .await?;
        Ok(Some(task.dest))
    }

    async fn run_prepare(&self, cmd: Command, cwd: &Path, json: bool) -> Result<Vec<String>> {
        let task_id = next_task_id();
        let tarea = TaskGuard::new(&self.inner.events, task_id);
        let result = self.run_prepare_tarea(cmd, cwd, json, task_id).await;
        tarea.finish(&result);
        result
    }

    async fn run_prepare_tarea(
        &self,
        mut cmd: Command,
        cwd: &Path,
        json: bool,
        task_id: u64,
    ) -> Result<Vec<String>> {
        tracing::info!(cmd = ?cmd.as_std(), "horizon-prepare");
        let mut child = cmd
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| Error::io(cwd, e))?;
        let mut stderr = child.stderr.take().expect("piped");
        let stderr_task = tokio::spawn(async move {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s).await;
            s
        });
        let mut messages = std::collections::VecDeque::new();
        let mut error = None;
        let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let parsed = if json {
                api::parse_progress_line(&line)
            } else {
                api::PrepareLine::Message(line)
            };
            match parsed {
                api::PrepareLine::Fraction(f) => self.inner.events.emit(Event::Progress {
                    task_id,
                    owner: None,
                    stage: "horizon_prepare".into(),
                    done: (f * 1000.0) as u64,
                    total: 1000,
                    unit: ProgressUnit::Permille,
                }),
                api::PrepareLine::Message(m) => {
                    tracing::info!(target: "horizon_prepare", "{m}");
                    if messages.len() == KEPT_MESSAGES {
                        messages.pop_front();
                    }
                    messages.push_back(m);
                }
                api::PrepareLine::Error(e) => error = Some(e),
                api::PrepareLine::Other => {}
            }
        }
        let status = child.wait().await.map_err(|e| Error::io(cwd, e))?;
        let stderr = stderr_task.await.unwrap_or_default();
        if !status.success() {
            let why = error
                .or_else(|| {
                    stderr
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| format!("exited with {status}"));
            return Err(Error::HorizonPrepareFailed(why));
        }
        Ok(messages.into())
    }

    /// Para `prepare_launch`: la build de la instancia, preparada.
    pub(crate) async fn horizon_ready_build(
        &self,
        instance: &Instance,
        account: Option<&str>,
    ) -> Result<InstalledBuild> {
        let tag = instance.game.loader_version.as_deref().ok_or_else(|| {
            Error::InvalidInput(format!(
                "instance {} does not say which Horizon build it uses",
                instance.id
            ))
        })?;
        let build = self.horizon_build(tag).await?;
        // `--check` antes de cada inicio; si falta algo, se prepara.
        self.prepare_horizon(tag, account, false).await?;
        Ok(build)
    }
}

/// `<exe> --launch-api` con tiempo límite; devuelve stdout.
async fn run_launch_api(exe_path: &Path) -> Result<String> {
    let dir = exe_path.parent().unwrap_or(Path::new("."));
    let mut cmd = Command::new(exe_path);
    cmd.arg("--launch-api")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // The build was just unpacked by this process: a thread that forked meanwhile keeps the
    // binary open for writing until its child execs, and the kernel answers ETXTBSY. That
    // lasts milliseconds, so wait it out.
    let busy_until = tokio::time::Instant::now() + Duration::from_secs(5);
    let child = loop {
        match cmd.spawn() {
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && tokio::time::Instant::now() < busy_until =>
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            r => break r.map_err(|e| Error::io(exe_path, e))?,
        }
    };
    let out = tokio::time::timeout(PROBE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| {
            Error::HorizonIncompatible(format!(
                "{} --launch-api did not answer (build without Launch API?)",
                exe_path.display()
            ))
        })?
        .map_err(|e| Error::io(exe_path, e))?;
    if !out.status.success() {
        return Err(Error::HorizonIncompatible(format!(
            "{} --launch-api exited with {}",
            exe_path.display(),
            out.status
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Etiqueta por defecto al importar: el nombre de la carpeta o del archivo.
fn default_import_tag(path: &Path) -> Result<String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tag = name
        .strip_suffix(".tar.gz")
        .or_else(|| name.strip_suffix(".zip"))
        .unwrap_or(&name)
        .to_owned();
    if tag.is_empty() {
        return Err(Error::InvalidInput(
            "cannot infer the tag: use --tag".into(),
        ));
    }
    Ok(tag)
}

/// La carpeta con `horizon-client` dentro de lo desempaquetado: la raíz o su
/// única subcarpeta.
async fn build_root(staging: &Path) -> Result<PathBuf> {
    if tokio::fs::try_exists(staging.join(exe("horizon-client")))
        .await
        .unwrap_or(false)
    {
        return Ok(staging.to_path_buf());
    }
    let mut entries = tokio::fs::read_dir(staging)
        .await
        .map_err(|e| Error::io(staging, e))?;
    let mut dirs = Vec::new();
    while let Some(e) = entries
        .next_entry()
        .await
        .map_err(|e| Error::io(staging, e))?
    {
        if e.file_type().await.is_ok_and(|t| t.is_dir()) {
            dirs.push(e.path());
        }
    }
    match dirs.as_slice() {
        [only]
            if tokio::fs::try_exists(only.join(exe("horizon-client")))
                .await
                .unwrap_or(false) =>
        {
            Ok(only.clone())
        }
        _ => Err(Error::HorizonIncompatible(
            "not a Horizon build: horizon-client is missing".into(),
        )),
    }
}

pub(crate) fn unpack(archive: &Path, dest: &Path) -> Result<()> {
    let name = archive.to_string_lossy();
    if name.ends_with(".zip") {
        return crate::install::extract_zip(archive, dest, &[]);
    }
    if !name.ends_with(".tar.gz") && !name.ends_with(".tgz") {
        return Err(Error::InvalidInput(format!(
            "{}: expected a folder, .tar.gz or .zip",
            archive.display()
        )));
    }
    let file = std::fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    // `unpack` rechaza rutas absolutas y con `..`.
    tar.unpack(dest).map_err(|e| Error::io(archive, e))
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io(from, e))? {
        let entry = entry.map_err(|e| Error::io(from, e))?;
        let kind = entry.file_type().map_err(|e| Error::io(entry.path(), e))?;
        let dest = to.join(entry.file_name());
        // `.local/` es el borrador de `horizon-prepare` (más de 1 GB): se rehace.
        if entry.file_name() == ".local" {
            continue;
        }
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if kind.is_file() {
            // `fs::copy` conserva los permisos (el bit de ejecución).
            std::fs::copy(entry.path(), &dest).map_err(|e| Error::io(entry.path(), e))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod props_extraccion;
#[cfg(test)]
mod props_sumas;
#[cfg(test)]
mod tests;
