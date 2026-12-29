//! Loaders: from `GameVersion` (mc + loader + version) to the installed version id
//! in `versions/<id>/<id>.json`, ready for `resolve_version`.

pub mod fabric;
pub mod forge;
mod forge_client;

#[cfg(test)]
mod tests;

use serde::Serialize;

use crate::backup::{BackupEntry, BackupRequest};
use crate::instance::{GameVersion, Instance, LoaderKind};
use crate::launcher::Core;
use crate::{Error, Result};

#[derive(Debug, Clone, Serialize)]
pub struct LoaderVersion {
    pub version: String,
    pub stable: bool,
}

/// Resultado de `Core::update_loader` (`shard instance update-loader`).
#[derive(Debug, Clone, Serialize)]
pub struct LoaderUpdate {
    pub instance_id: String,
    pub dry_run: bool,
    /// Version from before; `None` = not yet fixed ("the latest", not launched yet).
    pub from: Option<String>,
    pub to: String,
    pub updated: bool,
    /// Backup made before changing it (only if it changed and without `dry_run`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupEntry>,
}

/// Loaders whose version comes from a list and can be left at "the latest".
fn con_lista(loader: LoaderKind) -> bool {
    matches!(
        loader,
        LoaderKind::Fabric | LoaderKind::Quilt | LoaderKind::Forge | LoaderKind::NeoForge
    )
}

impl Core {
    /// Loader versions available for a Minecraft version (newest first).
    pub async fn loader_versions(
        &self,
        loader: LoaderKind,
        mc: &str,
    ) -> Result<Vec<LoaderVersion>> {
        match loader {
            LoaderKind::Fabric | LoaderKind::Quilt => {
                fabric::versions(self, fabric::Flavor::from(loader), mc).await
            }
            LoaderKind::Forge | LoaderKind::NeoForge => {
                forge::versions(self, forge::Flavor::from(loader), mc).await
            }
            LoaderKind::Vanilla => Ok(Vec::new()),
            other => Err(unsupported(other)),
        }
    }

    /// Installs (if needed) the loader profile and returns the version id to launch.
    ///
    /// If the profile inherits from a different Minecraft than the instance's (an
    /// instance saved before the core validated the game), it warns in the log and
    /// launches anyway: this way it can still be played and edited.
    pub async fn prepare_loader(&self, game: &GameVersion) -> Result<String> {
        let id = self.prepare_loader_id(game).await?;
        if let Some(aviso) = self.aviso_de_herencia(game, &id).await {
            tracing::warn!("{aviso}");
        }
        Ok(id)
    }

    /// `prepare_loader` to launch `instance`. If it asked for "the latest" (without
    /// `loader_version`, also an `instance.json` from before this field), it is pinned to
    /// the one resolved now and saved: a new stable does not reach it by itself, only
    /// through `update_loader`. If it cannot be saved, it launches anyway and warns in
    /// the log. Without the promotions of Forge, it is the newest one: not pinning it would
    /// change the build by itself once they arrive, and wait for them on each launch.
    pub(crate) async fn prepare_instance_loader(&self, instance: &mut Instance) -> Result<String> {
        let antes = instance.game.clone();
        if antes.loader_version.is_none() && con_lista(antes.loader) {
            let (version, unknown) = self.latest_loader(&antes).await?;
            if let Some(e) = unknown {
                tracing::warn!(instance = %instance.id, error = %e, "no Forge promotions; using the newest");
            }
            instance.game.loader_version = Some(version);
        }
        let id = self.prepare_loader(&instance.game).await?;
        if instance.game != antes {
            let fijada = instance.game.loader_version.clone();
            // Only if nobody changed the game in the meantime.
            let r = self
                .update_instance(&instance.id, |i| {
                    if i.game == antes {
                        i.game.loader_version = fijada;
                    }
                })
                .await;
            if let Err(e) = r {
                tracing::warn!(instance = %instance.id, error = %e, "could not pin the loader version");
            }
        }
        Ok(id)
    }

    /// Latest stable of the loader of `game` for its Minecraft version. With an error next to it,
    /// it is only a guess (see `forge::latest_stable`).
    pub(crate) async fn latest_loader(
        &self,
        game: &GameVersion,
    ) -> Result<(String, Option<Error>)> {
        match game.loader {
            LoaderKind::Fabric | LoaderKind::Quilt => {
                let flavor = fabric::Flavor::from(game.loader);
                Ok((fabric::latest_stable(self, flavor, &game.mc).await?, None))
            }
            LoaderKind::Forge | LoaderKind::NeoForge => {
                forge::latest_stable(self, forge::Flavor::from(game.loader), &game.mc).await
            }
            other => Err(unsupported(other)),
        }
    }

    /// «Actualizar loader» (Update loader): moves the instance to the latest stable of
    /// its loader for its Minecraft. Like a version change, it first checks that it is
    /// compatible (`validate_game`) and makes a backup (`backup_label`, or «antes de
    /// actualizar el loader desde …»). If it is already on it, or on a newer one chosen
    /// by hand, it touches nothing.
    pub async fn update_loader(
        &self,
        instance_id: &str,
        dry_run: bool,
        backup_label: Option<String>,
    ) -> Result<LoaderUpdate> {
        let instance = self.get_instance(instance_id).await?;
        let game = &instance.game;
        if !con_lista(game.loader) {
            return Err(Error::InvalidInput(match game.loader {
                LoaderKind::Horizon => format!(
                    "{} is a Horizon instance: use `shard horizon update`",
                    instance.id
                ),
                LoaderKind::Bedrock => format!(
                    "{} is a Bedrock instance: its engine manages the version",
                    instance.id
                ),
                other => format!(
                    "{} has no loader to update ({})",
                    instance.id,
                    other.as_str()
                ),
            }));
        }
        let (to, unknown) = self.latest_loader(game).await?;
        if let Some(e) = unknown {
            return Err(e);
        }
        let from = game.loader_version.clone();
        let updated = match from.as_deref() {
            None => true,
            Some(v) if v == to => false,
            Some(v) => {
                // The list goes from newest to oldest: it does not go down to the stable.
                let list = self.loader_versions(game.loader, &game.mc).await?;
                let pos = |x: &str| {
                    let exact = list.iter().position(|l| l.version == x);
                    // A pack can leave the branch out of an old Forge.
                    exact.or_else(|| list.iter().position(|l| forge::same_build(&l.version, x)))
                };
                match (pos(v), pos(&to)) {
                    (Some(actual), Some(nueva)) => nueva < actual,
                    _ => true,
                }
            }
        };
        let mut backup = None;
        if updated {
            let nuevo = GameVersion {
                loader_version: Some(to.clone()),
                ..game.clone()
            };
            // Before the backup: a change that cannot be saved does not leave a zip.
            self.validate_game(&nuevo).await?;
            if !dry_run {
                let label = backup_label.unwrap_or_else(|| {
                    format!(
                        "antes de actualizar el loader desde {}",
                        from.as_deref().unwrap_or("la más reciente")
                    )
                });
                let request = BackupRequest {
                    label: Some(label),
                    pinned: false,
                    automatic: false,
                };
                backup = Some(self.create_backup(&instance.id, request).await?);
                // The backup can take minutes: only if nobody changed the game in the meantime.
                let mut same = false;
                self.update_instance(&instance.id, |i| {
                    same = i.game == *game;
                    if same {
                        i.game = nuevo;
                    }
                })
                .await?;
                if !same {
                    return Err(Error::InvalidInput(
                        "the instance changed version or loader meanwhile: its loader was not updated"
                            .into(),
                    ));
                }
            }
        }
        Ok(LoaderUpdate {
            instance_id: instance.id,
            dry_run,
            from,
            to,
            updated,
            backup,
        })
    }

    /// «Cambiar versión» (Change version): another Minecraft version or another loader
    /// for the instance. On Vanilla the loader version is dropped. With `backup_label` a
    /// copy with that label is made first; it first checks that the change is valid
    /// (`validate_game`), so a change that cannot be saved does not leave a zip. A Java of
    /// Shard is dropped if the new Minecraft asks for an older one: Doctor gave it for a mod
    /// of the other version, and an old Forge does not start with it. It is used by the UI
    /// dialog and `lan_setup` (Vanilla → Fabric).
    pub async fn change_instance_version(
        &self,
        instance_id: &str,
        mut game: GameVersion,
        backup_label: Option<String>,
    ) -> Result<(Instance, Option<BackupEntry>)> {
        if game.mc.trim().is_empty() {
            return Err(Error::InvalidInput(
                "the Minecraft version is missing".into(),
            ));
        }
        if game.loader == LoaderKind::Vanilla {
            game.loader_version = None;
        }
        let instance = self.get_instance(instance_id).await?;
        // The fields of `game` that this version does not know stay (a newer Shard wrote them).
        game.extra = instance.game.extra.clone();
        if instance.game != game {
            self.validate_game(&game).await?;
        }
        let backup = match backup_label {
            Some(label) => {
                let request = BackupRequest {
                    label: Some(label),
                    pinned: false,
                    automatic: false,
                };
                Some(self.create_backup(&instance.id, request).await?)
            }
            None => None,
        };
        let older_java = self.asks_for_an_older_java(&instance, &game.mc).await;
        let instance = self
            .update_instance(&instance.id, |i| {
                i.game = game;
                if older_java && i.java.path == instance.java.path {
                    i.java.path = None;
                }
            })
            .await?;
        Ok((instance, backup))
    }

    /// Whether the instance has a Java of Shard and Minecraft `mc` asks for an older one than its
    /// current version. If one of the two is not known, it keeps its Java.
    async fn asks_for_an_older_java(&self, instance: &Instance, mc: &str) -> bool {
        let Some(java) = &instance.java.path else {
            return false;
        };
        if instance.game.mc == mc || self.own_java_major(java).await.is_none() {
            return false;
        }
        match (
            self.vanilla_version(&instance.game.mc).await,
            self.vanilla_version(mc).await,
        ) {
            (Ok(from), Ok(to)) => to.java_major() < from.java_major(),
            _ => false,
        }
    }

    /// Warning if the installed profile `id` inherits from a Minecraft different from `game.mc`.
    pub(crate) async fn aviso_de_herencia(&self, game: &GameVersion, id: &str) -> Option<String> {
        if matches!(game.loader, LoaderKind::Vanilla | LoaderKind::Custom) {
            return None;
        }
        let base = self.installed_version_json(id).await.ok()??.inherits_from?;
        (base != game.mc).then(|| {
            format!(
                "the instance says Minecraft {} but loader profile {id} is for {base}: \
                 {base} will be launched; change the Minecraft or loader version to fix it",
                game.mc
            )
        })
    }

    async fn prepare_loader_id(&self, game: &GameVersion) -> Result<String> {
        match game.loader {
            LoaderKind::Vanilla => Ok(game.mc.clone()),
            LoaderKind::Fabric | LoaderKind::Quilt => {
                let flavor = fabric::Flavor::from(game.loader);
                let version = match &game.loader_version {
                    Some(v) => v.clone(),
                    None => fabric::latest_stable(self, flavor, &game.mc).await?,
                };
                fabric::install_profile(self, flavor, &game.mc, &version).await
            }
            LoaderKind::Forge | LoaderKind::NeoForge => {
                let flavor = forge::Flavor::from(game.loader);
                let version = match &game.loader_version {
                    Some(v) => v.clone(),
                    None => forge::latest_stable(self, flavor, &game.mc).await?.0,
                };
                if let Some(id) = forge::installed_id(self, flavor, &game.mc, &version).await? {
                    return Ok(id);
                }
                // The installer runs with any recent Java; the game's one is preferred.
                let major = self
                    .vanilla_version(&game.mc)
                    .await
                    .map(|v| v.java_major())
                    .unwrap_or(21)
                    .max(17);
                let java = self.ensure_java(major).await?;
                forge::install(self, flavor, &game.mc, &version, &java.path).await
            }
            // Versions imported as they are: the id is in `loader_version`.
            LoaderKind::Custom => game
                .loader_version
                .clone()
                .ok_or_else(|| Error::InvalidInput("custom version without an id".into())),
            // Horizon no usa la cadena de versiones de Java (`Core::prepare_launch`).
            other => Err(unsupported(other)),
        }
    }
}

/// Consistency rules between the Minecraft version and the loader that need no network.
///
/// - Vanilla has no loader version.
/// - NeoForge builds carry the Minecraft version in the number
///   (`21.1.x` is for 1.21.1; in 1.20.1, where it was a Forge fork, they are `47.x`).
/// - A Horizon instance names its build (`Core::validate_game` checks that it exists).
///
/// Forge does not carry the mc in the version number: it cannot be checked here, and
/// `Core::validate_game` checks it against the list of versions: the cached one and,
/// if the version is not there or there is no list, with a network it requests it
/// before rejecting (it may be newly published). Without a network, or if the list
/// does not arrive, `{1.21.4, Forge, 47.1.0}` is saved and fails when launching
/// (404 of the `<mc>-<v>` artifact): a known limit.
///
/// This only validates: whoever changes `mc` or `loader` (the CLI, the UI Picker) is
/// the one who drops the loader version if they want "the latest". Imports
/// (`import/`) save with `save_instance` without going through here: they infer the
/// loader together with the mc.
pub fn check_game(game: &GameVersion) -> Result<()> {
    let bad = |msg: String| Err(Error::InvalidInput(msg));
    match (game.loader, game.loader_version.as_deref()) {
        (LoaderKind::Vanilla, Some(v)) => bad(format!(
            "a vanilla instance has no loader version ('{v}' was requested)"
        )),
        (LoaderKind::NeoForge, Some(v)) => {
            // En 1.20.1 NeoForge era un fork de Forge: sus compilaciones son `47.x`.
            let prefix = if game.mc == "1.20.1" {
                Some("47.".to_owned())
            } else {
                forge::neoforge_prefix(&game.mc)
            };
            match prefix {
                Some(prefix) if v.starts_with(&prefix) => Ok(()),
                Some(prefix) => bad(format!(
                    "NeoForge {v} is not for Minecraft {}: its versions start with '{prefix}'",
                    game.mc
                )),
                // Snapshots and pre-releases: there is no prefix to compare against, and whoever
                // requests the version by hand will know what they are doing (this is what
                // happened before).
                None => Ok(()),
            }
        }
        (LoaderKind::Horizon, None) => {
            bad("a Horizon instance needs the build: use `shard horizon create`".into())
        }
        (LoaderKind::Bedrock, _) => crate::bedrock::check_game(game),
        _ => Ok(()),
    }
}

impl Core {
    /// `check_game` plus what is known on disk: the Horizon build exists and is for the
    /// same Minecraft version that the instance says.
    pub(crate) async fn validate_game(&self, game: &GameVersion) -> Result<()> {
        check_game(game)?;
        if game.loader == LoaderKind::Horizon
            && let Some(tag) = game.loader_version.as_deref()
        {
            let build = self.horizon_build(tag).await?;
            if build.info.minecraft != game.mc {
                return Err(Error::InvalidInput(format!(
                    "Horizon build {tag} is for Minecraft {}, not {}: the version comes \
                     from the build (`shard horizon update`)",
                    build.info.minecraft, game.mc
                )));
            }
        }
        // Forge does not carry the mc in the number: the cached list is checked and, if
        // the version is not there (or there is no list), it is requested again from the
        // network before rejecting: it may be newly published. Without a network, or if the
        // request fails, it is not rejected without data: only with a cached copy and no
        // network is it compared against it.
        if game.loader == LoaderKind::Forge
            && let Some(v) = game.loader_version.as_deref()
        {
            let cacheada = forge::cached_versions(self, forge::Flavor::Forge, &game.mc).await;
            if !cacheada
                .as_ref()
                .is_some_and(|l| l.iter().any(|x| forge::same_build(x, v)))
                && let Some(list) = forge::refreshed_versions(self, forge::Flavor::Forge, &game.mc)
                    .await
                    .or_else(|| cacheada.filter(|_| self.http().is_offline()))
                && !list.iter().any(|x| forge::same_build(x, v))
            {
                return Err(Error::InvalidInput(format!(
                    "Forge {v} is not for Minecraft {}: it is not among its known versions",
                    game.mc
                )));
            }
        }
        Ok(())
    }
}

impl Core {
    /// Version id that the loader left installed (to reinstall it), if known.
    pub async fn installed_loader_id(&self, game: &GameVersion) -> Option<String> {
        let version = game.loader_version.as_deref()?;
        match game.loader {
            LoaderKind::Fabric | LoaderKind::Quilt => {
                Some(fabric::Flavor::from(game.loader).version_id(&game.mc, version))
            }
            LoaderKind::Forge | LoaderKind::NeoForge => {
                forge::installed_id(self, forge::Flavor::from(game.loader), &game.mc, version)
                    .await
                    .ok()
                    .flatten()
            }
            _ => None,
        }
    }
}

fn unsupported(loader: LoaderKind) -> Error {
    Error::InvalidInput(format!("loader {} is not supported yet", loader.as_str()))
}
