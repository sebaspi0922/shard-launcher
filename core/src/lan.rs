//! Playing with friends without a server: e4mc (`docs/jugar-con-amigos.md`, "Java con e4mc"
//! and "Leer el link de e4mc").
//!
//! e4mc is a free mod: when the world is opened to LAN it publishes it through a relay and
//! writes the domain to be shared in the log. Since 6.0, if the friend has the mod too, it
//! tries a direct connection. Here it is installed from Modrinth with the
//! content installer (which picks the build by loader and version and brings Fabric API),
//! it is disabled without deleting it and that domain is read from the log. The log text is
//! data: it is never interpreted as a command or opened as a URL.

use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;

use crate::backup::BackupEntry;
use crate::content::types::{DependencyKind, loader_names};
use crate::content::{
    Content, ContentFile, ContentKind, ContentVersion, InstallOutcome, InstalledContent, Source,
    disk_path, is_compatible, load_index, pick_best, update_index,
};
use crate::doctor::read_tail;
use crate::instance::{GameVersion, Instance, LoaderKind};
use crate::logs::{LogSource, READ_LOG_MAX_BYTES, strip_ansi};
use crate::{Core, Error, Result};

mod join;
#[cfg(test)]
mod tests;

pub use join::{Invite, InviteError, JoinInstance, JoinPlan};

/// Id de e4mc en Modrinth (slug `e4mc`).
pub const E4MC_PROJECT: &str = "qANg5Jrr";

/// Default label of the backup made before switching from Vanilla to Fabric. It shows in the
/// UI's backup list, like the one from `update_loader`.
const BACKUP_LABEL: &str = "antes de cambiar a Fabric para jugar con amigos";

/// How long [`Content::lan_status`] waits for Modrinth before leaving `compatible` unknown.
const COMPATIBLE_TIMEOUT: Duration = Duration::from_secs(5);

/// State of e4mc in an instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanStatus {
    pub instance_id: String,
    /// e4mc is in `mods/`, active or `.disabled`.
    pub installed: bool,
    /// And active, with a loader that loads it and not known to be for another Minecraft
    /// version: when the world is opened to LAN, it publishes it. On Vanilla, or with
    /// `compatible: false`, it is `false` even if the file is active.
    pub enabled: bool,
    /// Whether the active build is for the instance's loader and Minecraft version, according
    /// to Modrinth. `None` if it is not known (without network, a file Modrinth does not know)
    /// or there is no active e4mc that the loader loads.
    pub compatible: Option<bool>,
    /// File in `mods/` (without `.disabled`).
    pub file: Option<String>,
    pub version: Option<String>,
}

/// Opciones de [`Content::lan_setup`].
#[derive(Debug, Clone, Default)]
pub struct LanSetupOptions {
    /// On a Vanilla instance, allows switching it to Fabric (with a backup first). Without this,
    /// Vanilla gives `invalid_input`: changing the loader has to be asked for by someone.
    pub switch_to_fabric: bool,
    /// Plan only: nothing is downloaded, copied or changed.
    pub dry_run: bool,
    /// Label of the backup made before the switch to Fabric; without it, a default one.
    pub backup_label: Option<String>,
}

/// Resultado de [`Content::lan_setup`].
#[derive(Debug, Clone, Serialize)]
pub struct LanSetup {
    pub instance_id: String,
    pub dry_run: bool,
    /// Something changed (or would change, in a `dry_run`). Repeating on a ready instance gives
    /// `false`.
    pub changed: bool,
    /// The instance went (or would go) from Vanilla to Fabric.
    pub switched_to_fabric: bool,
    /// Backup made before the switch to Fabric.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupEntry>,
    /// e4mc was disabled and was enabled again.
    pub reenabled: bool,
    /// e4mc files removed (or that would be removed) because their build is not for the
    /// instance's loader or Minecraft version, and then the files of its required dependencies
    /// (Fabric API) that are not for it either.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    /// What the content installer did: e4mc and its dependencies. There is none if no install
    /// was needed, nor in a `dry_run` that switches to Fabric or removes an old e4mc (the plan
    /// depends on that, which was not done yet).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<InstallOutcome>,
    /// State at the end.
    pub status: LanStatus,
}

/// The e4mc link of the open game (see [`Core::lan_link`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanLink {
    pub instance_id: String,
    /// There is an open game of the instance.
    pub running: bool,
    /// Domain that is shared (`palabra-palabra.cl.e4mc.link`), without port. `None` if the game
    /// is closed, if it has not been opened to LAN yet or if publishing stopped.
    pub domain: Option<String>,
    /// What the friend pastes in "Join a friend" ([`Core::lan_invite`]): the domain and, if the
    /// world has mods that they need too, those mods. There is one whenever there is a domain.
    pub invite: Option<String>,
}

fn unsupported(loader: LoaderKind, mc: &str, dependency: Option<&str>) -> Error {
    Error::LanUnsupported {
        loader: loader.as_str().to_owned(),
        mc: mc.to_owned(),
        dependency: dependency.map(str::to_owned),
    }
}

/// Loader with which e4mc is installed: the instance's if it accepts Modrinth mods, Fabric if
/// it is Vanilla (it has to be changed). With another (LabyMod, Horizon, Bedrock…) there is
/// no build.
fn lan_loader(game: &GameVersion) -> Result<LoaderKind> {
    match game.loader {
        LoaderKind::Vanilla => Ok(LoaderKind::Fabric),
        l if !loader_names(l).is_empty() => Ok(l),
        l => Err(unsupported(l, &game.mc, None)),
    }
}

/// The instance loads Modrinth mods: on Vanilla (or LabyMod, Horizon…) an e4mc that is in
/// `mods/` is not loaded.
fn loads_e4mc(game: &GameVersion) -> bool {
    lan_loader(game).is_ok_and(|l| l == game.loader)
}

fn is_e4mc(c: &InstalledContent) -> bool {
    c.kind == ContentKind::Mod
        && c.source == Source::Modrinth.as_str()
        && c.project_id.as_deref() == Some(E4MC_PROJECT)
}

/// A mod that `lan_setup` removes, to put it back if the new ones cannot be installed.
struct KeptMod {
    path: PathBuf,
    bytes: Vec<u8>,
    entry: Option<ContentFile>,
}

impl Content {
    /// Whether e4mc is installed, active and, if Modrinth can say it, for the instance's loader
    /// and Minecraft version (`compatible`). It changes nothing: [`Content::lan_setup`] installs
    /// the build that fits. Without network it does not fail: it answers with what is on disk.
    pub async fn lan_status(&self, instance: &str) -> Result<LanStatus> {
        let inst = self.core.find_instance(instance).await?;
        self.lan_status_of(&inst).await
    }

    async fn lan_files(&self, instance_id: &str) -> Result<Vec<InstalledContent>> {
        let mut files = self.list_disk(instance_id).await?;
        files.retain(is_e4mc);
        Ok(files)
    }

    async fn lan_status_of(&self, inst: &Instance) -> Result<LanStatus> {
        let files = self.lan_files(&inst.id).await?;
        let shown = files.iter().find(|c| c.enabled).or(files.first());
        let active = shown.filter(|c| c.enabled && loads_e4mc(&inst.game));
        let compatible = match active {
            Some(c) => self.lan_compatible(&inst.game, c).await,
            None => None,
        };
        Ok(LanStatus {
            instance_id: inst.id.clone(),
            installed: shown.is_some(),
            enabled: active.is_some() && compatible != Some(false),
            compatible,
            file: shown.map(|c| c.file.clone()),
            version: shown.and_then(|c| c.version_number.clone()),
        })
    }

    /// Whether the installed build is for the instance's loader and Minecraft version.
    ///
    /// What counts is what its author lists on Modrinth, not the range inside the jar: that one
    /// is open (`>=26.1-`), so the loader accepts it on 26.4, where the game crashes. `false`
    /// needs both answers: the builds for this instance, the same list [`Content::lan_setup`]
    /// chooses from, do not have it, and its own entry does not list the instance either.
    /// Without one of them (no network, removed from Modrinth) it is `None`.
    async fn lan_compatible(&self, game: &GameVersion, c: &InstalledContent) -> Option<bool> {
        let id = c.version_id.as_deref()?;
        let mc = Some(game.mc.as_str());
        let ask = async {
            let builds = self
                .versions(Source::Modrinth, E4MC_PROJECT, mc, Some(game.loader))
                .await?;
            if builds.iter().any(|b| b.id == id) {
                return Ok(true);
            }
            let build = self.version(Source::Modrinth, E4MC_PROJECT, id).await?;
            let loaders: Vec<String> = loader_names(game.loader)
                .into_iter()
                .map(str::to_owned)
                .collect();
            Ok::<_, Error>(is_compatible(&build, mc, &loaders))
        };
        match tokio::time::timeout(COMPATIBLE_TIMEOUT, ask).await {
            Ok(Ok(fits)) => Some(fits),
            Ok(Err(e)) => {
                tracing::debug!(error = %e, "could not check whether e4mc fits the instance");
                None
            }
            Err(_) => {
                tracing::debug!("Modrinth took too long to say whether e4mc fits the instance");
                None
            }
        }
    }

    /// The e4mc file in `mods/`, active or not. Disk only.
    pub(crate) async fn lan_file(&self, instance: &str) -> Result<Option<String>> {
        let inst = self.core.find_instance(instance).await?;
        let files = self.lan_files(&inst.id).await?;
        let shown = files.iter().find(|c| c.enabled).or(files.first());
        Ok(shown.map(|c| c.file.clone()))
    }

    /// That all the mandatory dependencies of the build to be installed have a version for that
    /// loader and that Minecraft. The installer skips them with a warning; here, without them,
    /// e4mc does not start.
    async fn check_dependencies(
        &self,
        builds: &[ContentVersion],
        loader: LoaderKind,
        mc: &str,
    ) -> Result<()> {
        let Some(best) = pick_best(builds.to_vec()) else {
            return Err(unsupported(loader, mc, None));
        };
        for dep in &best.dependencies {
            let (DependencyKind::Required, Some(project)) = (dep.kind, &dep.project_id) else {
                continue;
            };
            if self
                .versions(Source::Modrinth, project, Some(mc), Some(loader))
                .await?
                .is_empty()
            {
                return Err(unsupported(loader, mc, Some(project)));
            }
        }
        Ok(())
    }

    /// "Preparar para amigos" (prepare for friends): leaves e4mc installed and active.
    ///
    /// First it asks Modrinth for the e4mc builds for the instance's loader and Minecraft
    /// version (on Vanilla, the Fabric ones); with none it gives `lan_unsupported` and without
    /// network `offline`, touching nothing. With that:
    ///
    /// - One of those builds already installed and active: touches nothing (`changed: false`).
    /// - Installed and disabled: enables it again.
    /// - An e4mc that is not one of those builds (the instance changed version or loader):
    ///   removes it (`removed`) and installs the right one.
    /// - A required dependency of the build that stays or is installed (Fabric API) whose
    ///   installed version is not for this loader and Minecraft: removes it too and installs
    ///   the right one. The installer alone would skip it as already installed.
    /// - If there is none, it installs it with [`Content::install_many`], which picks the build
    ///   for the instance's loader and Minecraft version (for 26.x Modrinth only gives the
    ///   `-modern`), verifies it with the API hash and installs Fabric API when the build asks
    ///   for it. Beforehand it checks that those dependencies have a version.
    /// - On Vanilla, even if e4mc is already in `mods/` (Vanilla does not load it), with
    ///   `switch_to_fabric` it makes a backup and moves the instance to Fabric (the loader
    ///   version is left at "the most recent"). If the install fails afterwards, the instance
    ///   goes back to Vanilla; the backup stays.
    pub async fn lan_setup(&self, instance: &str, opts: LanSetupOptions) -> Result<LanSetup> {
        let inst = self.core.find_instance(instance).await?;
        let mc = inst.game.mc.as_str();
        let loader = lan_loader(&inst.game)?;
        let builds = self
            .versions(Source::Modrinth, E4MC_PROJECT, Some(mc), Some(loader))
            .await?;
        if builds.is_empty() {
            return Err(unsupported(loader, mc, None));
        }
        let mut out = LanSetup {
            instance_id: inst.id.clone(),
            dry_run: opts.dry_run,
            changed: false,
            switched_to_fabric: false,
            backup: None,
            reenabled: false,
            removed: Vec::new(),
            install: None,
            status: self.lan_status_of(&inst).await?,
        };

        // What is in `mods/`: a build that works (better if active) and those that do not.
        let fits = |c: &InstalledContent| {
            c.version_id
                .as_deref()
                .is_some_and(|v| builds.iter().any(|b| b.id == v))
        };
        let (good, stale): (Vec<_>, Vec<_>) = self
            .lan_files(&inst.id)
            .await?
            .into_iter()
            .partition(|c| fits(c));
        let good = good.iter().find(|c| c.enabled).or(good.first()).cloned();
        let build = good
            .as_ref()
            .and_then(|c| c.version_id.as_deref())
            .and_then(|v| builds.iter().find(|b| b.id == v))
            .cloned()
            .or_else(|| pick_best(builds.clone()));
        let stale_deps = self
            .stale_dependencies(&inst.id, build.as_ref(), loader, mc)
            .await?;
        let switch = loader != inst.game.loader;
        if !switch
            && stale.is_empty()
            && stale_deps.is_empty()
            && good.as_ref().is_some_and(|c| c.enabled)
        {
            return Ok(out);
        }
        if good.is_none() {
            self.check_dependencies(&builds, loader, mc).await?;
        }
        out.changed = true;
        out.removed = stale
            .iter()
            .chain(&stale_deps)
            .map(|c| c.file.clone())
            .collect();
        out.reenabled = good.as_ref().is_some_and(|c| !c.enabled);
        if switch && !opts.switch_to_fabric {
            return Err(Error::InvalidInput(format!(
                "{} is a vanilla instance and e4mc needs Fabric: allow the switch to \
                 Fabric (a backup is made first)",
                inst.id
            )));
        }
        out.switched_to_fabric = switch;
        if opts.dry_run {
            // The installer's plan depends on the switch to Fabric and on removing the old one: it
            // is only given when there is neither.
            if good.is_none() && !switch && stale.is_empty() && stale_deps.is_empty() {
                out.install = Some(self.install_e4mc(&inst.id, true).await?);
            }
            return Ok(out);
        }

        let old = self.keep_mods(&inst.id, &out.removed).await?;
        if switch {
            let game = GameVersion {
                mc: mc.to_owned(),
                loader,
                loader_version: None,
                extra: Default::default(),
            };
            let label = opts.backup_label.unwrap_or_else(|| BACKUP_LABEL.into());
            let (_, backup) = self
                .core
                .change_instance_version(&inst.id, game, Some(label))
                .await?;
            out.backup = backup;
        }
        let done = self
            .lan_finish(&inst.id, &stale, &stale_deps, good.as_ref())
            .await;
        let install = match done {
            Ok(install) => install,
            Err(e) => {
                if let Err(re) = self.put_back(&inst.id, old).await {
                    tracing::warn!(error = %re, "could not put back the mods that were removed");
                }
                if let Some(c) = good.as_ref().filter(|c| !c.enabled) {
                    let key = format!("mod/{}", c.file);
                    if let Err(re) = self.set_enabled(&inst.id, &key, false).await {
                        tracing::warn!(error = %re, "could not turn e4mc off again");
                    }
                }
                if switch {
                    let previous = inst.game.clone();
                    if let Err(re) = self
                        .core
                        .update_instance(&inst.id, |i| i.game = previous)
                        .await
                    {
                        tracing::warn!(error = %re, "could not switch the instance back to vanilla");
                    }
                }
                return Err(e);
            }
        };
        out.install = install;
        let now = self.core.get_instance(&inst.id).await?;
        out.status = self.lan_status_of(&now).await?;
        Ok(out)
    }

    /// The mods `files` as they are now, with their entry in `content.json`, for `put_back`.
    async fn keep_mods(&self, instance_id: &str, files: &[String]) -> Result<Vec<KeptMod>> {
        let game_dir = self.core.instance_game_dir(instance_id)?;
        let index = load_index(&self.index_path(instance_id)?).await?;
        let mut kept = Vec::new();
        for c in self.list_disk(instance_id).await? {
            if c.kind != ContentKind::Mod || !files.contains(&c.file) {
                continue;
            }
            let path = disk_path(&game_dir, c.kind, &c.file, c.enabled)?;
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|e| Error::io(&path, e))?;
            let entry = index.find(c.kind.as_str(), &c.file).cloned();
            kept.push(KeptMod { path, bytes, entry });
        }
        Ok(kept)
    }

    /// Leaves again the mods that are no longer there.
    async fn put_back(&self, instance_id: &str, kept: Vec<KeptMod>) -> Result<()> {
        for m in kept {
            if tokio::fs::try_exists(&m.path).await.unwrap_or(false) {
                continue;
            }
            // Deleted meanwhile: writing would create its folder again.
            self.core.get_instance(instance_id).await?;
            crate::fsutil::write_atomic(&m.path, &m.bytes).await?;
            if let Some(entry) = m.entry {
                update_index(self, instance_id, |idx| {
                    idx.upsert(entry);
                    Ok(())
                })
                .await?;
            }
        }
        Ok(())
    }

    /// Removes the e4mc and the dependencies that do not work and leaves the right e4mc
    /// active, or installs it. The installer brings back the removed dependencies: with e4mc,
    /// as its dependencies; without, by themselves.
    async fn lan_finish(
        &self,
        instance_id: &str,
        stale: &[InstalledContent],
        stale_deps: &[InstalledContent],
        good: Option<&InstalledContent>,
    ) -> Result<Option<InstallOutcome>> {
        for c in stale.iter().chain(stale_deps) {
            self.remove(instance_id, &format!("mod/{}", c.file)).await?;
        }
        let Some(c) = good else {
            return self.install_e4mc(instance_id, false).await.map(Some);
        };
        if !c.enabled {
            self.set_enabled(instance_id, &format!("mod/{}", c.file), true)
                .await?;
        }
        let mut projects: Vec<&str> = stale_deps
            .iter()
            .filter_map(|d| d.project_id.as_deref())
            .collect();
        projects.dedup();
        if projects.is_empty() {
            return Ok(None);
        }
        self.install_many(instance_id, Source::Modrinth, &projects, None, None, false)
            .await
            .map(Some)
    }

    /// The installed files of `build`'s required dependencies whose version is not for this
    /// loader and Minecraft (the instance changed version). Only files with a known Modrinth
    /// version count: one added by hand is left alone. Without a version for them,
    /// `lan_unsupported`.
    async fn stale_dependencies(
        &self,
        instance_id: &str,
        build: Option<&ContentVersion>,
        loader: LoaderKind,
        mc: &str,
    ) -> Result<Vec<InstalledContent>> {
        let Some(build) = build else {
            return Ok(Vec::new());
        };
        let installed = self.list_disk(instance_id).await?;
        let mut out = Vec::new();
        for dep in &build.dependencies {
            let (DependencyKind::Required, Some(project)) = (dep.kind, &dep.project_id) else {
                continue;
            };
            let files: Vec<&InstalledContent> = installed
                .iter()
                .filter(|c| {
                    c.kind == ContentKind::Mod
                        && c.source == Source::Modrinth.as_str()
                        && c.project_id.as_deref() == Some(project.as_str())
                        && c.version_id.is_some()
                })
                .collect();
            if files.is_empty() {
                continue;
            }
            let fit = self
                .versions(Source::Modrinth, project, Some(mc), Some(loader))
                .await?;
            if fit.is_empty() {
                return Err(unsupported(loader, mc, Some(project)));
            }
            out.extend(
                files
                    .into_iter()
                    .filter(|c| {
                        !fit.iter()
                            .any(|v| Some(v.id.as_str()) == c.version_id.as_deref())
                    })
                    .cloned(),
            );
        }
        Ok(out)
    }

    async fn install_e4mc(&self, instance_id: &str, dry_run: bool) -> Result<InstallOutcome> {
        self.install_many(
            instance_id,
            Source::Modrinth,
            &[E4MC_PROJECT],
            None,
            None,
            dry_run,
        )
        .await
    }

    /// "Quitar e4mc" (remove e4mc): disables it (`.disabled`) without deleting it. Without e4mc it
    /// does nothing.
    pub async fn lan_off(&self, instance: &str) -> Result<LanStatus> {
        let inst = self.core.find_instance(instance).await?;
        for c in self.lan_files(&inst.id).await? {
            if c.enabled {
                self.set_enabled(&inst.id, &format!("mod/{}", c.file), false)
                    .await?;
            }
        }
        self.lan_status_of(&inst).await
    }
}

impl Core {
    /// Ver [`Content::lan_setup`].
    pub async fn lan_setup(&self, instance: &str, opts: LanSetupOptions) -> Result<LanSetup> {
        self.content().lan_setup(instance, opts).await
    }

    /// Ver [`Content::lan_off`].
    pub async fn lan_off(&self, instance: &str) -> Result<LanStatus> {
        self.content().lan_off(instance).await
    }

    /// Ver [`Content::lan_status`].
    pub async fn lan_status(&self, instance: &str) -> Result<LanStatus> {
        self.content().lan_status(instance).await
    }

    /// The domain of the open game, read from its log (`read_log`). It also works when the game
    /// was opened detached and its lines do not go through the bus; with the game closed there is
    /// none, even if the last log has it. It does not open the mods: the app asks every few
    /// seconds.
    pub async fn lan_domain(&self, instance: &str) -> Result<Option<String>> {
        Ok(match self.lan_log(instance).await? {
            Some(LanLogLine::Link(domain)) => Some(domain),
            _ => None,
        })
    }

    /// What the log says about the link of the open game: the current one, or that there is none.
    /// `None` = the log is longer than what `read_log` reads, and that part does not mention it: a
    /// link that was already known still counts.
    pub async fn lan_log(&self, instance: &str) -> Result<Option<LanLogLine>> {
        let inst = self.find_instance(instance).await?;
        if !self.is_instance_running(&inst.id).await {
            return Ok(Some(LanLogLine::Ended));
        }
        let log = self.read_log(&inst.id, LogSource::Latest, 0).await?;
        // The game starts its own log again at midnight: if that is the one read, the domain may
        // be only in Shard's copy, which stopped before.
        let copy = self.instance_dir(&inst.id)?.join("logs/latest.log");
        let before = match &log.path {
            Some(own) if *own != copy => read_tail(&copy, READ_LOG_MAX_BYTES)
                .await
                .unwrap_or_default(),
            _ => String::new(),
        };
        let lines = || before.lines().chain(log.lines.iter().map(String::as_str));
        Ok(match link_in(lines()) {
            Some(domain) => Some(LanLogLine::Link(domain)),
            None if log.truncated && lines().all(|l| parse_log_line(l).is_none()) => None,
            None => Some(LanLogLine::Ended),
        })
    }

    /// The e4mc link of the open game ([`Core::lan_domain`]) and what the friend receives.
    pub async fn lan_link(&self, instance: &str) -> Result<LanLink> {
        let inst = self.find_instance(instance).await?;
        let running = self.is_instance_running(&inst.id).await;
        let domain = self.lan_domain(&inst.id).await?;
        let invite = match &domain {
            // Without being able to read the mods, the domain alone also leads to the world.
            Some(domain) => Some(match self.lan_invite(&inst.id, domain).await {
                Ok(code) => code,
                Err(e) => {
                    tracing::warn!(error = %e, "could not read the mods for the invite");
                    domain.clone()
                }
            }),
            None => None,
        };
        Ok(LanLink {
            instance_id: inst.id,
            running,
            domain,
            invite,
        })
    }
}

// ---------------------------------------------------------------------------
// Reading the log
// ---------------------------------------------------------------------------

/// What a log line says about e4mc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanLogLine {
    /// e4mc published the world with this domain.
    Link(String),
    /// The link is no longer valid: `/e4mc stop`, another session or the world closed.
    Ended,
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("valid regular expression"));
    };
}

// The start of a line. Minecraft's own log4j configuration, the one Vanilla, Fabric and Quilt
// use on every system, writes `[hora] [hilo/NIVEL]: ` and not who speaks. Forge and NeoForge
// bring theirs, with the logger: `[hora] [hilo/NIVEL] [e4mc/]: `.
const CABECERA: &str = r"^\[[^\[\]]*\] \[[^\[\]]*/[A-Z]+\](?: \[[^\[\]]*\])?: ";
// The start of a line that only e4mc writes: its logger (`e4mc_minecraft` before 6.0) or, where
// there is none, the thread. e4mc speaks from the network threads of the integrated server
// (`Netty Server IO #3`; since 1.21.11, `Netty NIO IO #3` or the system's own) and from Netty's
// unnamed ones up to 5.5.2. What a player can write (chat, commands, names) comes out of
// `Server thread` and `Render thread`, and in the network threads always after a text of the
// game's.
const CABECERA_E4MC: &str = r"^\[[^\[\]]*\] (?:\[[^\[\]]*/[A-Z]+\] \[e4mc(?:_minecraft)?/[^\[\]]*\]|\[(?:Netty (?:(?:Epoll )?Server|NIO|Epoll|Kqueue) IO #\d+|nioEventLoopGroup-\d+-\d+)/[A-Z]+\]): ";

// `LOGGER.info("Domain assigned: {}", domain)` en `QuiclimeSession.java`.
re!(
    DOMINIO_ASIGNADO,
    &format!(r"{CABECERA_E4MC}Domain assigned: (?P<domain>\S+)$")
);
// The thread that opens a session, before it has a domain. `/e4mc restart` closes the previous one
// and writes nothing else about it. An `error in e4mc` from another thread is not a sign of that:
// it is the same line when only the direct connection fails, and the link works through the relay.
re!(
    SESION_NUEVA,
    r"^\[[^\[\]]*\] \[e4mc_minecraft-init/[A-Z]+\]"
);

/// Response to `/e4mc stop` (`text.e4mc_minecraft.closeServer`) in each language e4mc has it;
/// the game shows the others in English. No version since 3.2 has changed them.
const TEXTOS_PARADA: [&str; 11] = [
    "Local game no longer publicly hosted",
    "Se ha dejado de compartir públicamente tu partida",
    "Le jeu local n'est plus hébergé publiquement",
    "Kohalik mäng ei ole enam avalikult hostitud",
    "Permainan tempatan tidak lagi dianjurkan secara terbuka",
    "ڤرماٴينن تمڤتن تيدق لاݢي دأنجورکن سچارا تربوک",
    "Το τοπικό παιχνίδι δεν εξυπηρετήται δημόσια πλέον",
    "Локальна гра більше не є загальнодоступною",
    "로컬 게임이 더이상 공개되지 않습니다",
    "不再公开托管本地游戏",
    "本地遊戲不再公開託管",
];

// It arrives through the chat, so only the system message as is is valid, without a player's
// `<nombre>` in front. Since 1.19.1 `ChatComponent` writes the message tag before `[CHAT]`, and
// the tag of a system message is `[System]` (that of unsigned chat, `[Not Secure]`, is not
// valid).
static PUBLICACION_PARADA: LazyLock<Regex> = LazyLock::new(|| {
    let mut textos = String::new();
    for c in TEXTOS_PARADA.join("|").chars() {
        if c.is_ascii() {
            textos.push(c);
        } else {
            // On Windows, with Java 17 or older, the game's console is not UTF-8 and the letter
            // can arrive broken.
            textos.push_str(&format!("[{c}?\u{FFFD}]"));
        }
    }
    Regex::new(&format!(
        r"{CABECERA}(?:\[System\] )?\[CHAT\] (?:{textos})$"
    ))
    .expect("valid regular expression")
});
// The integrated server stops when leaving the world, and e4mc closes its session right after
// this line. It is missing when the game is closed from outside (Shard's Stop button): log4j
// closes first, and there the end of the game ends the link.
re!(SERVIDOR_PARADO, &format!(r"{CABECERA}Stopping server$"));
// Format given by the relay (`palabra-palabra.<relay>.e4mc.link`), in lowercase.
re!(
    DOMINIO_E4MC,
    r"^[a-z0-9-]+-[a-z0-9-]+\.([a-z0-9-]+\.)*e4mc\.link$"
);

/// Maximum length of a domain name.
const MAX_DOMINIO: usize = 253;

/// Reads a line of the game log. It only accepts the domain written by e4mc's logger or from
/// its threads (never a line with `[CHAT]`, which anyone in the game can write) and with the
/// format of e4mc domains.
pub fn parse_log_line(line: &str) -> Option<LanLogLine> {
    // The watcher passes every line through here: the cheap checks first.
    let candidata = [
        "Domain assigned: ",
        "[e4mc_minecraft-init/",
        "[CHAT] ",
        "Stopping server",
    ]
    .iter()
    .any(|m| line.contains(m));
    if !candidata {
        return None;
    }
    let limpia = strip_ansi(line);
    let linea = limpia.trim_end();
    if linea.contains("[CHAT]") {
        return PUBLICACION_PARADA
            .is_match(linea)
            .then_some(LanLogLine::Ended);
    }
    if let Some(c) = DOMINIO_ASIGNADO.captures(linea) {
        let domain = &c["domain"];
        return (domain.len() <= MAX_DOMINIO && DOMINIO_E4MC.is_match(domain))
            .then(|| LanLogLine::Link(domain.to_owned()));
    }
    (SESION_NUEVA.is_match(linea) || SERVIDOR_PARADO.is_match(linea)).then_some(LanLogLine::Ended)
}

/// The current link after these lines, in order: the last domain, unless publishing stopped
/// afterwards.
pub fn link_in<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<String> {
    lines
        .into_iter()
        .fold(None, |link, line| match parse_log_line(line) {
            Some(LanLogLine::Link(d)) => Some(d),
            Some(LanLogLine::Ended) => None,
            None => link,
        })
}
