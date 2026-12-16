//! Loaders: de `GameVersion` (mc + loader + versión) al id de versión instalado
//! en `versions/<id>/<id>.json`, listo para `resolve_version`.

pub mod fabric;
pub mod forge;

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
    /// Versión de antes; `None` = aún sin fijar («la más reciente», sin lanzar todavía).
    pub from: Option<String>,
    pub to: String,
    pub updated: bool,
    /// Backup hecho antes de cambiarla (solo si cambió y sin `dry_run`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupEntry>,
}

/// Loaders cuya versión sale de una lista y se puede dejar en «la más reciente».
fn con_lista(loader: LoaderKind) -> bool {
    matches!(
        loader,
        LoaderKind::Fabric | LoaderKind::Quilt | LoaderKind::Forge | LoaderKind::NeoForge
    )
}

impl Core {
    /// Versiones del loader disponibles para una versión de Minecraft (la más nueva primero).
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

    /// Instala (si hace falta) el perfil del loader y devuelve el id de versión a lanzar.
    ///
    /// Si el perfil hereda de otra Minecraft que la de la instancia (una instancia guardada
    /// antes de que el núcleo validara el juego), avisa en el log y lanza igual: así se sigue
    /// pudiendo jugar y editar.
    pub async fn prepare_loader(&self, game: &GameVersion) -> Result<String> {
        let id = self.prepare_loader_id(game).await?;
        if let Some(aviso) = self.aviso_de_herencia(game, &id).await {
            tracing::warn!("{aviso}");
        }
        Ok(id)
    }

    /// `prepare_loader` para lanzar `instance`. Si pedía «la más reciente» (sin
    /// `loader_version`, también un `instance.json` anterior a este campo), queda fijada en la
    /// que se resuelve ahora y se guarda: una estable nueva no le llega sola, sino con
    /// `update_loader`. Si no se puede guardar, se lanza igual y se avisa en el log.
    pub(crate) async fn prepare_instance_loader(&self, instance: &mut Instance) -> Result<String> {
        let antes = instance.game.clone();
        if antes.loader_version.is_none() && con_lista(antes.loader) {
            instance.game.loader_version = Some(self.latest_loader(&antes).await?);
        }
        let id = self.prepare_loader(&instance.game).await?;
        if instance.game != antes {
            let fijada = instance.game.loader_version.clone();
            // Solo si nadie cambió el juego mientras tanto.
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

    /// Última estable del loader de `game` para su versión de Minecraft.
    async fn latest_loader(&self, game: &GameVersion) -> Result<String> {
        match game.loader {
            LoaderKind::Fabric | LoaderKind::Quilt => {
                fabric::latest_stable(self, fabric::Flavor::from(game.loader), &game.mc).await
            }
            LoaderKind::Forge | LoaderKind::NeoForge => {
                forge::latest_stable(self, forge::Flavor::from(game.loader), &game.mc).await
            }
            other => Err(unsupported(other)),
        }
    }

    /// «Actualizar loader»: pasa la instancia a la última estable de su loader para su
    /// Minecraft. Como un cambio de versión, se comprueba antes que sea compatible
    /// (`validate_game`) y se hace un backup (`backup_label`, o «antes de actualizar el
    /// loader desde …»). Si ya está en ella, o en una más nueva elegida a mano, no toca nada.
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
        let to = self.latest_loader(game).await?;
        let from = game.loader_version.clone();
        let updated = match from.as_deref() {
            None => true,
            Some(v) if v == to => false,
            Some(v) => {
                // La lista va de la más nueva a la más vieja: no se baja a la estable.
                let list = self.loader_versions(game.loader, &game.mc).await?;
                let pos = |x: &str| list.iter().position(|l| l.version == x);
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
            // Antes del backup: un cambio que no se puede guardar no deja un zip.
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
                let v = to.clone();
                self.update_instance(&instance.id, |i| i.game.loader_version = Some(v))
                    .await?;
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

    /// «Cambiar versión»: otra versión de Minecraft u otro loader para la instancia. En
    /// Vanilla se suelta la versión del loader. Con `backup_label` se hace antes una copia
    /// con esa etiqueta; se comprueba primero que el cambio valga (`validate_game`), así
    /// un cambio que no se puede guardar no deja un zip. Lo usan el diálogo de la UI y
    /// `lan_setup` (Vanilla → Fabric).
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
        // Los campos de `game` que esta versión no conoce se quedan (los escribió una Shard más nueva).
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
        let instance = self
            .update_instance(&instance.id, |i| i.game = game)
            .await?;
        Ok((instance, backup))
    }

    /// Aviso si el perfil instalado `id` hereda de una Minecraft distinta a `game.mc`.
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
                    None => forge::latest_stable(self, flavor, &game.mc).await?,
                };
                if let Some(id) = forge::installed_id(self, flavor, &game.mc, &version).await? {
                    return Ok(id);
                }
                // El instalador corre con cualquier Java reciente; se prefiere la del juego.
                let major = self
                    .vanilla_version(&game.mc)
                    .await
                    .map(|v| v.java_major())
                    .unwrap_or(21)
                    .max(17);
                let java = self.ensure_java(major).await?;
                forge::install(self, flavor, &game.mc, &version, &java.path).await
            }
            // Las versiones importadas tal cual: el id está en `loader_version`.
            LoaderKind::Custom => game
                .loader_version
                .clone()
                .ok_or_else(|| Error::InvalidInput("custom version without an id".into())),
            // Horizon no usa la cadena de versiones de Java (`Core::prepare_launch`).
            other => Err(unsupported(other)),
        }
    }
}

/// Reglas de coherencia entre la versión de Minecraft y el loader que no necesitan red.
///
/// - Vanilla no tiene versión de loader.
/// - Las compilaciones de NeoForge llevan la versión de Minecraft en el número
///   (`21.1.x` es de 1.21.1; en 1.20.1, donde era un fork de Forge, son `47.x`).
/// - Una instancia Horizon nombra su build (`Core::validate_game` mira que exista).
///
/// Forge no lleva la mc en el número de versión: aquí no se puede comprobar, y
/// `Core::validate_game` lo mira contra la lista de versiones: la de la caché y, si la versión
/// no está o no hay lista, con red la pide antes de rechazar (puede ser recién publicada).
/// Sin red, o si la lista no llega, `{1.21.4, Forge, 47.1.0}` se guarda y falla al lanzar
/// (404 del artefacto `<mc>-<v>`): límite conocido.
///
/// Esto solo valida: quien cambia `mc` o `loader` (la CLI, el Picker de la UI) es quien
/// suelta la versión del loader si quiere «la más reciente». Las importaciones (`import/`)
/// guardan con `save_instance` sin pasar por aquí: infieren el loader junto con la mc.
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
                // Snapshots y pre-releases: no hay prefijo contra el que comparar, y quien
                // pide la versión a mano sabrá lo que hace (es lo que pasaba antes).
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
    /// `check_game` más lo que se sabe en disco: la build de Horizon existe y es de la
    /// misma versión de Minecraft que dice la instancia.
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
        // Forge no lleva la mc en el número: se mira la lista de la caché y, si la versión no
        // está (o no hay lista), se vuelve a pedir a la red antes de rechazar: puede ser una
        // recién publicada. Sin red, o si la petición falla, no se rechaza sin datos: solo
        // con una copia en caché sin red se compara con ella.
        if game.loader == LoaderKind::Forge
            && let Some(v) = game.loader_version.as_deref()
        {
            let cacheada = forge::cached_versions(self, forge::Flavor::Forge, &game.mc).await;
            if !cacheada.as_ref().is_some_and(|l| l.iter().any(|x| x == v))
                && let Some(list) = forge::refreshed_versions(self, forge::Flavor::Forge, &game.mc)
                    .await
                    .or_else(|| cacheada.filter(|_| self.http().is_offline()))
                && !list.iter().any(|x| x == v)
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
    /// Id de versión que dejó instalado el loader (para reinstalarlo), si se conoce.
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
