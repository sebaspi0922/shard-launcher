//! Playing with friends without a server: e4mc (`docs/jugar-con-amigos.md`, "Java con e4mc"
//! and "Leer el link de e4mc").
//!
//! e4mc is a free mod: when the world is opened to LAN it publishes it through a relay and
//! writes the domain to be shared in the log. Since 6.0, if the friend has the mod too, it
//! tries a direct connection. Here it is installed from Modrinth with the
//! content installer (which picks the build by loader and version and brings Fabric API),
//! it is disabled without deleting it and that domain is read from the log. The log text is
//! data: it is never interpreted as a command or opened as a URL.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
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
use crate::doctor::metadata::{Target, has_dependencies, is_present};
use crate::doctor::{JarMeta, ModFile, list_mods, read_jars};
use crate::download::sha1_file;
use crate::fsutil::blocking;
use crate::instance::{GameVersion, Instance, LoaderKind};
use crate::logs::{LogSource, strip_ansi};
use crate::{Core, Error, Result};

mod join;
#[cfg(test)]
mod tests;

pub use join::{Invite, InviteError, JoinInstance, JoinPlan};

/// Id de e4mc en Modrinth (slug `e4mc`).
pub const E4MC_PROJECT: &str = "qANg5Jrr";

/// Ids of the mod, as its jar declares them: since 6.0 and before.
const E4MC_MODS: [&str; 2] = ["e4mc", "e4mc_minecraft"];

/// Default label of the backup made before switching from Vanilla to Fabric. It shows in the
/// UI's backup list, like the one from `update_loader`.
const BACKUP_LABEL: &str = "antes de cambiar a Fabric para jugar con amigos";

/// How long [`Content::lan_status`] waits for Modrinth before leaving something unknown: whether
/// e4mc fits, and then whether its dependencies do.
const COMPATIBLE_TIMEOUT: Duration = Duration::from_secs(5);

/// State of e4mc in an instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanStatus {
    pub instance_id: String,
    /// e4mc is in `mods/`, active or `.disabled`.
    pub installed: bool,
    /// And active, with a loader that loads it and not known to be for another Minecraft
    /// version, nor to lack a dependency (Fabric API): when the world is opened to LAN, it
    /// publishes it. Of one that did not come from Modrinth, its jar tells. On Vanilla, or with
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
        l if !loader_names(l, &game.mc).is_empty() => Ok(l),
        l => Err(unsupported(l, &game.mc, None)),
    }
}

/// The instance loads Modrinth mods: on Vanilla (or LabyMod, Horizon…) an e4mc that is in
/// `mods/` is not loaded.
fn loads_e4mc(game: &GameVersion) -> bool {
    lan_loader(game).is_ok_and(|l| l == game.loader)
}

/// An e4mc installed from Modrinth: its build is known.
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

/// The game that the mods are for, whatever the loader version.
fn lan_target(mc: &str, loader: LoaderKind) -> Target<'_> {
    Target {
        mc,
        loader,
        loader_version: None,
    }
}

/// What the required dependencies of an e4mc build (Fabric API) lack in `mods/`.
#[derive(Default)]
struct Dependencies {
    /// Files whose version is not for this loader and Minecraft (the instance changed version).
    stale: Vec<InstalledContent>,
    /// Files that fit but are turned off.
    off: Vec<InstalledContent>,
    /// Modrinth projects to install: those of `stale` and, with e4mc in `mods/`, the missing ones.
    install: Vec<String>,
}

impl Dependencies {
    fn is_empty(&self) -> bool {
        self.stale.is_empty() && self.off.is_empty() && self.install.is_empty()
    }
}

impl Content {
    /// Whether e4mc is installed, active and, if Modrinth can say it, for the instance's loader
    /// and Minecraft version (`compatible`). It changes nothing: [`Content::lan_setup`] installs
    /// the build that fits. Without network it does not fail: it answers with what is on disk.
    pub async fn lan_status(&self, instance: &str) -> Result<LanStatus> {
        let inst = self.core.find_instance(instance).await?;
        self.lan_status_of(&inst).await
    }

    /// Every e4mc in `mods/`, active or not. Disk only. One that did not come from Modrinth is
    /// known by the id in its jar: the game loads it just the same.
    pub(crate) async fn lan_files(&self, instance_id: &str) -> Result<Vec<InstalledContent>> {
        let mut files = self.list_disk(instance_id).await?;
        files.retain(|c| {
            c.kind == ContentKind::Mod && (is_e4mc(c) || c.source != Source::Modrinth.as_str())
        });
        let jars = files
            .iter()
            .filter(|c| !is_e4mc(c))
            .map(|c| ModFile {
                file_name: if c.enabled {
                    c.file.clone()
                } else {
                    format!("{}.disabled", c.file)
                },
                enabled: c.enabled,
            })
            .collect();
        let dir = self.core.instance_game_dir(instance_id)?.join("mods");
        let mut jars = read_jars(&dir, jars).await?.into_iter();
        files.retain(|c| {
            is_e4mc(c)
                || matches!(jars.next(), Some(JarMeta::Mods { mods, .. })
                    if mods.iter().any(|m| E4MC_MODS.contains(&m.id.as_str())))
        });
        Ok(files)
    }

    async fn lan_status_of(&self, inst: &Instance) -> Result<LanStatus> {
        let files = self.lan_files(&inst.id).await?;
        // Modrinth's first: another one next to it, for another loader, does not matter.
        let shown = files
            .iter()
            .find(|c| c.enabled && is_e4mc(c))
            .or_else(|| files.iter().find(|c| c.enabled))
            .or(files.first());
        let active = shown.filter(|c| c.enabled && loads_e4mc(&inst.game));
        let build = match active {
            Some(c) => self.lan_build(&inst.game, c).await,
            None => None,
        };
        let works = match (&build, active) {
            (Some((true, build)), Some(c)) => self.lan_starts(inst, build, c).await,
            (Some((false, _)), _) => false,
            (None, Some(c)) if !is_e4mc(c) => self.loads_by_hand(inst, c).await?,
            _ => active.is_some(),
        };
        Ok(LanStatus {
            instance_id: inst.id.clone(),
            installed: shown.is_some(),
            enabled: works,
            compatible: build.map(|(fits, _)| fits),
            file: shown.map(|c| c.file.clone()),
            version: shown.and_then(|c| c.version_number.clone()),
        })
    }

    /// Whether an active e4mc that did not come from Modrinth works here, by what its jar says: it
    /// is for this loader and Minecraft version, and it has the mods that it asks for.
    async fn loads_by_hand(&self, inst: &Instance, e4mc: &InstalledContent) -> Result<bool> {
        let GameVersion { mc, loader, .. } = &inst.game;
        let jars = self.read_mods(&inst.id).await?;
        let target = lan_target(mc, *loader);
        let loads = E4MC_MODS.iter().any(|id| is_present(&jars, &target, id));
        Ok(loads && has_dependencies(&jars, &target, &e4mc.file))
    }

    /// The installed build and whether it is for the instance's loader and Minecraft version.
    ///
    /// What counts is what its author lists on Modrinth, not the range inside the jar: that one
    /// is open (`>=26.1-`), so the loader accepts it on 26.4, where the game crashes. `false`
    /// needs both answers: the builds for this instance, the same list [`Content::lan_setup`]
    /// chooses from, do not have it, and its own entry does not list the instance either.
    /// Without one of them (no network, removed from Modrinth) it is `None`.
    async fn lan_build(
        &self,
        game: &GameVersion,
        c: &InstalledContent,
    ) -> Option<(bool, ContentVersion)> {
        let id = c.version_id.as_deref()?;
        let mc = Some(game.mc.as_str());
        let ask = async {
            let builds = self
                .versions(Source::Modrinth, E4MC_PROJECT, mc, Some(game.loader))
                .await?;
            if let Some(build) = builds.into_iter().find(|b| b.id == id) {
                return Ok((true, build));
            }
            let build = self.version(Source::Modrinth, E4MC_PROJECT, id).await?;
            let loaders: Vec<String> = loader_names(game.loader, &game.mc)
                .into_iter()
                .map(str::to_owned)
                .collect();
            Ok::<_, Error>((is_compatible(&build, mc, &loaders), build))
        };
        match tokio::time::timeout(COMPATIBLE_TIMEOUT, ask).await {
            Ok(Ok(found)) => Some(found),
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

    /// Whether the active e4mc has its required dependencies: active and for the instance's
    /// loader and Minecraft version, as [`Content::lan_setup`] would leave them. If it is not
    /// known (no network), it is `true`.
    async fn lan_starts(
        &self,
        inst: &Instance,
        build: &ContentVersion,
        e4mc: &InstalledContent,
    ) -> bool {
        let GameVersion { mc, loader, .. } = &inst.game;
        let ask = self.dependencies(&inst.id, Some(build), Some(e4mc), *loader, mc);
        match tokio::time::timeout(COMPATIBLE_TIMEOUT, ask).await {
            Ok(Ok(deps)) => deps.is_empty(),
            Ok(Err(Error::LanUnsupported { .. })) => false,
            Ok(Err(e)) => {
                tracing::debug!(error = %e, "could not check the dependencies of e4mc");
                true
            }
            Err(_) => {
                tracing::debug!("Modrinth took too long to give the dependencies of e4mc");
                true
            }
        }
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
    /// - A required dependency that is not in `mods/` or is disabled: installs or enables it too.
    /// - An active e4mc that did not come from Modrinth: disables it, so that the game does not
    ///   get two. It is not deleted.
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
        let (known, others): (Vec<_>, Vec<_>) = self
            .lan_files(&inst.id)
            .await?
            .into_iter()
            .partition(is_e4mc);
        let (good, stale): (Vec<_>, Vec<_>) = known.into_iter().partition(|c| fits(c));
        let good = good.iter().find(|c| c.enabled).or(good.first()).cloned();
        let build = good
            .as_ref()
            .and_then(|c| c.version_id.as_deref())
            .and_then(|v| builds.iter().find(|b| b.id == v))
            .cloned()
            .or_else(|| pick_best(builds.clone()));
        let deps = self
            .dependencies(&inst.id, build.as_ref(), good.as_ref(), loader, mc)
            .await?;
        let switch = loader != inst.game.loader;
        if !switch
            && stale.is_empty()
            && deps.is_empty()
            && !others.iter().any(|c| c.enabled)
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
            .chain(&deps.stale)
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
            if !switch && stale.is_empty() && deps.stale.is_empty() {
                out.install = self
                    .lan_install(&inst.id, good.as_ref(), &deps, true)
                    .await?;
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
            .lan_finish(&inst.id, &stale, &deps, good.as_ref(), loader, mc)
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
    /// active, or installs it. Any other e4mc is disabled.
    async fn lan_finish(
        &self,
        instance_id: &str,
        stale: &[InstalledContent],
        deps: &Dependencies,
        good: Option<&InstalledContent>,
        loader: LoaderKind,
        mc: &str,
    ) -> Result<Option<InstallOutcome>> {
        for c in self.lan_files(instance_id).await? {
            if c.enabled && !is_e4mc(&c) {
                self.clear_off_copy(instance_id, &c).await?;
            }
        }
        for c in stale.iter().chain(&deps.stale) {
            self.remove(instance_id, &format!("mod/{}", c.file)).await?;
        }
        if let Some(c) = good.filter(|c| !c.enabled) {
            self.set_enabled(instance_id, &format!("mod/{}", c.file), true)
                .await?;
        }
        let install = self.lan_install(instance_id, good, deps, false).await?;
        // The installer takes a file that was already there as it is, also if it is disabled.
        let installed: Vec<_> = install.iter().flat_map(|i| &i.installed).collect();
        let present = installed.iter().filter(|i| i.already_present);
        let present = present.map(|i| (&i.file, i.dependency));
        // The jar of a new e4mc says what it asks for: if the active mods bring it, what is off
        // stays off.
        let new = installed.iter().find(|i| i.project_id == E4MC_PROJECT);
        let brought = match new {
            Some(e4mc) => {
                self.has_what_it_asks_for(instance_id, &e4mc.file, loader, mc)
                    .await?
            }
            None => false,
        };
        let off = deps.off.iter().map(|c| (&c.file, true));
        for (file, dependency) in off.chain(present) {
            if dependency && brought {
                continue;
            }
            self.set_enabled(instance_id, &format!("mod/{file}"), true)
                .await?;
        }
        for c in self.lan_files(instance_id).await? {
            if c.enabled && !is_e4mc(&c) {
                self.set_enabled(instance_id, &format!("mod/{}", c.file), false)
                    .await?;
            }
        }
        Ok(install)
    }

    /// What the installer has to bring, if anything: e4mc with its dependencies or, with e4mc
    /// already there, the dependencies by themselves.
    async fn lan_install(
        &self,
        instance_id: &str,
        good: Option<&InstalledContent>,
        deps: &Dependencies,
        dry_run: bool,
    ) -> Result<Option<InstallOutcome>> {
        let projects: Vec<&str> = match good {
            None => vec![E4MC_PROJECT],
            Some(_) => deps.install.iter().map(String::as_str).collect(),
        };
        if projects.is_empty() {
            return Ok(None);
        }
        self.install_many(
            instance_id,
            Source::Modrinth,
            &projects,
            None,
            None,
            dry_run,
        )
        .await
        .map(Some)
    }

    /// What `build`'s required dependencies lack in `mods/`; `e4mc` is its file, if it is there.
    /// Only files with a known Modrinth version are judged. One added by hand is left alone, and
    /// it is enough if it is what the e4mc jar asks for. Without a version to install,
    /// `lan_unsupported`.
    async fn dependencies(
        &self,
        instance_id: &str,
        build: Option<&ContentVersion>,
        e4mc: Option<&InstalledContent>,
        loader: LoaderKind,
        mc: &str,
    ) -> Result<Dependencies> {
        let mut out = Dependencies::default();
        let Some(build) = build else {
            return Ok(out);
        };
        let installed = self.list_disk(instance_id).await?;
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
            match e4mc {
                Some(e4mc) if !files.iter().any(|c| c.enabled) => {
                    if self
                        .has_what_it_asks_for(instance_id, &e4mc.file, loader, mc)
                        .await?
                    {
                        continue;
                    }
                }
                // The installer brings it with e4mc.
                None if files.is_empty() => continue,
                _ => {}
            }
            let fit = self
                .versions(Source::Modrinth, project, Some(mc), Some(loader))
                .await?;
            if fit.is_empty() {
                return Err(unsupported(loader, mc, Some(project)));
            }
            let (good, mut stale): (Vec<_>, Vec<_>) = files.into_iter().cloned().partition(|c| {
                fit.iter()
                    .any(|v| Some(v.id.as_str()) == c.version_id.as_deref())
            });
            // An old one that is turned off is only in the way of installing the right one.
            if !good.is_empty() {
                stale.retain(|c| c.enabled);
            }
            out.stale.extend(stale);
            if good.iter().any(|c| c.enabled) {
                continue;
            }
            match good.into_iter().next() {
                Some(off) => out.off.push(off),
                None => out.install.push(project.clone()),
            }
        }
        Ok(out)
    }

    /// Whether the active mods already bring all that the jar of `e4mc` (its file) asks for,
    /// wherever they came from. `false` if its jar cannot be read.
    async fn has_what_it_asks_for(
        &self,
        instance_id: &str,
        e4mc: &str,
        loader: LoaderKind,
        mc: &str,
    ) -> Result<bool> {
        let jars = self.read_mods(instance_id).await?;
        Ok(has_dependencies(&jars, &lan_target(mc, loader), e4mc))
    }

    /// What the jars in `mods/` say, active or not.
    async fn read_mods(&self, instance_id: &str) -> Result<Vec<JarMeta>> {
        let dir = self.core.instance_game_dir(instance_id)?.join("mods");
        read_jars(&dir, list_mods(&dir).await?).await
    }

    /// An active e4mc cannot be disabled if its `.disabled` is already there: that copy is deleted
    /// if it is the same file. If it is another one, an error.
    async fn clear_off_copy(&self, instance_id: &str, c: &InstalledContent) -> Result<()> {
        let dir = self.core.instance_game_dir(instance_id)?.join("mods");
        let (on, off) = (dir.join(&c.file), dir.join(format!("{}.disabled", c.file)));
        if off.symlink_metadata().is_err() {
            return Ok(());
        }
        if sha1_file(&on).await? != sha1_file(&off).await? {
            return Err(Error::InvalidInput(format!(
                "cannot disable {}: {} already exists and is a different file",
                c.file,
                off.display()
            )));
        }
        let removed = tokio::fs::remove_file(&off).await;
        removed.map_err(|e| Error::io(&off, e))
    }

    /// "Quitar e4mc" (remove e4mc): disables it (`.disabled`) without deleting it, wherever it
    /// came from. Without e4mc it does nothing.
    pub async fn lan_off(&self, instance: &str) -> Result<LanStatus> {
        let inst = self.core.find_instance(instance).await?;
        for c in self.lan_files(&inst.id).await? {
            if c.enabled {
                self.clear_off_copy(&inst.id, &c).await?;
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
        let inst = self.find_instance(instance).await?;
        if !self.is_instance_running(&inst.id).await {
            return Ok(None);
        }
        let log = self.read_log(&inst.id, LogSource::Latest, 0).await?;
        // The game starts its own log again at midnight: if that is the one read, the domain may
        // be only in Shard's copy, which stopped before.
        let copy = self.instance_dir(&inst.id)?.join("logs/latest.log");
        let before = match &log.path {
            Some(own) if *own != copy => blocking(move || link_in_file(None, &copy))
                .await
                .unwrap_or_default(),
            _ => None,
        };
        match log.path {
            // e4mc writes the domain once: it can be before the part that `read_log` reads.
            Some(path) if log.truncated => blocking(move || link_in_file(before, &path)).await,
            _ => Ok(log
                .lines
                .iter()
                .map(String::as_str)
                .fold(before, link_after)),
        }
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

/// The link after `line`, if `link` was the one before it.
fn link_after(link: Option<String>, line: &str) -> Option<String> {
    match parse_log_line(line) {
        Some(LanLogLine::Link(d)) => Some(d),
        Some(LanLogLine::Ended) => None,
        None => link,
    }
}

/// The current link after these lines, in order: the last domain, unless publishing stopped
/// afterwards.
pub fn link_in<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<String> {
    lines.into_iter().fold(None, link_after)
}

/// The same for a whole log of any size, from the link that there was before it: it is never in
/// memory at once.
fn link_in_file(mut link: Option<String>, path: &Path) -> Result<Option<String>> {
    let error = |e| Error::io(path, e);
    for line in BufReader::new(File::open(path).map_err(error)?).split(b'\n') {
        link = link_after(link, &String::from_utf8_lossy(&line.map_err(error)?));
    }
    Ok(link)
}
