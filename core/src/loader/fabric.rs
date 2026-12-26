//! Fabric and Quilt: the metadata server gives a JSON profile with `inheritsFrom`.

use std::cmp::Reverse;
use std::time::Duration;

use serde::Deserialize;

use super::LoaderVersion;
use crate::doctor::version::Version;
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

/// For tests: the metadata server of this thread becomes `url` (a local one).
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

    /// Version id that their profiles generate.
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
    /// Fabric marks it only on the latest stable; Quilt never does.
    #[serde(default)]
    stable: Option<bool>,
}

/// Loader versions for `mc`, newest first.
pub async fn versions(core: &Core, flavor: Flavor, mc: &str) -> Result<Vec<LoaderVersion>> {
    let url = format!("{}/versions/loader/{}", flavor.base(), urlencode(mc));
    let entries: Vec<Entry> = match core.http().get_json_cached(&url, LIST_TTL).await {
        // How Fabric and Quilt say that they have nothing for that Minecraft.
        Err(Error::HttpStatus {
            status: 400 | 404, ..
        }) => Vec::new(),
        result => result?,
    };
    if entries.is_empty() {
        return Err(Error::VersionNotFound(format!("{mc} with {flavor:?}")));
    }
    let mut list: Vec<LoaderVersion> = entries
        .into_iter()
        .map(|e| {
            // Fabric marks `stable` only on the latest stable: a version without a prerelease
            // suffix (`-beta.N`, `-rc.N`) is stable too.
            let stable = e.loader.stable == Some(true) || !e.loader.version.contains('-');
            LoaderVersion {
                version: e.loader.version,
                stable,
            }
        })
        .collect();
    // Fabric's server already gives it in order; Quilt's does not. One that is not
    // understood goes last.
    if flavor == Flavor::Quilt {
        list.sort_by_cached_key(|v| Reverse(Version::parse(&v.version)));
    }
    Ok(list)
}

/// Newest stable, or the newest of all if none is.
pub async fn latest_stable(core: &Core, flavor: Flavor, mc: &str) -> Result<String> {
    let list = versions(core, flavor, mc).await?;
    list.iter()
        .find(|v| v.stable)
        .or(list.first())
        .map(|v| v.version.clone())
        .ok_or_else(|| Error::VersionNotFound(format!("{mc} with {flavor:?}")))
}

/// Downloads the profile if it is not there, or is damaged, and returns its id.
pub async fn install_profile(
    core: &Core,
    flavor: Flavor,
    mc: &str,
    loader: &str,
) -> Result<String> {
    let id = flavor.version_id(mc, loader);
    if core.readable_version_json(&id).await?.is_some() {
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
            "{flavor:?} {loader} for {mc}"
        )));
    }
    let bytes = crate::net::leer_cuerpo(check_status(resp)?).await?;
    // The profile is saved under the id that its JSON carries: if it is not the one
    // requested, it would overwrite another installed version (vanilla, Forge...), so
    // it is rejected before writing.
    let info: crate::meta::VersionInfo =
        serde_json::from_slice(&bytes).map_err(|e| Error::json("version JSON", e))?;
    if info.id != id {
        return Err(Error::InvalidInput(format!(
            "the {flavor:?} profile has id {:?} but {id:?} was expected",
            info.id
        )));
    }
    core.save_version_json(&bytes).await?;
    Ok(id)
}

/// `s` as one segment of a path. Forms write a space as `+`, which in a path is a plus sign; the
/// real ones are already `%2B`.
pub(crate) fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// `fuzz_json_red`: the list of Fabric/Quilt loader versions. A version without a
/// hyphen (without `-beta.N`) is always stable.
#[cfg(any(test, fuzzing))]
pub(crate) fn para_fuzz(bytes: &[u8]) {
    let Some(entries) = crate::json_red::leer::<Vec<Entry>>(bytes, "Fabric versions") else {
        return;
    };
    for e in entries {
        let stable = e.loader.stable == Some(true) || !e.loader.version.contains('-');
        if !e.loader.version.contains('-') {
            assert!(stable);
        }
    }
}
