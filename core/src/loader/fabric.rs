//! Fabric y Quilt: el servidor de metadatos da un perfil JSON con `inheritsFrom`.

use std::time::Duration;

use serde::Deserialize;

use super::LoaderVersion;
use crate::instance::LoaderKind;
use crate::launcher::Core;
use crate::net::check_status;
use crate::{Error, Result};

const LIST_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Fabric,
    Quilt,
}

impl From<LoaderKind> for Flavor {
    fn from(kind: LoaderKind) -> Self {
        match kind {
            LoaderKind::Quilt => Flavor::Quilt,
            _ => Flavor::Fabric,
        }
    }
}

#[cfg(test)]
thread_local! {
    static BASE_DE_PRUEBA: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// Para los tests: el servidor de metadatos de este hilo pasa a ser `url` (uno local).
#[cfg(test)]
pub(super) fn base_de_prueba(url: &str) {
    BASE_DE_PRUEBA.with(|m| m.set(Some(Box::leak(url.to_owned().into_boxed_str()))));
}

impl Flavor {
    fn base(self) -> &'static str {
        #[cfg(test)]
        if let Some(url) = BASE_DE_PRUEBA.with(std::cell::Cell::get) {
            return url;
        }
        match self {
            Flavor::Fabric => "https://meta.fabricmc.net/v2",
            Flavor::Quilt => "https://meta.quiltmc.org/v3",
        }
    }

    /// Id de versión que generan sus perfiles.
    pub fn version_id(self, mc: &str, loader: &str) -> String {
        match self {
            Flavor::Fabric => format!("fabric-loader-{loader}-{mc}"),
            Flavor::Quilt => format!("quilt-loader-{loader}-{mc}"),
        }
    }
}

#[derive(Deserialize)]
struct Entry {
    loader: EntryLoader,
}

#[derive(Deserialize)]
struct EntryLoader {
    version: String,
    /// Fabric lo indica solo en la última estable; Quilt nunca.
    #[serde(default)]
    stable: Option<bool>,
}

pub async fn versions(core: &Core, flavor: Flavor, mc: &str) -> Result<Vec<LoaderVersion>> {
    let url = format!("{}/versions/loader/{}", flavor.base(), urlencode(mc));
    let entries: Vec<Entry> = core.http().get_json_cached(&url, LIST_TTL).await?;
    if entries.is_empty() {
        return Err(Error::VersionNotFound(format!("{mc} con {flavor:?}")));
    }
    Ok(entries
        .into_iter()
        .map(|e| {
            // Fabric solo marca `stable` en la última estable: una versión sin
            // sufijo de prerelease (`-beta.N`, `-rc.N`) también lo es.
            let stable = e.loader.stable == Some(true) || !e.loader.version.contains('-');
            LoaderVersion {
                version: e.loader.version,
                stable,
            }
        })
        .collect())
}

pub async fn latest_stable(core: &Core, flavor: Flavor, mc: &str) -> Result<String> {
    let list = versions(core, flavor, mc).await?;
    list.iter()
        .find(|v| v.stable)
        .or(list.first())
        .map(|v| v.version.clone())
        .ok_or_else(|| Error::VersionNotFound(format!("{mc} con {flavor:?}")))
}

/// Descarga el perfil si no está y devuelve su id.
pub async fn install_profile(
    core: &Core,
    flavor: Flavor,
    mc: &str,
    loader: &str,
) -> Result<String> {
    let id = flavor.version_id(mc, loader);
    if core.installed_version_json(&id).await?.is_some() {
        return Ok(id);
    }
    if core.http().is_offline() {
        return Err(Error::Offline { url: id });
    }
    let url = format!(
        "{}/versions/loader/{}/{}/profile/json",
        flavor.base(),
        urlencode(mc),
        urlencode(loader)
    );
    let resp = core.http().send(|c| c.get(&url)).await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND
        || resp.status() == reqwest::StatusCode::BAD_REQUEST
    {
        return Err(Error::VersionNotFound(format!(
            "{flavor:?} {loader} para {mc}"
        )));
    }
    let bytes = crate::net::leer_cuerpo(check_status(resp)?).await?;
    // El perfil se guarda bajo el id que trae su JSON: si no es el pedido, pisaría
    // otra versión instalada (vanilla, Forge…), así que se rechaza antes de escribir.
    let info: crate::meta::VersionInfo =
        serde_json::from_slice(&bytes).map_err(|e| Error::json("JSON de versión", e))?;
    if info.id != id {
        return Err(Error::InvalidInput(format!(
            "el perfil de {flavor:?} trae el id {:?} y se esperaba {id:?}",
            info.id
        )));
    }
    core.save_version_json(&bytes).await?;
    Ok(id)
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// `fuzz_json_red`: la lista de versiones de loader de Fabric/Quilt. Una
/// versión sin guion (sin `-beta.N`) siempre es estable.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    let Some(entries) = crate::json_red::leer::<Vec<Entry>>(bytes, "versiones de Fabric") else {
        return;
    };
    for e in entries {
        let stable = e.loader.stable == Some(true) || !e.loader.version.contains('-');
        if !e.loader.version.contains('-') {
            assert!(stable);
        }
    }
}
