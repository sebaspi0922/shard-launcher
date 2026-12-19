//! Texto de un error del núcleo para la UI (app/lib/core/errors.dart): el
//! tipo (`Error::kind`) y su causa (`Error::cause`) deciden la clave del ARB;
//! la cadena técnica (`Error::detail`) va de detalle.

/// Clave del ARB para un `kind` y una causa de `lcore::Error`: la de la
/// causa si tiene una propia; si no, la del `kind`.
pub fn key(kind: &str, cause: Option<&str>) -> &'static str {
    cause
        .and_then(|c| cause_key(kind, c))
        .unwrap_or_else(|| kind_key(kind))
}

fn cause_key(kind: &str, cause: &str) -> Option<&'static str> {
    Some(match (kind, cause) {
        ("network", "no_ca_certs") => "errNetCerts",
        ("network", "tls_cert_time" | "tls_cert_untrusted") => "errNetTlsCert",
        ("network", "tls") => "errNetTls",
        ("network", "dns") => "errNetDns",
        ("network", "timeout") => "errNetTimeout",
        ("network", "connect") => "errNetConnect",
        ("network", "interrupted") => "errNetInterrupted",
        ("http_status", "server_error" | "rate_limited") => "errHttpServer",
        ("io", "disk_full" | "quota") => "errIoDiskFull",
        ("io", "permission_denied") => "errIoPermission",
        ("io", "read_only") => "errIoReadOnly",
        ("io", "not_found") => "errIoNotFound",
        _ => return None,
    })
}

fn kind_key(kind: &str) -> &'static str {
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
        "auth_invalid_credentials" => "errAuthShard",
        "auth_offline_account" => "errAuthOfflineAccount",
        "auth_msa" | "auth_unexpected" => "errAuthGeneric",
        "network" | "http_status" => "errNetwork",
        "offline" => "errOffline",
        "java_required" => "errJavaRequired",
        "game_already_running" => "errGameAlreadyRunning",
        "instance_running" => "closeGameFirst",
        "instance_not_found" => "errInstanceNotFound",
        "instance_id_case_conflict" => "errInstanceIdCase",
        "account_not_found" => "errAccountNotFound",
        "version_not_found" => "errVersionNotFound",
        "hash_mismatch" => "errHashMismatch",
        "io" | "invalid_path" => "errIo",
        "invalid_input" | "json" | "ambiguous_instance" => "errInvalidInput",
        "curseforge_key_missing" => "errCurseforgeKey",
        "secrets" => "errSecrets",
        "update_rejected" => "errUpdateRejected",
        "signature_invalid" => "errSignatureInvalid",
        "horizon_incompatible" => "errHorizonIncompatible",
        "horizon_prepare_failed" => "errHorizonPrepareFailed",
        "lan_unsupported" => "errLanUnsupported",
        "server_not_found" => "errServerNotFound",
        "consent_required" => "errConsentRequired",
        "server_running" => "errServerRunning",
        "server_not_running" => "errServerNotRunning",
        "microsoft_required" => "errMicrosoftRequired",
        _ => "errGeneric",
    }
}

/// (texto, detalle) de un error del núcleo. El detalle lleva la cadena
/// completa (`Error::detail`), con el texto del sistema («os error N»).
pub fn describe(lang: &str, e: &lcore::Error) -> (String, String) {
    // Un fallo inesperado de la cuenta Shard no es de Microsoft: el servicio
    // solo viaja en la variante, no en el `kind`.
    let key = match e {
        lcore::Error::Auth(lcore::auth::AuthError::Unexpected { service, .. })
            if *service == lcore::auth::SERVICIO_SHARD =>
        {
            "errAuthShardUnexpected"
        }
        _ => key(e.kind(), e.cause()),
    };
    (
        crate::i18n::text(lang, key),
        tech(e.kind(), e.cause(), &e.detail()),
    )
}

/// Detalle para depurar: «kind/causa: cadena técnica» (o «kind: …»).
pub fn tech(kind: &str, cause: Option<&str>, detail: &str) -> String {
    match cause {
        Some(c) => format!("{kind}/{c}: {detail}"),
        None => format!("{kind}: {detail}"),
    }
}

/// Error del núcleo ya traducido, para cruzar de tokio al hilo de la UI.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// `lcore::Error::kind` (decide qué hace la UI: caducado, cancelado…).
    pub kind: String,
    /// `lcore::Error::cause`, si la hay.
    pub cause: Option<String>,
    pub message: String,
    pub detail: String,
}

impl Failure {
    pub fn new(lang: &str, e: &lcore::Error) -> Self {
        let (message, detail) = describe(lang, e);
        Self {
            kind: e.kind().to_owned(),
            cause: e.cause().map(str::to_owned),
            message,
            detail,
        }
    }

    /// Lo que ven Inicio y Ajustes sin núcleo: el error real de `Core::open`
    /// (permiso, disco lleno…) si lo hay y, si no, uno genérico (no debería
    /// pasar: sin núcleo siempre hay error).
    pub fn without_core(open: Option<&Failure>, lang: &str) -> Self {
        open.cloned().unwrap_or_else(|| Self {
            kind: "io".into(),
            cause: None,
            message: crate::i18n::text(lang, "errGeneric"),
            detail: "lcore: could not open the data folder".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn el_detalle_conserva_el_error_del_sistema() {
        // Por ErrorKind y no por código: el 13 no es «permiso» en Windows.
        let source = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "texto del sistema");
        let e = lcore::Error::Io {
            path: "/datos/x".into(),
            source,
        };
        let (_, detail) = super::describe("en", &e);
        assert!(detail.starts_with("io/permission_denied: "), "{detail}");
        assert!(detail.contains("/datos/x"), "{detail}");
        assert!(detail.contains("texto del sistema"), "{detail}");
    }

    #[test]
    fn todas_las_claves_existen_en_los_arb() {
        let kinds = [
            "auth_declined",
            "auth_device_code_expired",
            "auth_session_expired",
            "auth_invalid_offline_name",
            "auth_msa",
            "auth_missing_client_id",
            "auth_app_not_approved",
            "auth_not_entitled",
            "auth_no_profile",
            "auth_xbox",
            "network",
            "offline",
            "java_required",
            "game_already_running",
            "instance_running",
            "instance_not_found",
            "account_not_found",
            "instance_id_case_conflict",
            "version_not_found",
            "hash_mismatch",
            "io",
            "invalid_input",
            "curseforge_key_missing",
            "secrets",
            "update_rejected",
            "signature_invalid",
            "horizon_incompatible",
            "horizon_prepare_failed",
            "lan_unsupported",
            "server_not_found",
            "consent_required",
            "server_running",
            "server_not_running",
            "microsoft_required",
            "otro",
        ];
        for lang in ["es", "en"] {
            for k in kinds {
                let key = super::key(k, None);
                assert_ne!(crate::i18n::text(lang, key), key, "{lang}: falta {key}");
            }
        }
    }

    use lcore::Error;
    use lcore::auth::AuthError;

    /// Un error de cada variante de `lcore::Error` y de `AuthError`. `Network`
    /// no está: necesita una petición de verdad, y su `kind` va aparte.
    fn muestras() -> Vec<Error> {
        let json = serde_json::from_str::<u8>("x").unwrap_err();
        let auth = [
            AuthError::MissingClientId,
            AuthError::DeviceCodeExpired,
            AuthError::DeviceCodeDeclined,
            AuthError::Msa {
                code: "c".into(),
                description: "d".into(),
            },
            AuthError::SessionExpired,
            AuthError::LegacyMsaSession,
            AuthError::InvalidCredentials,
            AuthError::Xbox {
                xerr: 1,
                message: "m".into(),
            },
            AuthError::AppNotApproved,
            AuthError::NotEntitled,
            AuthError::NoProfile,
            AuthError::RefreshTokenMissing,
            AuthError::InvalidOfflineName("x".into()),
            AuthError::OfflineAccount,
            AuthError::MicrosoftRequired,
            AuthError::Unexpected {
                service: "s",
                detail: "d".into(),
            },
        ];
        let mut v: Vec<Error> = auth.into_iter().map(Error::Auth).collect();
        v.extend([
            Error::Io {
                path: "/x".into(),
                source: std::io::Error::other("e"),
            },
            Error::Json {
                context: "x.json".into(),
                source: json,
            },
            Error::HttpStatus {
                status: 500,
                url: "u".into(),
            },
            Error::Offline { url: "u".into() },
            Error::InvalidPath("p".into()),
            Error::Secrets("s".into()),
            Error::HashMismatch {
                url: "u".into(),
                expected: "a".into(),
                actual: "b".into(),
            },
            Error::VersionNotFound("1".into()),
            Error::JavaRequired { major: 21 },
            Error::GameAlreadyRunning,
            Error::InstanceRunning("a".into()),
            Error::InstanceNotFound("a".into()),
            Error::NoInstanceOfEdition("java"),
            Error::AmbiguousInstance {
                query: "q".into(),
                candidates: vec!["a".into(), "b".into()],
            },
            Error::InstanceIdCaseConflict {
                id: "a".into(),
                existing: "A".into(),
            },
            Error::AccountNotFound("a".into()),
            Error::CurseForgeKeyMissing,
            Error::UpdateRejected("r".into()),
            Error::InvalidInput("i".into()),
            Error::SignatureInvalid { what: "w".into() },
            Error::HorizonIncompatible("h".into()),
            Error::HorizonPrepareFailed("h".into()),
            Error::LanUnsupported {
                loader: "forge".into(),
                mc: "1.21.1".into(),
                dependency: None,
            },
            Error::ServerNotFound("s".into()),
            Error::ConsentRequired("s".into()),
            Error::ServerRunning("s".into()),
            Error::ServerNotRunning("s".into()),
        ]);
        v
    }

    /// No compila si `lcore` añade una variante: obliga a decidir su texto y a
    /// ponerla en `muestras`.
    #[allow(dead_code)]
    fn sin_variantes_olvidadas(e: &Error, a: &AuthError) {
        match e {
            Error::Io { .. }
            | Error::Json { .. }
            | Error::Network(_)
            | Error::HttpStatus { .. }
            | Error::Offline { .. } => {}
            Error::InvalidPath(_)
            | Error::Secrets(_)
            | Error::Auth(_)
            | Error::HashMismatch { .. } => {}
            Error::VersionNotFound(_)
            | Error::JavaRequired { .. }
            | Error::GameAlreadyRunning
            | Error::InstanceRunning(_) => {}
            Error::InstanceNotFound(_)
            | Error::NoInstanceOfEdition(_)
            | Error::AmbiguousInstance { .. }
            | Error::AccountNotFound(_) => {}
            Error::InstanceIdCaseConflict { .. } => {}
            Error::CurseForgeKeyMissing
            | Error::UpdateRejected(_)
            | Error::InvalidInput(_)
            | Error::SignatureInvalid { .. } => {}
            Error::HorizonIncompatible(_) | Error::HorizonPrepareFailed(_) => {}
            Error::LanUnsupported { .. } => {}
            Error::ServerNotFound(_)
            | Error::ConsentRequired(_)
            | Error::ServerRunning(_)
            | Error::ServerNotRunning(_) => {}
        }
        match a {
            AuthError::MissingClientId
            | AuthError::DeviceCodeExpired
            | AuthError::DeviceCodeDeclined
            | AuthError::Msa { .. } => {}
            AuthError::SessionExpired
            | AuthError::LegacyMsaSession
            | AuthError::InvalidCredentials
            | AuthError::Xbox { .. } => {}
            AuthError::AppNotApproved
            | AuthError::NotEntitled
            | AuthError::NoProfile
            | AuthError::RefreshTokenMissing => {}
            AuthError::InvalidOfflineName(_)
            | AuthError::OfflineAccount
            | AuthError::MicrosoftRequired
            | AuthError::Unexpected { .. } => {}
        }
    }

    /// Todo error que puede llegar a la UI dice algo más que «Algo salió
    /// mal», en los dos idiomas y con texto de verdad.
    #[test]
    fn ningun_error_del_nucleo_cae_en_el_texto_generico() {
        let generico = |lang| crate::i18n::text(lang, "errGeneric");
        let mut kinds: Vec<(String, Option<&'static str>)> = muestras()
            .iter()
            .map(|e| (e.kind().to_owned(), e.cause()))
            .collect();
        kinds.push(("network".into(), None));
        assert!(kinds.len() > 30, "{}", kinds.len());
        let mut errs = vec![];
        for (kind, cause) in &kinds {
            let key = super::key(kind, *cause);
            for lang in ["es", "en"] {
                let text = crate::i18n::text(lang, key);
                if key == "errGeneric" || text == key || text == generico(lang) {
                    errs.push(format!("{lang}: «{kind}» enseña «{text}» (clave {key})"));
                }
            }
        }
        errs.dedup();
        assert!(
            errs.is_empty(),
            "errores sin texto propio:\n{}",
            errs.join("\n")
        );
    }

    /// (kind, causa) → clave específica; las causas salen de `Error::cause`.
    const POR_CAUSA: [(&str, &str, &str); 17] = [
        ("network", "no_ca_certs", "errNetCerts"),
        ("network", "tls_cert_time", "errNetTlsCert"),
        ("network", "tls_cert_untrusted", "errNetTlsCert"),
        ("network", "tls", "errNetTls"),
        ("network", "dns", "errNetDns"),
        ("network", "timeout", "errNetTimeout"),
        ("network", "connect", "errNetConnect"),
        ("network", "interrupted", "errNetInterrupted"),
        ("http_status", "server_error", "errHttpServer"),
        ("http_status", "rate_limited", "errHttpServer"),
        ("io", "disk_full", "errIoDiskFull"),
        ("io", "quota", "errIoDiskFull"),
        ("io", "permission_denied", "errIoPermission"),
        ("io", "read_only", "errIoReadOnly"),
        ("io", "not_found", "errIoNotFound"),
        // Sin clave propia: la del kind.
        ("io", "file_too_large", "errIo"),
        ("http_status", "forbidden", "errNetwork"),
    ];

    #[test]
    fn la_causa_elige_una_clave_que_existe_en_los_arb() {
        for (kind, cause, want) in POR_CAUSA {
            assert_eq!(super::key(kind, Some(cause)), want, "{kind}/{cause}");
            for lang in ["es", "en"] {
                assert_ne!(crate::i18n::text(lang, want), want, "{lang}: falta {want}");
            }
        }
    }

    #[test]
    fn causa_desconocida_o_de_otro_kind_cae_en_la_del_kind() {
        assert_eq!(super::key("network", Some("nueva")), "errNetwork");
        assert_eq!(super::key("io", Some("dns")), "errIo");
        // `not_found` de HTTP no es el de disco.
        assert_eq!(super::key("http_status", Some("not_found")), "errNetwork");
        assert_eq!(
            super::key("java_required", Some("timeout")),
            "errJavaRequired"
        );
    }

    #[test]
    fn failure_conserva_la_causa_y_el_detalle_lleva_la_url() {
        let e = lcore::Error::HttpStatus {
            status: 503,
            url: "https://meta.example/v1/x.json?q=1".into(),
        };
        let f = super::Failure::new("es", &e);
        assert_eq!(f.kind, "http_status");
        assert_eq!(f.cause.as_deref(), Some("server_error"));
        assert_eq!(f.message, crate::i18n::text("es", "errHttpServer"));
        assert!(
            f.detail.starts_with("http_status/server_error: "),
            "{}",
            f.detail
        );
        assert!(
            f.detail.contains("https://meta.example/v1/x.json?q=1"),
            "{}",
            f.detail
        );
        // Sin causa, el detalle es «kind: …».
        let f = super::Failure::new("en", &lcore::Error::VersionNotFound("9.9".into()));
        assert_eq!(f.cause, None);
        assert!(f.detail.starts_with("version_not_found: "), "{}", f.detail);
    }
}
