//! Autenticación premium con SISU mediante `minecraft-auth`, cuentas offline
//! y cuentas Shard (Yggdrasil).

pub mod mc;
pub mod msa;
pub mod offline;
pub mod xbox;
pub(crate) mod yggdrasil;

use serde::{Deserialize, Serialize};

use crate::secrets::Secret;

/// Base del servicio de Minecraft; se sustituye en las pruebas.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub minecraft: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            minecraft: "https://api.minecraftservices.com".into(),
        }
    }
}

impl Endpoints {
    /// Base apuntando al servidor dado (pruebas con wiremock).
    pub fn all(base: &str) -> Self {
        Self {
            minecraft: base.into(),
        }
    }
}

pub(crate) fn join(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// `service` de `AuthError::Unexpected` cuando falla la cuenta Shard: la UI lo
/// usa para no decir «Microsoft» en ese error.
pub const SERVICIO_SHARD: &str = "Yggdrasil";

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(
        "no Azure client ID configured: run `shard settings set msa-client-id <id>` (docs/guia-azure.md)"
    )]
    MissingClientId,

    #[error("the sign-in code expired; start again")]
    DeviceCodeExpired,

    #[error("the sign-in was declined")]
    DeviceCodeDeclined,

    #[error("Microsoft replied {code}: {description}")]
    Msa { code: String, description: String },

    #[error("the session expired or was revoked; sign in again")]
    SessionExpired,

    #[error("this Microsoft session uses the old Azure client ID; sign in with Microsoft again")]
    LegacyMsaSession,

    #[error("the Shard account credentials are not valid")]
    InvalidCredentials,

    #[error("Xbox Live: {message} (XErr {xerr})")]
    Xbox { xerr: u64, message: String },

    #[error(
        "Minecraft rejected the Azure app (403): Mojang has not approved this client ID (docs/guia-azure.md section 2)"
    )]
    AppNotApproved,

    #[error("this Microsoft account does not own Minecraft: Java Edition")]
    NotEntitled,

    #[error(
        "the account owns the game but has no profile yet; sign in once at minecraft.net or in the official launcher"
    )]
    NoProfile,

    #[error("no saved session for this account; sign in again")]
    RefreshTokenMissing,

    #[error("invalid offline name: {0:?} (3-16 characters: letters, digits and _)")]
    InvalidOfflineName(String),

    #[error("operation only available for Microsoft accounts")]
    OfflineAccount,

    #[error(
        "Horizon can only be prepared and launched with a Microsoft account that owns Minecraft: Java Edition"
    )]
    MicrosoftRequired,

    #[error("unexpected response from {service}: {detail}")]
    Unexpected {
        service: &'static str,
        detail: String,
    },
}

impl AuthError {
    pub fn kind(&self) -> &'static str {
        match self {
            AuthError::MissingClientId => "auth_missing_client_id",
            AuthError::DeviceCodeExpired => "auth_device_code_expired",
            AuthError::DeviceCodeDeclined => "auth_declined",
            AuthError::Msa { .. } => "auth_msa",
            AuthError::SessionExpired | AuthError::LegacyMsaSession => "auth_session_expired",
            AuthError::InvalidCredentials => "auth_invalid_credentials",
            AuthError::Xbox { .. } => "auth_xbox",
            AuthError::AppNotApproved => "auth_app_not_approved",
            AuthError::NotEntitled => "auth_not_entitled",
            AuthError::NoProfile => "auth_no_profile",
            AuthError::RefreshTokenMissing => "auth_refresh_token_missing",
            AuthError::InvalidOfflineName(_) => "auth_invalid_offline_name",
            AuthError::OfflineAccount => "auth_offline_account",
            AuthError::MicrosoftRequired => "microsoft_required",
            AuthError::Unexpected { .. } => "auth_unexpected",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Msa,
    Offline,
    Shard,
}

/// Datos públicos de una cuenta (`accounts.json`). Sin tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// Identificador local. Para Microsoft y offline coincide con el UUID de Minecraft.
    pub id: String,
    pub name: String,
    pub kind: AccountKind,
    pub skin_url: Option<String>,
    pub added_at: i64,
    pub last_used: Option<i64>,
    /// Campos que esta versión no conoce (los escribió una Shard más nueva); se guardan tal
    /// cual al reescribir `accounts.json`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UserType {
    Msa,
    Legacy,
    Mojang,
}

impl UserType {
    /// Valor de `${user_type}` en los argumentos del juego.
    pub fn as_arg(self) -> &'static str {
        match self {
            UserType::Msa => "msa",
            UserType::Legacy => "legacy",
            UserType::Mojang => "mojang",
        }
    }
}

/// Lo necesario para lanzar el juego con una cuenta.
#[derive(Debug, Clone)]
pub struct Session {
    pub uuid: String,
    pub name: String,
    pub access_token: Secret,
    pub user_type: UserType,
}
