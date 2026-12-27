//! "Horizon" instances: the Rust Minecraft client from horizon-rust, launched with its
//! Launch API (HORIZON-PLAN.md, docs/horizon.md).
//!
//! On disk:
//! - `horizon/builds/<tag>/`: the build exactly as it comes out of the archive (it is not
//!   split); `horizon/builds/<tag>.json` says where it came from and what
//!   `--launch-api` answered.
//! - `horizon/prepared/<tag>/`: the resources that `horizon-prepare` writes.
//! - `horizon/server/<mc>.jar`: the server jar that the first preparation asks for.
//!
//! The session reaches `horizon-client` through stdin, never through arguments.

pub mod api;
pub mod graphics;
pub mod release;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

use crate::auth::{AccountKind, AuthError};
use crate::backup::BackupEntry;
use crate::download::{DownloadTask, Sha256File, Verify};
use crate::events::{Event, ProgressUnit, TaskGuard};
use crate::file_lock::take_turn;
use crate::fsutil::{BorraAlSoltar, blocking, now_secs, read_json, sync_tree, write_json};
use crate::install::next_task_id;
use crate::instance::{
    GameVersion, Instance, LoaderKind, NewInstance, one_line_name, rename_waiting,
};
use crate::launch::hide_console;
use crate::launcher::Core;
use crate::paths::single_segment;
use crate::{Error, Result};

pub use api::{BuildContent, BuildInfo};

/// How long `--launch-api` may take (it starts nothing).
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// How old the release list may be to say whether there is a newer build (as in Fabric and Forge).
const RELEASES_TTL: Duration = Duration::from_secs(30 * 60);
/// `horizon-prepare` messages that are kept for the report.
const KEPT_MESSAGES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildSource {
    /// Downloaded release with the Horizon signature verified.
    Release,
    /// Local folder or file: nobody verified its signature.
    Import,
}

/// An installed build.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstalledBuild {
    pub tag: String,
    pub source: BuildSource,
    /// SHA-256 of the downloaded file (releases only).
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
    /// It was already on disk: nothing was downloaded.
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
    /// It was already up to date (`--check`): nothing was prepared.
    pub up_to_date: bool,
    pub dry_run: bool,
    /// Latest `horizon-prepare` messages (including warnings such as the asset index one).
    pub messages: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HorizonUpdate {
    pub instance_id: String,
    pub dry_run: bool,
    pub from: Option<String>,
    pub to: String,
    pub mc_from: String,
    /// Minecraft of the new build. `None` = not known: with `dry_run` and the build not downloaded.
    pub mc_to: Option<String>,
    pub updated: bool,
    /// Backup made before changing it (only if it changed and without `dry_run`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupEntry>,
}

/// Name of an executable of the build on this platform.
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

    /// The turn to install the build `tag`, in this process and between processes. It waits for as
    /// long as the other install takes: a download has no known limit.
    async fn horizon_build_turn(&self, tag: &str) -> Option<File> {
        take_turn(self.paths().root(), &format!("horizon-{tag}"), None)
            .await
            .unwrap_or(None)
    }

    /// Prepared resources of a build.
    pub fn horizon_prepared_dir(&self, tag: &str) -> Result<PathBuf> {
        Ok(self
            .horizon_dir()
            .join("prepared")
            .join(single_segment(tag)?))
    }

    /// Installed builds, from newest to oldest.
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

    /// An installed build; `version_not_found` if it is not there or a power cut left one of its
    /// programs empty.
    pub async fn horizon_build(&self, tag: &str) -> Result<InstalledBuild> {
        let dir = self.horizon_build_dir(tag)?;
        let mut build: InstalledBuild = read_json(&self.horizon_build_meta(tag)?)
            .await?
            .ok_or_else(|| Error::VersionNotFound(format!("Horizon {tag} (not installed)")))?;
        for program in ["horizon-client", "horizon-prepare"] {
            let whole = tokio::fs::metadata(dir.join(exe(program)))
                .await
                .is_ok_and(|m| m.is_file() && m.len() > 0);
            if !whole {
                return Err(Error::VersionNotFound(format!(
                    "Horizon {tag} ({program} is missing or empty: install the build again)"
                )));
            }
        }
        build.dir = dir;
        Ok(build)
    }

    /// The build `tag`, if it is installed and its programs run on this computer. The data folder
    /// can come from another system, or through a disk that keeps no execute permission.
    async fn horizon_build_that_runs(&self, tag: &str) -> Option<InstalledBuild> {
        let build = self.horizon_build(tag).await.ok()?;
        for program in ["horizon-client", "horizon-prepare"] {
            let out = launch_api_output(&build.dir.join(exe(program)))
                .await
                .ok()?;
            // On macOS, a program of another system starts (`sh` tries to read it) and fails. One
            // that takes too long does run: a busy computer is no reason to replace it.
            if out.is_some_and(|o| !o.status.success()) {
                return None;
            }
        }
        Some(build)
    }

    /// Asks the build which Launch API it speaks, which Minecraft and which Java it needs.
    pub async fn probe_horizon(&self, dir: &Path) -> Result<BuildInfo> {
        let client = run_launch_api(&dir.join(exe("horizon-client"))).await?;
        let prepare = run_launch_api(&dir.join(exe("horizon-prepare"))).await?;
        BuildInfo::from_replies(&client, &prepare)
    }

    /// Downloads and installs a build (`latest` or a tag) with its signature verified.
    pub async fn install_horizon_build(&self, wanted: &str, dry_run: bool) -> Result<BuildInstall> {
        self.install_horizon_build_with(
            wanted,
            dry_run,
            release::platform_archive(),
            release::RELEASE_KEYS,
        )
        .await
    }

    async fn horizon_releases_url(&self) -> String {
        let url = self
            .settings()
            .await
            .horizon_releases_url
            .unwrap_or_else(|| release::DEFAULT_RELEASES_URL.to_owned());
        format!("{url}?per_page=100")
    }

    /// Tag of the newest published build, if it is from a later day than the build `tag`. The
    /// window looks each time it opens a Horizon instance, and GitHub limits the requests: the
    /// list can be [`RELEASES_TTL`] old, and `tag` newer than all of it.
    pub async fn newer_horizon_build(&self, tag: &str) -> Result<Option<String>> {
        let releases: Vec<release::Release> = self
            .http()
            .get_json_cached(&self.horizon_releases_url().await, RELEASES_TTL)
            .await?;
        let latest = release::platform_archive()
            .and_then(|archive| release::pick(&releases, "latest", archive))
            .map(|pick| pick.version);
        let day = |tag: &str| release::day(&releases, tag);
        Ok(latest.filter(|latest| match (day(tag), day(latest)) {
            (Some(old), Some(new)) => new > old,
            _ => false,
        }))
    }

    /// `archive`: name of the package in the release, `None` if there is none for this platform.
    pub(crate) async fn install_horizon_build_with(
        &self,
        wanted: &str,
        dry_run: bool,
        archive: Option<&str>,
        keys: &[&str],
    ) -> Result<BuildInstall> {
        if wanted != "latest"
            && let Some(build) = self.horizon_build_that_runs(wanted).await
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
        let archive = archive.ok_or_else(|| {
            Error::HorizonIncompatible("Horizon publishes no builds for this platform".into())
        })?;
        let releases: Vec<release::Release> = self
            .http()
            .get_json(&self.horizon_releases_url().await)
            .await?;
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
        // Before looking whether it is installed: the second of two installs finds the first one's.
        let turn = if dry_run {
            None
        } else {
            self.horizon_build_turn(&tag).await
        };
        if let Some(build) = self.horizon_build_that_runs(&tag).await {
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
            let file = BorraAlSoltar(file);
            crate::download::download_sha256(
                self.http(),
                &Sha256File {
                    url: &asset.browser_download_url,
                    sha256: &sha256,
                    size: (asset.size > 0).then_some(asset.size),
                },
                &file.0,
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
            // In its own task, with the turn: dropping the install does not leave it half unpacked,
            // and the next one waits for it to end.
            let core = self.clone();
            tokio::spawn(async move {
                let build = core
                    .unpack_and_register(&file.0, &tag, BuildSource::Release, Some(sha256))
                    .await;
                drop(file);
                drop(turn);
                build
            })
            .await
            .unwrap_or_else(|e| Err(Error::InvalidInput(format!("install task: {e}"))))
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

    /// Imports a local build (a folder like `horizon-launcher/versions/<tag>` or its
    /// `.tar.gz`/`.zip`). It has no verified signature: it is stored as `import`.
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
        let _turn = if dry_run {
            None
        } else {
            self.horizon_build_turn(&tag).await
        };
        if self.horizon_build_that_runs(&tag).await.is_some() {
            return Err(Error::InvalidInput(format!(
                "Horizon build {tag} already exists; pick another tag with --tag"
            )));
        }
        if dry_run {
            let info = if meta.is_dir() {
                // As the real import finds it: with a root folder or not, and by its full path
                // (its programs run in another folder).
                let full = std::path::absolute(path).map_err(|e| Error::io(path, e))?;
                Some(self.probe_horizon(&build_root(&full).await?).await?)
            } else {
                None
            };
            return Ok(InstalledBuild {
                tag,
                source: BuildSource::Import,
                sha256: None,
                installed_at: now_secs(),
                // An archive that is not unpacked cannot be queried.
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
            // Official archives have a root folder (`horizon-linux-x86_64/`).
            let root = build_root(staging).await?;
            // Its JSON is flushed and says that the build is installed: the files go before it.
            let files = root.clone();
            blocking(move || sync_tree(&files)).await?;
            let info = self.probe_horizon(&root).await?;
            let dest = self.horizon_build_dir(tag)?;
            // The one there leaves whole and last: with a game open from it, Windows does not move
            // it, and deleting it first would leave half a build.
            let old = staging.with_file_name(format!(".{tag}.{:08x}.tmp", fastrand::u32(..)));
            let there = tokio::fs::symlink_metadata(&dest).await.is_ok();
            if there {
                tokio::fs::rename(&dest, &old)
                    .await
                    .map_err(|e| Error::io(&dest, e))?;
            }
            // On Windows, an antivirus can have one of the programs just run open.
            let to = dest.clone();
            if let Err(e) =
                blocking(move || rename_waiting(&root, &to).map_err(|e| Error::io(&to, e))).await
            {
                if there {
                    let _ = tokio::fs::rename(&old, &dest).await;
                }
                return Err(e);
            }
            let _ = tokio::fs::remove_dir_all(&old).await;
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

    /// Creates a Horizon instance with the build `build` (`latest`, an already installed tag
    /// or one to download).
    pub async fn create_horizon_instance(
        &self,
        name: &str,
        build: &str,
        dry_run: bool,
    ) -> Result<(Option<Instance>, BuildInstall)> {
        // What `create_instance` checks, before downloading anything.
        let clean = one_line_name(name);
        if clean.is_empty() {
            return Err(Error::InvalidInput("the name cannot be empty".into()));
        }
        self.unique_instance_id(&clean).await?;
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
                    extra: Default::default(),
                },
            })
            .await?;
        Ok((Some(instance), install))
    }

    /// Switches the instance to the newest build. The previous one stays on disk until it is
    /// deleted by hand (in case the new one does not start). Like a version change, it makes a
    /// backup first: a build for a newer Minecraft converts the worlds when it opens them.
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
        let mut backup = None;
        if updated && !dry_run {
            let b = install
                .build
                .as_ref()
                .expect("without dry_run there is a build");
            let game = GameVersion {
                mc: b.info.minecraft.clone(),
                loader_version: Some(b.tag.clone()),
                ..instance.game.clone()
            };
            let label = format!(
                "antes de actualizar Horizon desde {}",
                from.as_deref().unwrap_or("?")
            );
            (_, backup) = self
                .change_instance_version(&instance.id, game, Some(label))
                .await?;
        }
        Ok(HorizonUpdate {
            instance_id: instance.id,
            dry_run,
            from,
            to: install.tag,
            mc_from: instance.game.mc,
            mc_to: install.build.map(|b| b.info.minecraft),
            updated,
            backup,
        })
    }

    /// `horizon-prepare --check`: the build resources are complete and up to date.
    pub async fn horizon_prepared(&self, build: &InstalledBuild) -> Result<bool> {
        let output = self.horizon_prepared_dir(&build.tag)?;
        let status = hide_console(&mut Command::new(build.dir.join(exe("horizon-prepare"))))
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

    /// Prepares the build resources with Shard's Minecraft files. A Microsoft account (the
    /// one that owns the game) is needed: it is what justifies downloading the server jar.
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
        // By hash, not by size: `horizon-prepare` checks the SHA-1 of each file.
        let installed = self.install_version(mc, Verify::Full).await?;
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

        // `horizon-prepare --prepare` is a third-party program: we cannot guarantee that it does
        // not open connections, so it is not launched with `offline`. `--check`
        // (`horizon_prepared`) and `--launch-api` (`run_launch_api`) are not blocked: they are
        // local modes (the first only receives the already prepared folder, the second only
        // prints a JSON) and without them a ready build could be neither started nor
        // registered. The invariant treats them as local; there is no way to verify that in a
        // third-party program.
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

    /// The version JSON that `horizon-prepare` accepts. Mojang republishes the JSON of a
    /// version (the asset index, sometimes libraries; not the jars) and a build only knows
    /// the ones that existed when it was published: its `research-lock.json` pins them and
    /// rejects the one Shard downloaded later (26.3 on 17-Dec-2026, `8a56e718…`, in the
    /// nightly of 13-Dec). As horizon-launcher does, the one the build pins is downloaded
    /// from Mojang, by its SHA-1, with the libraries it asks for and are missing, and it is
    /// passed with `--version-json`. `None` if Shard's JSON is already accepted, if the build
    /// has no such option or if its lock is not understood (then `horizon-prepare` decides,
    /// as before).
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
            // `horizon-prepare` checks the SHA-1 of each one: a partial one with exactly the right
            // size would always make it fail.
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
        let mut child = hide_console(&mut cmd)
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

    /// For `prepare_launch`: the instance's build, prepared.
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
        // `--check` before each start; if something is missing, it is prepared.
        self.prepare_horizon(tag, account, false).await?;
        Ok(build)
    }
}

/// `<exe> --launch-api` with a time limit; returns stdout.
async fn run_launch_api(exe_path: &Path) -> Result<String> {
    let out = launch_api_output(exe_path).await?.ok_or_else(|| {
        Error::HorizonIncompatible(format!(
            "{} --launch-api did not answer (build without Launch API?)",
            exe_path.display()
        ))
    })?;
    if !out.status.success() {
        return Err(Error::HorizonIncompatible(format!(
            "{} --launch-api exited with {}",
            exe_path.display(),
            out.status
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Runs `<exe> --launch-api`; `None` if it does not end in time.
async fn launch_api_output(exe_path: &Path) -> Result<Option<std::process::Output>> {
    // It runs in its own folder, where a relative path would no longer be found.
    let exe_path = &std::path::absolute(exe_path).map_err(|e| Error::io(exe_path, e))?;
    let dir = exe_path.parent().unwrap_or(Path::new("."));
    let mut cmd = Command::new(exe_path);
    hide_console(&mut cmd)
        .arg("--launch-api")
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
    match tokio::time::timeout(PROBE_TIMEOUT, child.wait_with_output()).await {
        Ok(out) => out.map(Some).map_err(|e| Error::io(exe_path, e)),
        Err(_) => Ok(None),
    }
}

/// Default label when importing: the name of the folder or the file.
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

/// The folder with `horizon-client` inside the unpacked content: the root or its only
/// subfolder.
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
    // `unpack` rejects absolute paths and paths with `..`.
    tar.unpack(dest).map_err(|e| Error::io(archive, e))
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io(from, e))? {
        let entry = entry.map_err(|e| Error::io(from, e))?;
        let kind = entry.file_type().map_err(|e| Error::io(entry.path(), e))?;
        let dest = to.join(entry.file_name());
        // `.local/` is the scratch area of `horizon-prepare` (over 1 GB): it is rebuilt.
        if entry.file_name() == ".local" {
            continue;
        }
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if kind.is_file() {
            // `fs::copy` keeps the permissions (the execute bit).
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
