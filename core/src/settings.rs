//! Ajustes globales (`settings.json`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Dominio de la comunidad pendiente de confirmar.
pub const DEFAULT_YGGDRASIL_BASE_URL: &str = "https://auth.sebaspi.com/authlib-injector";

pub const SETTINGS_SCHEMA: u32 = 1;

/// Obsolete: premium login uses SISU and does not consult this variable. It is kept
/// so old settings and calls still compile.
pub const MSA_CLIENT_ID_ENV: &str = "SHARD_MSA_CLIENT_ID";

/// Obsolete: SISU uses the official launcher's application, without an Azure client ID.
pub const DEFAULT_MSA_CLIENT_ID: Option<&str> = None;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloseBehavior {
    #[default]
    Ask,
    Tray,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema: u32,
    /// Language code (`es`, `en`); `None` = the system's.
    pub language: Option<String>,
    /// Obsolete: no longer used for the SISU login. It is kept when reading and writing
    /// `settings.json` so existing installs do not break.
    pub msa_client_id: Option<String>,
    /// Yggdrasil base for new Shard accounts.
    pub yggdrasil_base_url: Option<String>,
    pub close_behavior: CloseBehavior,
    pub allow_multiple_games: bool,
    pub default_memory_mb: u32,
    pub default_jvm_args: Vec<String>,
    /// Java chosen by hand per major version.
    pub java_overrides: BTreeMap<u32, PathBuf>,
    pub max_concurrent_downloads: usize,
    /// The app looks for new versions at startup and every few hours.
    pub check_updates: bool,
    /// Which releases it offers: only stable ones or also pre-releases. A value this version
    /// does not know reads as stable.
    #[serde(deserialize_with = "crate::update::channel_or_stable")]
    pub update_channel: crate::update::UpdateChannel,
    /// Lista de releases de Horizon (API de GitHub); `None` = la oficial.
    pub horizon_releases_url: Option<String>,
    /// `index.json` of the Horizon mod registry; `None` = the official one. With another
    /// one, its files can also be downloaded from the same server.
    pub horizon_mods_index_url: Option<String>,
    /// Settings that this version does not know (written by a newer Shard): they are saved
    /// as they are when the file is rewritten, so an old version does not delete them.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SETTINGS_SCHEMA,
            language: None,
            msa_client_id: None,
            yggdrasil_base_url: None,
            close_behavior: CloseBehavior::default(),
            allow_multiple_games: false,
            default_memory_mb: 4096,
            default_jvm_args: Vec::new(),
            java_overrides: BTreeMap::new(),
            max_concurrent_downloads: 12,
            check_updates: true,
            update_channel: crate::update::UpdateChannel::Stable,
            horizon_releases_url: None,
            horizon_mods_index_url: None,
            extra: serde_json::Map::new(),
        }
    }
}

impl Settings {
    /// Simultaneous downloads allowed: the same range as the CLI and the UI.
    pub const DESCARGAS_SIMULTANEAS: std::ops::RangeInclusive<usize> = 1..=64;

    /// Clamps the numbers that come from a hand-edited `settings.json`. A huge
    /// `max_concurrent_downloads` would make `Semaphore::new` panic.
    pub fn normalizado(mut self) -> Self {
        let r = Self::DESCARGAS_SIMULTANEAS;
        self.max_concurrent_downloads = self.max_concurrent_downloads.clamp(*r.start(), *r.end());
        self
    }

    /// Effective Microsoft client id: environment variable, setting or the compiled-in
    /// one. The settings screen queries it to know whether there is one.
    pub fn effective_msa_client_id(&self) -> Option<String> {
        std::env::var(MSA_CLIENT_ID_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| self.msa_client_id.clone().filter(|v| !v.trim().is_empty()))
            .or_else(|| DEFAULT_MSA_CLIENT_ID.map(str::to_owned))
            .map(|v| v.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn campos_ausentes_toman_el_valor_por_defecto() {
        let s: Settings = serde_json::from_str(r#"{"allow_multiple_games": true}"#).unwrap();
        assert!(s.allow_multiple_games);
        assert_eq!(s.default_memory_mb, 4096);
        assert_eq!(s.close_behavior, CloseBehavior::Ask);
    }
}
