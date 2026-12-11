//! Texto de un error del núcleo para la UI (app/lib/core/errors.dart): el
//! tipo (`Error::kind`) decide la clave del ARB; el mensaje va de detalle.

/// Clave del ARB para un `kind` de `lcore::Error`.
pub fn key(kind: &str) -> &'static str {
    match kind {
        "auth_missing_client_id" => "errAuthMissingClientId",
        "auth_app_not_approved" => "errAuthAppNotApproved",
        "auth_not_entitled" => "errAuthNotEntitled",
        "auth_no_profile" => "errAuthNoProfile",
        "auth_xbox" => "errAuthXbox",
        "auth_declined" => "errAuthDeclined",
        "auth_device_code_expired" => "errAuthExpired",
        "auth_session_expired" | "auth_refresh_token_missing" => "errAuthSessionExpired",
        "auth_invalid_offline_name" => "offlineNameInvalid",
        "auth_msa" | "auth_unexpected" | "auth_offline_account" => "errAuthGeneric",
        "network" | "http_status" => "errNetwork",
        "offline" => "errOffline",
        "java_required" => "errJavaRequired",
        "game_already_running" => "errGameAlreadyRunning",
        "instance_running" => "closeGameFirst",
        "instance_not_found" => "errInstanceNotFound",
        "account_not_found" => "errAccountNotFound",
        "version_not_found" => "errVersionNotFound",
        "hash_mismatch" => "errHashMismatch",
        "io" | "invalid_path" => "errIo",
        "invalid_input" => "errInvalidInput",
        "curseforge_key_missing" => "errCurseforgeKey",
        "secrets" => "errSecrets",
        "update_rejected" => "errUpdateRejected",
        "signature_invalid" => "errSignatureInvalid",
        "horizon_incompatible" => "errHorizonIncompatible",
        "horizon_prepare_failed" => "errHorizonPrepareFailed",
        "microsoft_required" => "errMicrosoftRequired",
        _ => "errGeneric",
    }
}

/// (texto, detalle) de un error del núcleo. El detalle lleva la cadena
/// completa (`Error::detail`), con el texto del sistema («os error N»).
pub fn describe(lang: &str, e: &lcore::Error) -> (String, String) {
    (crate::i18n::text(lang, key(e.kind())), format!("{}: {}", e.kind(), e.detail()))
}

/// Error del núcleo ya traducido, para cruzar de tokio al hilo de la UI.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// `lcore::Error::kind` (decide qué hace la UI: caducado, cancelado…).
    pub kind: String,
    pub message: String,
    pub detail: String,
}

impl Failure {
    pub fn new(lang: &str, e: &lcore::Error) -> Self {
        let (message, detail) = describe(lang, e);
        Self { kind: e.kind().to_owned(), message, detail }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn el_detalle_conserva_el_error_del_sistema() {
        let e = lcore::Error::Io { path: "/datos/x".into(), source: std::io::Error::from_raw_os_error(13) };
        let (_, detail) = super::describe("en", &e);
        assert!(detail.starts_with("io: "), "{detail}");
        assert!(detail.contains("/datos/x"), "{detail}");
        assert!(detail.contains("(os error 13)"), "{detail}");
    }

    #[test]
    fn todas_las_claves_existen_en_los_arb() {
        let kinds = [
            "auth_declined", "auth_device_code_expired", "auth_session_expired", "auth_invalid_offline_name", "auth_msa",
            "auth_missing_client_id", "auth_app_not_approved", "auth_not_entitled", "auth_no_profile", "auth_xbox",
            "network", "offline", "java_required", "game_already_running", "instance_running", "instance_not_found", "account_not_found",
            "version_not_found", "hash_mismatch", "io", "invalid_input", "curseforge_key_missing", "secrets",
            "update_rejected", "signature_invalid", "horizon_incompatible", "horizon_prepare_failed",
            "microsoft_required", "otro",
        ];
        for lang in ["es", "en"] {
            for k in kinds {
                let key = super::key(k);
                assert_ne!(crate::i18n::text(lang, key), key, "{lang}: falta {key}");
            }
        }
    }
}
