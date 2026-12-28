//! Text of a core error for the UI (app/lib/core/errors.dart): the type (`Error::kind`)
//! and its cause (`Error::cause`) decide the ARB key; the technical string
//! (`Error::detail`) goes as detail.

/// ARB key for a `kind` and a cause of `lcore::Error`: the cause's if it has its own;
/// otherwise, the `kind`'s.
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
        ("http_status", "not_found") => "errHttpNotFound",
        ("http_status", "forbidden") => "errHttpForbidden",
        ("http_status", "curseforge_key") => "errCurseforgeKeyRejected",
        ("io", "disk_full" | "quota") => "errIoDiskFull",
        ("io", "permission_denied") => "errIoPermission",
        ("io", "read_only") => "errIoReadOnly",
        ("io", "not_found") => "errIoNotFound",
        ("invalid_input", "already_exists") => "errAlreadyExists",
        ("auth_unexpected", "shard_account") => "errAuthShardUnexpected",
        ("invalid_input", "bedrock_not_installed") => "errBedrockNotInstalled",
        ("invalid_input", "bedrock_other_system") => "errBedrockOtherSystem",
        ("invalid_input", "pack_file_gone") => "errPackFileGone",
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
        "java_download_failed" => "errJavaDownload",
        "game_already_running" => "errGameAlreadyRunning",
        "instance_running" => "closeGameFirst",
        "instance_not_found" => "errInstanceNotFound",
        "instance_id_case_conflict" => "errInstanceIdCase",
        "import_running" => "errImportRunning",
        "upgrade_changed" => "errUpgradeChanged",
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
        "invite_damaged" => "errInviteDamaged",
        "invite_not_e4mc" => "errInviteNotE4mc",
        "invite_world_closed" => "errInviteWorldClosed",
        "invite_unreachable" => "errInviteUnreachable",
        "invite_unknown_version" => "errInviteUnknownVersion",
        "server_not_found" => "errServerNotFound",
        "consent_required" => "errConsentRequired",
        "server_running" => "errServerRunning",
        "server_not_running" => "errServerNotRunning",
        "microsoft_required" => "errMicrosoftRequired",
        _ => "errGeneric",
    }
}

/// The cause the UI goes by: the core's (`Error::cause`) or, if CurseForge denies access,
/// `curseforge_key` (all it asks for is the key) and, for an unexpected failure of the
/// Shard account, `shard_account`. The service only travels in the variant, not in the
/// `kind`, and that error is not a Microsoft one. A Minecraft Bedrock, or its engine, that is not
/// there is `bedrock_not_installed`, and an engine of another system `bedrock_other_system`. A
/// modpack that needs a file that is no longer on CurseForge is `pack_file_gone`: the person
/// entered nothing wrong. Whatever keeps only the `kind` and the cause (a failed launch on the
/// card) still tells them apart.
pub fn cause(e: &lcore::Error) -> Option<&'static str> {
    match e {
        lcore::Error::Auth(lcore::auth::AuthError::Unexpected { service, .. })
            if *service == lcore::auth::SERVICIO_SHARD =>
        {
            Some("shard_account")
        }
        lcore::Error::HttpStatus {
            status: 401 | 403,
            url,
        } if url.starts_with(lcore::content::curseforge::DEFAULT_BASE) => Some("curseforge_key"),
        lcore::Error::InvalidInput(why) if why.contains(lcore::bedrock::NOT_INSTALLED) => {
            Some("bedrock_not_installed")
        }
        lcore::Error::InvalidInput(why) if why.contains(lcore::bedrock::OTHER_SYSTEM) => {
            Some("bedrock_other_system")
        }
        lcore::Error::InvalidInput(why) if why.contains(lcore::notice::GONE_FROM_CURSEFORGE) => {
            Some("pack_file_gone")
        }
        _ => e.cause(),
    }
}

/// (text, detail) of a core error. The detail carries the full chain (`Error::detail`),
/// with the system text («os error N»).
pub fn describe(lang: &str, e: &lcore::Error) -> (String, String) {
    (
        crate::i18n::text(lang, key(e.kind(), cause(e))),
        tech(e.kind(), cause(e), &e.detail()),
    )
}

/// A core error inside a notice, on one line: the same text, with the path and, if the text does
/// not tell everything, what the system said.
pub fn of_notice(lang: &str, e: &lcore::notice::ErrorInfo) -> String {
    let told = !e.place.is_empty()
        && e.cause
            .is_some_and(|c| !matches!(c, "quota" | "file_too_large"));
    let detail = if told { "" } else { &e.detail };
    let about: Vec<&str> = [e.place.as_str(), detail]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    let text = crate::i18n::text(lang, key(e.kind, e.cause));
    if about.is_empty() {
        return text;
    }
    format!("{text} ({})", about.join(": "))
}

/// Detail for debugging: «kind/cause: technical string» (or «kind: …»).
pub fn tech(kind: &str, cause: Option<&str>, detail: &str) -> String {
    match cause {
        Some(c) => format!("{kind}/{c}: {detail}"),
        None => format!("{kind}: {detail}"),
    }
}

/// Core error already translated, to cross from tokio to the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// `lcore::Error::kind` (decides what the UI does: expired, canceled...).
    pub kind: String,
    /// `lcore::Error::cause`, if there is one.
    pub cause: Option<String>,
    pub message: String,
    pub detail: String,
}

impl Failure {
    pub fn new(lang: &str, e: &lcore::Error) -> Self {
        let (message, detail) = describe(lang, e);
        Self {
            kind: e.kind().to_owned(),
            cause: cause(e).map(str::to_owned),
            message,
            detail,
        }
    }

    /// The message in `lang`: what stays on the screen follows a change of language. A message
    /// that is not the one of its key (`bedrock_content::failure`) stays as it was written.
    pub fn text(&self, lang: &str) -> String {
        let key = key(&self.kind, self.cause.as_deref());
        let translated = |l: &&str| crate::i18n::text(l, key) == self.message;
        if crate::i18n::LANGS.iter().any(translated) {
            crate::i18n::text(lang, key)
        } else {
            self.message.clone()
        }
    }

    /// What Home and Settings show without a core: the real error from `Core::open` (permission,
    /// full disk...) if there is one and, if not, a generic one (it should not happen: without
    /// a core there is always an error).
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
        // By ErrorKind and not by code: 13 is not "permission" on Windows.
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
            "java_download_failed",
            "game_already_running",
            "instance_running",
            "instance_not_found",
            "import_running",
            "upgrade_changed",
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
    use lcore::lan::InviteError;

    /// One error of each variant of `lcore::Error` and `AuthError`. `Network` is not here: it
    /// needs a real request, and its `kind` goes separately.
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
            Error::ProgramNetwork("n".into()),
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
            Error::JavaDownloadFailed {
                major: 21,
                failures: vec![("Adoptium", "HTTP 403".into())],
            },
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
            Error::ImportRunning,
            Error::UpgradeChanged("a".into()),
            Error::AccountNotFound("a".into()),
            Error::CurseForgeKeyMissing,
            Error::UpdateRejected("r".into()),
            Error::InvalidInput("i".into()),
            Error::AlreadyExists("i".into()),
            Error::SignatureInvalid { what: "w".into() },
            Error::HorizonIncompatible("h".into()),
            Error::HorizonPrepareFailed("h".into()),
            Error::LanUnsupported {
                loader: "forge".into(),
                mc: "1.21.1".into(),
                dependency: None,
            },
            Error::Invite(InviteError::Damaged),
            Error::Invite(InviteError::NotE4mc("a.example".into())),
            Error::Invite(InviteError::WorldClosed),
            Error::Invite(InviteError::Unreachable("x".into())),
            Error::Invite(InviteError::UnknownVersion("x".into())),
            Error::ServerNotFound("s".into()),
            Error::ConsentRequired("s".into()),
            Error::ServerRunning("s".into()),
            Error::ServerNotRunning("s".into()),
        ]);
        v
    }

    /// It does not compile if `lcore` adds a variant: it forces deciding its text and adding it
    /// to `muestras`.
    #[allow(dead_code)]
    fn sin_variantes_olvidadas(e: &Error, a: &AuthError) {
        match e {
            Error::Io { .. }
            | Error::Json { .. }
            | Error::Network(_)
            | Error::ProgramNetwork(_)
            | Error::HttpStatus { .. }
            | Error::Offline { .. } => {}
            Error::InvalidPath(_)
            | Error::Secrets(_)
            | Error::Auth(_)
            | Error::HashMismatch { .. } => {}
            Error::VersionNotFound(_)
            | Error::JavaRequired { .. }
            | Error::JavaDownloadFailed { .. }
            | Error::GameAlreadyRunning
            | Error::InstanceRunning(_) => {}
            Error::InstanceNotFound(_)
            | Error::NoInstanceOfEdition(_)
            | Error::AmbiguousInstance { .. }
            | Error::AccountNotFound(_) => {}
            Error::InstanceIdCaseConflict { .. }
            | Error::ImportRunning
            | Error::UpgradeChanged(_) => {}
            Error::CurseForgeKeyMissing
            | Error::UpdateRejected(_)
            | Error::InvalidInput(_)
            | Error::AlreadyExists(_)
            | Error::SignatureInvalid { .. } => {}
            Error::HorizonIncompatible(_) | Error::HorizonPrepareFailed(_) => {}
            Error::LanUnsupported { .. } | Error::Invite(_) => {}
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

    /// Every error that can reach the UI says more than «Algo salió mal» ("Something went
    /// wrong"), in both languages and with real text.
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

    /// (kind, cause) → specific key; the causes come from `Error::cause`.
    const POR_CAUSA: [(&str, &str, &str); 19] = [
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
        ("http_status", "not_found", "errHttpNotFound"),
        ("http_status", "forbidden", "errHttpForbidden"),
        ("io", "disk_full", "errIoDiskFull"),
        ("io", "quota", "errIoDiskFull"),
        ("io", "permission_denied", "errIoPermission"),
        ("io", "read_only", "errIoReadOnly"),
        ("io", "not_found", "errIoNotFound"),
        ("invalid_input", "already_exists", "errAlreadyExists"),
        // Without its own key: the kind's.
        ("io", "file_too_large", "errIo"),
    ];

    /// CurseForge answered: it is the key, not the connection. Elsewhere, the text of a refusal.
    #[test]
    fn a_key_that_curseforge_rejects_is_not_a_connection_problem() {
        let shown = |status, base: &str| {
            let url = format!("{base}/mods/search?gameId=432");
            super::Failure::new("en", &Error::HttpStatus { status, url }).message
        };
        let curseforge = lcore::content::curseforge::DEFAULT_BASE;
        for status in [401, 403] {
            assert_eq!(
                shown(status, curseforge),
                "CurseForge didn’t accept the API key. Change it in Settings › Integrations."
            );
            assert_eq!(
                shown(status, lcore::content::modrinth::DEFAULT_BASE),
                crate::i18n::text("en", "errHttpForbidden")
            );
        }
        assert_eq!(
            shown(503, curseforge),
            crate::i18n::text("en", "errHttpServer")
        );
    }

    /// GitHub's API also says 403 when the request limit runs out: it passes by itself.
    #[test]
    fn the_request_limit_of_github_is_not_a_refusal() {
        for url in [
            lcore::horizon::release::DEFAULT_RELEASES_URL,
            lcore::bedrock::bol::LATEST_RELEASE_URL,
            lcore::update::RELEASES_URL,
        ] {
            let url = url.to_owned();
            let f = super::Failure::new("en", &Error::HttpStatus { status: 403, url });
            assert_eq!(f.message, crate::i18n::text("en", "errHttpServer"));
        }
    }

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
        // HTTP's `not_found` is not the disk's.
        assert_eq!(
            super::key("http_status", Some("not_found")),
            "errHttpNotFound"
        );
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
        // The same error in the other language; a message of its own is not changed.
        assert_eq!(f.text("en"), crate::i18n::text("en", "errHttpServer"));
        let own = super::Failure {
            message: "Otro".into(),
            ..f
        };
        assert_eq!(own.text("en"), "Otro");
        // Without a cause, the detail is «kind: …».
        let f = super::Failure::new("en", &lcore::Error::VersionNotFound("9.9".into()));
        assert_eq!(f.cause, None);
        assert!(f.detail.starts_with("version_not_found: "), "{}", f.detail);
    }
}
