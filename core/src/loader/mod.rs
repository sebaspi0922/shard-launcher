//! Loaders: de `GameVersion` (mc + loader + versión) al id de versión instalado
//! en `versions/<id>/<id>.json`, listo para `resolve_version`.

pub mod fabric;
pub mod forge;

#[cfg(test)]
mod tests;

use serde::Serialize;

use crate::instance::{GameVersion, LoaderKind};
use crate::launcher::Core;
use crate::{Error, Result};

#[derive(Debug, Clone, Serialize)]
pub struct LoaderVersion {
    pub version: String,
    pub stable: bool,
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

    /// Aviso si el perfil instalado `id` hereda de una Minecraft distinta a `game.mc`.
    pub(crate) async fn aviso_de_herencia(&self, game: &GameVersion, id: &str) -> Option<String> {
        if matches!(game.loader, LoaderKind::Vanilla | LoaderKind::Custom) {
            return None;
        }
        let base = self.installed_version_json(id).await.ok()??.inherits_from?;
        (base != game.mc).then(|| {
            format!(
                "la instancia dice Minecraft {} pero el perfil {id} del loader es de {base}: \
                 se lanza {base}; cambia la versión de Minecraft o del loader para corregirla",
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
                .ok_or_else(|| Error::InvalidInput("versión custom sin id".into())),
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
            "una instancia vanilla no tiene versión de loader (se pidió «{v}»)"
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
                    "NeoForge {v} no es de Minecraft {}: sus versiones empiezan por «{prefix}»",
                    game.mc
                )),
                // Snapshots y pre-releases: no hay prefijo contra el que comparar, y quien
                // pide la versión a mano sabrá lo que hace (es lo que pasaba antes).
                None => Ok(()),
            }
        }
        (LoaderKind::Horizon, None) => {
            bad("una instancia Horizon necesita la build: usa `shard horizon create`".into())
        }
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
                    "la build de Horizon {tag} es de Minecraft {}, no de {}: la versión sale \
                     de la build (`shard horizon update`)",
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
                    "Forge {v} no es de Minecraft {}: no está entre sus versiones conocidas",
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
    Error::InvalidInput(format!(
        "el loader {} aún no está soportado",
        loader.as_str()
    ))
}
