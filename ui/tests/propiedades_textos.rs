//! Properties of the UI's texts: core errors (by `kind` and cause), Doctor fixes and
//! diagnostics (in both languages, with odd values) and active account. All without a
//! window: only the public functions of `shard_ui` and the real core.
//!
//! Retired Shard accounts are tested in `active`; that `launch` does not choose them lives
//! inside a tokio task and cannot be reached from here.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;

use lcore::Error;
use lcore::doctor::{ActionResult, DoctorReport, FixAction, FixPlan, PlannedAction, PlannedChange};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::accounts::{self, Account};
use shard_ui::doctor::{Plan, Report};
use shard_ui::errors::{self, Failure};
use shard_ui::{arb, i18n, settings_backend};

/// Fixed seed and no persistence: CI is deterministic.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Texts with what usually breaks templates: braces, placeholders, unicode, Windows
/// separators and empty.
fn weird() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("{value}".to_owned()),
        Just("a{value}".to_owned()),
        Just("{value}x".to_owned()),
        Just("{value}{value}".to_owned()),
        Just("{file}".to_owned()),
        Just("{".to_owned()),
        Just("}".to_owned()),
        Just("{}".to_owned()),
        Just("{{x}}".to_owned()),
        Just("C:\\Program Files\\x y".to_owned()),
        // Paths with backslashes (and mixed) and commas with and without a space: what a
        // normalizer or a `contains(",")` would confuse.
        "[a-z]{1,4}(\\\\[a-z .]{1,4}){1,3}",
        "[a-z]{1,4}(/[a-z]{1,4}){0,2}\\\\[a-z]{1,4}",
        "[a-z]{1,3}(,[a-z]{1,3}){1,3}",
        "[a-z]{1,3}(, [a-z]{1,3}){1,3}",
        "[a-z]{1,3},( ?[a-z]{1,3}){1,3}",
        Just("ñ§é😀\u{202e}".to_owned()),
        Just("99999999999999999999999999".to_owned()),
        "[{}a-z ]{0,10}",
        "\\PC{0,24}",
    ]
}

/// Never empty (an empty path comes out as "unknown path").
fn weird_nonempty() -> impl Strategy<Value = String> {
    weird().prop_map(|s| if s.is_empty() { "x".to_owned() } else { s })
}

fn lang() -> impl Strategy<Value = &'static str> {
    prop::sample::select(&i18n::LANGS[..])
}

fn existe(lang: &str, key: &str) -> bool {
    i18n::text(lang, key) != key
}

// --- Core errors (B105, B106) ------------------------------------------------

/// The `=> "kind"` entries of the `kind` function that starts at `src[desde..]`. On
/// Windows the checkout may bring CRLF line endings.
fn kinds_de(src: &str, desde: &str) -> Vec<String> {
    let src = src.replace("\r\n", "\n");
    let aviso = "el núcleo cambió la forma de `fn kind`: ajusta `kinds_de` en ui/tests/propiedades_textos.rs";
    let body = src
        .split_once(desde)
        .unwrap_or_else(|| panic!("no está `{desde}`: {aviso}"))
        .1;
    let body = body
        .split_once("\n    }\n")
        .unwrap_or_else(|| panic!("no se encuentra el fin de `fn kind`: {aviso}"))
        .0;
    body.lines()
        .filter_map(|l| l.split_once("=> \""))
        .map(|(_, r)| r.split('"').next().unwrap().to_owned())
        .collect()
}

/// All the core's `Error::kind()`, read from its code: if a new one appears, the test picks
/// it up on its own.
fn kinds() -> Vec<String> {
    let mut all = kinds_de(
        include_str!("../../core/src/error.rs"),
        "pub fn kind(&self) -> &'static str",
    );
    all.extend(kinds_de(
        include_str!("../../core/src/auth/mod.rs"),
        "pub fn kind(&self) -> &'static str",
    ));
    all.extend(kinds_de(
        include_str!("../../core/src/lan/join.rs"),
        "pub(crate) fn kind(&self) -> &'static str",
    ));
    all.sort();
    all.dedup();
    assert!(all.len() >= 25, "pocos kinds leídos: {all:?}");
    all
}

/// All the causes `errors::cause` gives: the core's (network, HTTP and disk) and
/// `shard_account`, `bedrock_not_installed`, `bedrock_other_system` and `pack_file_gone`, which the UI adds.
const CAUSAS: [&str; 22] = [
    "no_ca_certs",
    "tls_cert_time",
    "tls_cert_untrusted",
    "tls",
    "dns",
    "timeout",
    "connect",
    "interrupted",
    "server_error",
    "rate_limited",
    "forbidden",
    "not_found",
    "disk_full",
    "quota",
    "permission_denied",
    "read_only",
    "file_too_large",
    "already_exists",
    "shard_account",
    "bedrock_not_installed",
    "bedrock_other_system",
    "pack_file_gone",
];

/// (kind, cause) → its own key; the rest of the pairs, the kind's.
const PROPIAS: [(&str, &str, &str); 22] = [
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
    ("auth_unexpected", "shard_account", "errAuthShardUnexpected"),
    (
        "invalid_input",
        "bedrock_not_installed",
        "errBedrockNotInstalled",
    ),
    (
        "invalid_input",
        "bedrock_other_system",
        "errBedrockOtherSystem",
    ),
    ("invalid_input", "pack_file_gone", "errPackFileGone"),
];

#[test]
fn todo_kind_del_nucleo_tiene_texto_en_los_dos_idiomas() {
    for kind in kinds() {
        let key = errors::key(&kind, None);
        for lang in i18n::LANGS {
            assert!(existe(lang, key), "{lang}: {kind} → {key} no existe");
        }
        assert_ne!(key, "errGeneric", "{kind} cae en el texto genérico");
    }
}

/// (kind, key without cause) written by hand for each `Error::kind()`, and not taken from
/// `errors::key`: this way changing a kind's key (or merging two that must say different
/// things) makes the test fail. The ones grouped on purpose share a key:
/// `auth_msa`/`auth_unexpected`, `network`/`http_status`, `io`/`invalid_path`,
/// `invalid_input`/`json`/`ambiguous_instance` and
/// `auth_session_expired`/`auth_refresh_token_missing`.
const CLAVE_DE_KIND: [(&str, &str); 49] = [
    ("auth_missing_client_id", "errAuthMissingClientId"),
    ("auth_app_not_approved", "errAuthAppNotApproved"),
    ("auth_not_entitled", "errAuthNotEntitled"),
    ("auth_no_profile", "errAuthNoProfile"),
    ("auth_xbox", "errAuthXbox"),
    ("auth_declined", "errAuthDeclined"),
    ("auth_device_code_expired", "errAuthExpired"),
    ("auth_session_expired", "errAuthSessionExpired"),
    ("auth_refresh_token_missing", "errAuthSessionExpired"),
    ("auth_invalid_offline_name", "offlineNameInvalid"),
    ("auth_msa", "errAuthGeneric"),
    ("auth_unexpected", "errAuthGeneric"),
    ("auth_offline_account", "errAuthOfflineAccount"),
    ("auth_invalid_credentials", "errAuthShard"),
    ("network", "errNetwork"),
    ("http_status", "errNetwork"),
    ("offline", "errOffline"),
    ("java_required", "errJavaRequired"),
    ("java_download_failed", "errJavaDownload"),
    ("game_already_running", "errGameAlreadyRunning"),
    ("instance_running", "closeGameFirst"),
    ("import_running", "errImportRunning"),
    ("upgrade_changed", "errUpgradeChanged"),
    ("instance_not_found", "errInstanceNotFound"),
    ("instance_id_case_conflict", "errInstanceIdCase"),
    ("ambiguous_instance", "errInvalidInput"),
    ("account_not_found", "errAccountNotFound"),
    ("version_not_found", "errVersionNotFound"),
    ("hash_mismatch", "errHashMismatch"),
    ("io", "errIo"),
    ("invalid_path", "errIo"),
    ("invalid_input", "errInvalidInput"),
    ("json", "errInvalidInput"),
    ("curseforge_key_missing", "errCurseforgeKey"),
    ("secrets", "errSecrets"),
    ("update_rejected", "errUpdateRejected"),
    ("signature_invalid", "errSignatureInvalid"),
    ("horizon_incompatible", "errHorizonIncompatible"),
    ("horizon_prepare_failed", "errHorizonPrepareFailed"),
    ("lan_unsupported", "errLanUnsupported"),
    ("invite_damaged", "errInviteDamaged"),
    ("invite_not_e4mc", "errInviteNotE4mc"),
    ("invite_world_closed", "errInviteWorldClosed"),
    ("invite_unreachable", "errInviteUnreachable"),
    ("invite_unknown_version", "errInviteUnknownVersion"),
    ("server_not_found", "errServerNotFound"),
    ("consent_required", "errConsentRequired"),
    ("server_running", "errServerRunning"),
    ("server_not_running", "errServerNotRunning"),
    ("microsoft_required", "errMicrosoftRequired"),
];

/// Each core kind gives the table's key and each kind in the table exists: a new kind forces
/// deciding its text here.
#[test]
fn cada_kind_del_nucleo_da_la_clave_escrita_a_mano() {
    let del_nucleo = kinds();
    for kind in &del_nucleo {
        let Some((_, esperada)) = CLAVE_DE_KIND.iter().find(|(k, _)| k == kind) else {
            panic!("kind nuevo del núcleo sin clave en CLAVE_DE_KIND: {kind}");
        };
        assert_eq!(errors::key(kind, None), *esperada, "clave de {kind}");
        // And without a cause, the message the person sees is that of that key.
        for lang in i18n::LANGS {
            assert!(existe(lang, esperada), "{lang}: {kind} → {esperada}");
        }
    }
    for (kind, _) in CLAVE_DE_KIND {
        assert!(
            del_nucleo.iter().any(|k| k == kind),
            "CLAVE_DE_KIND tiene {kind}, que el núcleo ya no da"
        );
    }
}

/// A Shard account with bad credentials does not talk about Microsoft; a Microsoft failure
/// does say it.
#[test]
fn el_error_de_la_cuenta_shard_no_menciona_microsoft() {
    use lcore::auth::AuthError;
    for lang in i18n::LANGS {
        let (shard, _) = errors::describe(lang, &Error::Auth(AuthError::InvalidCredentials));
        assert!(!shard.contains("Microsoft"), "{lang}: «{shard}»");
        let (msa, _) = errors::describe(
            lang,
            &Error::Auth(AuthError::Msa {
                code: "c".into(),
                description: "d".into(),
            }),
        );
        assert!(msa.contains("Microsoft"), "{lang}: «{msa}»");
    }
}

/// An unexpected failure of the Shard account or an action that an offline account does not
/// support do not talk about Microsoft either (#403); one from Microsoft does.
#[test]
fn los_errores_de_cuenta_nombran_el_servicio_que_fallo() {
    use lcore::auth::AuthError;
    let inesperado = |service| {
        Error::Auth(AuthError::Unexpected {
            service,
            detail: "x".into(),
        })
    };
    for lang in i18n::LANGS {
        let (shard, detalle) = errors::describe(lang, &inesperado(lcore::auth::SERVICIO_SHARD));
        assert!(!shard.contains("Microsoft"), "{lang}: «{shard}»");
        assert!(shard.contains("Shard"), "{lang}: «{shard}»");
        assert!(
            detalle.starts_with("auth_unexpected/shard_account: "),
            "{detalle}"
        );
        // A launch that fails with it says the same on the card: `Controller::failure` only
        // has the `kind` and the cause that `launch::Failure` keeps.
        let shard_ui::launch::Failure::Launch { kind, cause, .. } =
            shard_ui::launch::Failure::from_error(&inesperado(lcore::auth::SERVICIO_SHARD))
        else {
            unreachable!()
        };
        assert_eq!(
            errors::key(&kind, cause.as_deref()),
            "errAuthShardUnexpected"
        );
        let (sin_conexion, _) = errors::describe(lang, &Error::Auth(AuthError::OfflineAccount));
        assert!(
            !sin_conexion.contains("iniciar sesión") && !sin_conexion.contains("sign in"),
            "{lang}: «{sin_conexion}»"
        );
        for service in ["Microsoft", "Minecraft"] {
            let (msa, _) = errors::describe(lang, &inesperado(service));
            assert!(msa.contains("Microsoft"), "{lang}/{service}: «{msa}»");
        }
    }
}

/// With a file of the pack deleted from CurseForge, the dialog and the notice only show the text.
#[test]
fn a_pack_that_needs_a_deleted_file_is_not_told_as_wrong_input() {
    let gone = lcore::notice::pack_file_gone(777, 10).message;
    for lang in i18n::LANGS {
        let (text, detail) = errors::describe(lang, &Error::InvalidInput(gone.clone()));
        assert!(text.contains("CurseForge"), "{lang}: «{text}»");
        assert!(detail.starts_with("invalid_input/") && detail.contains("777"));
        let (other, _) = errors::describe(lang, &Error::InvalidInput("x".into()));
        assert_eq!(other, i18n::text(lang, "errInvalidInput"));
    }
}

/// Key that must come out for (kind, cause) according to `PROPIAS`.
fn esperada_de(kind: &str, causa: &str) -> &'static str {
    PROPIAS
        .iter()
        .find(|(k, c, _)| *k == kind && *c == causa)
        .map_or_else(|| errors::key(kind, None), |p| p.2)
}

/// All the pairs, without randomness: each own cause gives its key (certificates, DNS,
/// timeout…) and the same cause in any other kind gives the kind's. `Failure` cannot build
/// an `Error::Network`, so this is the only defense of those rows.
#[test]
fn cada_causa_propia_da_su_clave_y_en_otro_kind_la_del_kind() {
    let kinds = kinds();
    for (kind, causa, clave) in PROPIAS {
        assert!(
            kinds.iter().any(|k| k == kind),
            "el kind {kind} ya no existe en el núcleo"
        );
        assert!(CAUSAS.contains(&causa), "{causa} falta en CAUSAS");
        assert_eq!(errors::key(kind, Some(causa)), clave, "{kind}/{causa}");
        assert_ne!(
            clave,
            errors::key(kind, None),
            "{kind}/{causa} no afina nada"
        );
    }
    for kind in &kinds {
        let base = errors::key(kind, None);
        for causa in CAUSAS {
            let key = errors::key(kind, Some(causa));
            assert_eq!(key, esperada_de(kind, causa), "{kind}/{causa}");
            if !PROPIAS.iter().any(|(k, c, _)| k == kind && *c == causa) {
                assert_eq!(key, base, "{causa} no es de {kind}");
            }
            for lang in i18n::LANGS {
                assert!(
                    existe(lang, key),
                    "{lang}: {kind}/{causa} → {key} no existe"
                );
            }
        }
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// With made-up or odd causes, or from another kind, a key that exists comes out; the cause
    /// only counts if it is of that kind.
    #[test]
    fn la_causa_solo_afina_el_kind_al_que_pertenece(
        (kind, causa) in prop_oneof![
            // An own pair, so that the cause gets to refine its kind.
            prop::sample::select(&PROPIAS[..]).prop_map(|(k, c, _)| (k.to_owned(), c.to_owned())),
            (
                prop::sample::select(kinds()),
                prop_oneof![prop::sample::select(&CAUSAS[..]).prop_map(str::to_owned), "[a-z_]{0,12}", weird()],
            ),
        ],
    ) {
        let key = errors::key(&kind, Some(&causa));
        prop_assert_eq!(key, esperada_de(&kind, &causa), "{}/{}", kind, causa);
        for lang in i18n::LANGS {
            prop_assert!(existe(lang, key), "{}: falta {}", lang, key);
        }
        // "Disk full" only for disk failures from lack of space.
        if key == "errIoDiskFull" {
            prop_assert!(kind == "io" && (causa == "disk_full" || causa == "quota"));
        }
    }

    /// A real disk failure, whatever its type, is explained with the text of its cause and the
    /// detail keeps the path and the system text.
    #[test]
    fn un_error_de_disco_dice_su_causa(
        kind in prop::sample::select(vec![
            ErrorKind::StorageFull, ErrorKind::QuotaExceeded, ErrorKind::FileTooLarge,
            ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem, ErrorKind::NotFound,
            ErrorKind::AlreadyExists, ErrorKind::InvalidInput, ErrorKind::InvalidData,
            ErrorKind::TimedOut, ErrorKind::UnexpectedEof, ErrorKind::Other,
        ]),
        path in weird_nonempty(),
        sistema in "[a-zñ ]{1,20}",
        lang in lang(),
    ) {
        let esperada = match kind {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "errIoDiskFull",
            ErrorKind::PermissionDenied => "errIoPermission",
            ErrorKind::ReadOnlyFilesystem => "errIoReadOnly",
            ErrorKind::NotFound => "errIoNotFound",
            _ => "errIo",
        };
        let causa = match kind {
            ErrorKind::StorageFull => Some("disk_full"),
            ErrorKind::QuotaExceeded => Some("quota"),
            ErrorKind::FileTooLarge => Some("file_too_large"),
            ErrorKind::PermissionDenied => Some("permission_denied"),
            ErrorKind::ReadOnlyFilesystem => Some("read_only"),
            ErrorKind::NotFound => Some("not_found"),
            _ => None,
        };
        let e = Error::Io { path: PathBuf::from(&path), source: std::io::Error::new(kind, sistema.clone()) };
        let f = Failure::new(lang, &e);
        prop_assert_eq!(f.kind.as_str(), "io");
        prop_assert_eq!(f.cause.as_deref(), causa);
        prop_assert_eq!(&f.message, &i18n::text(lang, esperada));
        let prefijo = causa.map_or("io: ".to_owned(), |c| format!("io/{c}: "));
        prop_assert!(f.detail.starts_with(&prefijo), "{}", f.detail);
        prop_assert!(f.detail.contains(&path), "ruta: {}", f.detail);
        prop_assert!(f.detail.contains(&sistema), "texto del sistema: {}", f.detail);
    }

    /// An HTTP failure distinguishes a server that is down, the request limit, a file that is not
    /// there and a refusal from the rest.
    #[test]
    fn un_error_http_dice_su_causa(
        // The codes with their own cause and their neighbors, or any.
        status in prop_oneof![prop::sample::select(vec![401u16, 403, 404, 410, 429, 499, 500, 503, 599, 600]), 0u16..1000],
        url in weird_nonempty(),
        lang in lang(),
    ) {
        let e = Error::HttpStatus { status, url: url.clone() };
        let f = Failure::new(lang, &e);
        let (key, causa) = match status {
            500..=599 => ("errHttpServer", Some("server_error")),
            429 => ("errHttpServer", Some("rate_limited")),
            401 | 403 => ("errHttpForbidden", Some("forbidden")),
            404 | 410 => ("errHttpNotFound", Some("not_found")),
            _ => ("errNetwork", None),
        };
        prop_assert_eq!(&f.message, &i18n::text(lang, key));
        prop_assert_eq!(f.cause.as_deref(), causa);
        let prefijo = causa.map_or("http_status: ".to_owned(), |c| format!("http_status/{c}: "));
        prop_assert!(f.detail.starts_with(&prefijo), "{}", f.detail);
        prop_assert!(f.detail.contains(&url) && f.detail.contains(&status.to_string()), "{}", f.detail);
    }

    /// Errors without a cause: the kind's text and the detail "kind: …" with the datum.
    #[test]
    fn un_error_sin_causa_usa_el_texto_de_su_kind(
        s in weird_nonempty(),
        n in any::<u32>(),
        cual in 0usize..10,
        lang in lang(),
    ) {
        // (error, key that must come out), written by hand and not with `errors::key`.
        let (e, clave) = match cual {
            0 => (Error::InvalidPath(s.clone()), "errIo"),
            1 => (Error::Secrets(s.clone()), "errSecrets"),
            2 => (Error::VersionNotFound(s.clone()), "errVersionNotFound"),
            3 => (Error::JavaRequired { major: n }, "errJavaRequired"),
            4 => (Error::InstanceRunning(s.clone()), "closeGameFirst"),
            5 => (Error::InstanceNotFound(s.clone()), "errInstanceNotFound"),
            6 => (Error::AccountNotFound(s.clone()), "errAccountNotFound"),
            7 => (Error::UpdateRejected(s.clone()), "errUpdateRejected"),
            8 => (Error::InvalidInput(s.clone()), "errInvalidInput"),
            _ => (Error::Offline { url: s.clone() }, "errOffline"),
        };
        let f = Failure::new(lang, &e);
        prop_assert_eq!(f.cause, None);
        prop_assert_eq!(&f.message, &i18n::text(lang, clave));
        prop_assert_ne!(&f.message, &i18n::text(lang, "errGeneric"));
        prop_assert!(f.detail.starts_with(&format!("{}: ", e.kind())), "{}", f.detail);
        let dato = if cual == 3 { n.to_string() } else { s };
        prop_assert!(f.detail.contains(&dato), "{}", f.detail);
    }
}

/// B106: if the data folder cannot be opened, the screen receives `Failure::new` of the real
/// `Core::open` error (not "Algo salió mal"). The wiring of `main.rs` (passing that failure
/// to Inicio and Ajustes) is left out: it is the binary and needs a window.
#[test]
fn abrir_la_carpeta_de_datos_con_un_archivo_en_medio_dice_el_error_real() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut runner = proptest::test_runner::TestRunner::new(config(12));
    runner
        // It starts with a fixed letter: "con", "nul"… are device names on Windows; and it does not
        // end in a space, which Windows trims.
        .run(&("f[a-z ñ{}]{0,7}[a-zñ{}]", lang()), |(nombre, lang)| {
            let dir = tempfile::tempdir().unwrap();
            let archivo = dir.path().join(&nombre);
            std::fs::write(&archivo, b"x").unwrap();
            let root = archivo.join("datos");
            let e = rt
                .block_on(lcore::Core::open(lcore::Options {
                    data_dir: Some(root.clone()),
                    ..Default::default()
                }))
                .err()
                .expect("un archivo en medio del camino impide abrir");
            let f = Failure::new(lang, &e);
            prop_assert_ne!(&f.message, &i18n::text(lang, "errGeneric"), "{}", f.detail);
            prop_assert_eq!(
                &f.message,
                &i18n::text(lang, errors::key(e.kind(), e.cause()))
            );
            prop_assert!(
                f.detail.contains(&nombre),
                "la ruta va en el detalle: {}",
                f.detail
            );
            Ok(())
        })
        .unwrap();
}

// --- Fondo de pantalla (B107) ------------------------------------------------

proptest! {
    #![proptest_config(config(48))]

    /// File system failures → `io`; invalid format or size → `invalid_input`; never a disk
    /// failure disguised as invalid data.
    #[test]
    fn copiar_el_fondo_distingue_disco_de_formato(
        // It starts with a fixed letter: "con", "nul"… are device names on Windows (also with an
        // extension); and it does not end in a space, which Windows trims.
        stem in "f[a-z ñ{}]{0,7}[a-zñ{}]",
        ext in prop::sample::select(vec!["png", "PNG", "jpg", "JPeG", "webp", "gif", "txt", "pngx", ""]),
        origen in 0u8..4,
        bytes in prop::collection::vec(any::<u8>(), 0..64),
        destino_roto in any::<bool>(),
    ) {
        let t = tempfile::tempdir().unwrap();
        let nombre = if ext.is_empty() { stem.clone() } else { format!("{stem}.{ext}") };
        let src = t.path().join(&nombre);
        // 0: file, 1: does not exist, 2: is a folder, 3: unreadable (Unix only).
        match origen {
            0 | 3 => std::fs::write(&src, &bytes).unwrap(),
            2 => std::fs::create_dir(&src).unwrap(),
            _ => {}
        }
        #[cfg(unix)]
        if origen == 3 {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let dir = t.path().join("fondos");
        if destino_roto {
            // The destination folder is a file: it cannot be created.
            std::fs::write(&dir, b"").unwrap();
        }
        let valido = matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp");
        let legible = origen == 0 || (origen == 3 && std::fs::File::open(&src).is_ok());
        let r = settings_backend::copy_background(&src, &dir);
        match r {
            Ok(copia) => {
                prop_assert!(valido && legible && !destino_roto, "salió bien con {nombre} origen {origen}");
                prop_assert_eq!(std::fs::read(&copia).unwrap(), bytes);
                prop_assert_eq!(copia.extension().unwrap().to_str().unwrap(), ext.to_ascii_lowercase());
            }
            Err(e) if !valido => prop_assert_eq!(e.kind(), "invalid_input", "{}", e),
            Err(e) if origen == 2 => prop_assert_eq!(e.kind(), "invalid_input", "carpeta: {}", e),
            Err(e) => {
                prop_assert!(!legible || destino_roto || origen == 1, "falló {nombre}: {e}");
                prop_assert_eq!(e.kind(), "io", "{}", e);
                // And the failure carries a path (the source's or the destination's).
                prop_assert!(e.to_string().contains("fondos") || e.to_string().contains(&nombre), "{}", e);
            }
        }
    }
}

/// Size cap of the background (`MAX_BACKGROUND_BYTES`, 64 MiB).
const MAX_FONDO: u64 = 64 * 1024 * 1024;

/// A source of `bytes` bytes made with `set_len` (sparse: it writes nothing).
fn imagen_de(dir: &std::path::Path, bytes: u64) -> PathBuf {
    let src = dir.join("grande.png");
    std::fs::File::create(&src).unwrap().set_len(bytes).unwrap();
    src
}

/// An image over the cap is not a disk failure: it is an invalid image; with the cap exactly
/// met, it is copied whole.
#[test]
fn copiar_el_fondo_rechaza_lo_que_pasa_del_tope_y_acepta_el_tope() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("fondos");
    let grande = imagen_de(t.path(), MAX_FONDO + 1);
    let e = settings_backend::copy_background(&grande, &dir).expect_err("pasa del tope");
    assert_eq!(e.kind(), "invalid_input", "{e}");
    assert!(
        std::fs::read_dir(&dir).map_or(true, |mut d| d.next().is_none()),
        "no deja nada a medias"
    );
    let justo = imagen_de(t.path(), MAX_FONDO);
    let copia = settings_backend::copy_background(&justo, &dir).expect("justo en el tope");
    assert_eq!(std::fs::metadata(copia).unwrap().len(), MAX_FONDO);
}

/// If the copy cannot be created in the destination folder (read-only) it is a disk failure
/// with a path, not invalid data.
#[cfg(unix)]
#[test]
fn copiar_el_fondo_en_una_carpeta_de_solo_lectura_dice_io() {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("fondos");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let src = t.path().join("a.png");
    std::fs::write(&src, b"x").unwrap();
    let r = settings_backend::copy_background(&src, &dir);
    let puede_escribir = std::fs::File::create(dir.join("prueba")).is_ok();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    if puede_escribir {
        return; // root: permissions prevent nothing
    }
    let e = r.expect_err("la carpeta no deja escribir");
    assert_eq!(e.kind(), "io", "{e}");
    assert!(e.to_string().contains("fondos"), "lleva la ruta: {e}");
}

// --- Cuenta activa (B020) ----------------------------------------------------

fn account() -> impl Strategy<Value = Account> {
    // Few ids and names so that they repeat and cross between accounts.
    let texto = prop::sample::select(vec!["a", "b", "c", "Steve", "", "{x}", "ñ"]);
    (
        texto.clone(),
        texto,
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(id, name, microsoft, unavailable, active)| Account {
            id: id.to_owned(),
            name: name.to_owned(),
            microsoft,
            unavailable,
            skin_url: None,
            active,
        })
}

proptest! {
    #![proptest_config(config(256))]

    /// The active account is the marked one if it is available; otherwise, the first available
    /// one; if none is available, none. Never a retired one.
    #[test]
    fn la_cuenta_activa_nunca_es_una_no_disponible(list in prop::collection::vec(account(), 0..8)) {
        let esperada = list
            .iter()
            .position(|a| a.active && !a.unavailable)
            .or_else(|| list.iter().position(|a| !a.unavailable));
        let got = accounts::active(&list).map(|a| list.iter().position(|b| std::ptr::eq(a, b)).unwrap());
        prop_assert_eq!(got, esperada);
        prop_assert!(got.is_none_or(|i| !list[i].unavailable));
    }

    /// The core's Shard accounts arrive marked as unavailable and only the one with the active
    /// id comes out marked.
    #[test]
    fn solo_las_cuentas_shard_salen_no_disponibles(
        kind in prop::sample::select(vec![
            lcore::auth::AccountKind::Msa, lcore::auth::AccountKind::Offline, lcore::auth::AccountKind::Shard,
        ]),
        id in weird(),
        name in weird(),
        activa in prop::option::of(weird()),
    ) {
        let core = lcore::auth::Account { id: id.clone(), name, kind, skin_url: None, added_at: 0, last_used: None, extra: Default::default() };
        let a = Account::from_core(&core, activa.as_deref());
        prop_assert_eq!(a.unavailable, kind == lcore::auth::AccountKind::Shard);
        prop_assert_eq!(a.microsoft, kind == lcore::auth::AccountKind::Msa);
        prop_assert_eq!(a.active, activa.as_deref() == Some(id.as_str()));
    }
}

// --- Doctor: arreglos (B122) -------------------------------------------------

fn fix_action() -> impl Strategy<Value = FixAction> {
    prop_oneof![
        weird().prop_map(|file_name| FixAction::DisableMod { file_name }),
        any::<u32>().prop_map(|mb| FixAction::SetMemory { mb }),
        any::<u32>().prop_map(|major| FixAction::InstallJava { major }),
        weird().prop_map(|arg| FixAction::RemoveJvmArg { arg }),
        Just(FixAction::ClearJvmArgs),
        weird().prop_map(|relative_path| FixAction::DeleteInstanceFile { relative_path }),
        Just(FixAction::ReinstallLoader),
        weird().prop_map(|at_least| FixAction::UpdateLoader { at_least }),
        Just(FixAction::ClearWorldLocks),
        weird().prop_map(|mod_id| FixAction::InstallDependency { mod_id }),
        weird().prop_map(|file| FixAction::SelectResourcePack { file }),
        weird().prop_map(|file| FixAction::SetShaderPack { file }),
        (weird(), prop::option::of(weird()))
            .prop_map(|(mod_id, file_name)| FixAction::UpdateMod { mod_id, file_name }),
    ]
}

/// (key name, value interpolated) of each fix.
fn nombre_y_valor(fix: &FixAction) -> (&'static str, Option<String>) {
    use FixAction::*;
    match fix {
        DisableMod { file_name } => ("DisableMod", Some(file_name.clone())),
        SetMemory { mb } => ("SetMemory", Some(mb.to_string())),
        InstallJava { major } => ("InstallJava", Some(major.to_string())),
        RemoveJvmArg { arg } => ("RemoveJvmArg", Some(arg.clone())),
        ClearJvmArgs => ("ClearJvmArgs", None),
        DeleteInstanceFile { relative_path } => ("DeleteInstanceFile", Some(relative_path.clone())),
        ReinstallLoader => ("ReinstallLoader", None),
        UpdateLoader { at_least } => ("UpdateLoader", Some(at_least.clone())),
        ClearWorldLocks => ("ClearWorldLocks", None),
        InstallDependency { mod_id } => ("InstallDependency", Some(mod_id.clone())),
        SelectResourcePack { file } => ("SelectResourcePack", Some(file.clone())),
        SetShaderPack { file } => ("SetShaderPack", Some(file.clone())),
        UpdateMod { mod_id, file_name } => (
            "UpdateMod",
            Some(file_name.as_ref().unwrap_or(mod_id).clone()),
        ),
    }
}

fn report_vacio() -> DoctorReport {
    DoctorReport {
        healthy: true,
        diagnoses: Vec::new(),
        crash_excerpt: None,
        crash_report_path: None,
    }
}

/// Core error codes (kind, cause) and the key they get, written by hand.
const CODIGOS: [((&str, Option<&str>), &str); 6] = [
    (("network", Some("dns")), "errNetDns"),
    (("io", Some("disk_full")), "errIoDiskFull"),
    (("http_status", Some("rate_limited")), "errHttpServer"),
    (("io", None), "errIo"),
    (("auth_missing_client_id", None), "errAuthMissingClientId"),
    (("network", None), "errNetwork"),
];

/// A plan action and everything the UI translates from it.
#[derive(Clone, Debug)]
struct Escenario {
    fix: FixAction,
    /// The plan report carries the action's diagnosis (its title comes from the catalog);
    /// otherwise, the core's title is used.
    con_diagnostico: bool,
    /// Content changes: (file, version, file it replaces).
    cambios: Vec<(String, String, Option<String>)>,
    /// Action error code (it cannot be applied).
    error: Option<usize>,
    /// Already applied result: (ok, error code).
    resultado: Option<(bool, Option<usize>)>,
}

fn escenario() -> impl Strategy<Value = Escenario> {
    let cambio = (weird(), weird(), prop::option::of(weird()));
    (
        fix_action(),
        any::<bool>(),
        prop::collection::vec(cambio, 0..3),
        prop::option::of(0..CODIGOS.len()),
        prop::option::of((any::<bool>(), prop::option::of(0..CODIGOS.len()))),
    )
        .prop_map(
            |(fix, con_diagnostico, cambios, error, resultado)| Escenario {
                fix,
                con_diagnostico,
                cambios,
                error,
                resultado,
            },
        )
}

fn plan_de(e: &Escenario) -> FixPlan {
    let mut report = report_vacio();
    if e.con_diagnostico {
        let mut d = diagnostico("access_denied_writing", &BTreeMap::new());
        d.id = "d".into();
        report.diagnoses.push(d);
    }
    FixPlan {
        instance_id: "i".into(),
        dry_run: false,
        report,
        offline: false,
        actions: vec![PlannedAction {
            diagnosis_id: "d".into(),
            kind: "k".into(),
            title: "Título del núcleo".into(),
            fix: e.fix.clone(),
            description: "Descripción en español del núcleo".into(),
            changes: e
                .cambios
                .iter()
                .map(|(file, version, replaces)| PlannedChange {
                    replaces: replaces.clone(),
                    project_id: "p".into(),
                    version_id: "v".into(),
                    version_number: version.clone(),
                    file: file.clone(),
                })
                .collect(),
            error: e.error.map(|_| "Error del núcleo".to_owned()),
            error_code: e.error.map(|i| CODIGOS[i].0),
        }],
        backup: None,
        results: e
            .resultado
            .iter()
            .map(|(ok, code)| ActionResult {
                diagnosis_id: "d".into(),
                ok: *ok,
                message: "Hecho, en español".into(),
                error_code: code.map(|i| CODIGOS[i].0),
            })
            .collect(),
    }
}

/// The template with its single `{value}` replaced by `valor`, without looking at the value
/// again.
fn con_valor(plantilla: &str, valor: Option<&str>) -> String {
    match (plantilla.split_once("{value}"), valor) {
        (Some((a, b)), Some(v)) => format!("{a}{v}{b}"),
        (None, None) => plantilla.to_owned(),
        _ => panic!("la plantilla {plantilla:?} y el valor {valor:?} no casan"),
    }
}

/// What the UI must show for the plan of `e` in `lang`, taken from the catalog.
fn comprobar_plan(e: &Escenario, lang: &str) -> Result<(), TestCaseError> {
    let (nombre, valor) = nombre_y_valor(&e.fix);
    let accion = Plan::localized(&plan_de(e), lang).actions.remove(0);
    // Title: the diagnosis's in the catalog, or the core's if there is none.
    let titulo = if e.con_diagnostico {
        i18n::text(lang, "diagAccessDeniedWritingTitle")
    } else {
        "Título del núcleo".to_owned()
    };
    prop_assert_eq!(&accion.title, &titulo);
    // Proposal: the fix's, or the list of changes.
    let propuesta = if e.cambios.is_empty() {
        con_valor(&i18n::text(lang, &format!("fix{nombre}")), valor.as_deref())
    } else {
        let instalar = i18n::text(lang, "doctorPlanInstall");
        e.cambios
            .iter()
            .map(|(file, version, replaces)| match replaces {
                Some(old) => format!("{old} → {file} ({version})"),
                None => esperado(
                    &instalar,
                    &BTreeMap::from([
                        ("file".to_owned(), file.clone()),
                        ("version".to_owned(), version.clone()),
                    ]),
                )
                .expect("la plantilla solo usa {file} y {version}"),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    };
    prop_assert_eq!(&accion.description, &propuesta);
    prop_assert_ne!(&accion.description, "Descripción en español del núcleo");
    // Action error: the text of its code in the language, not the core's.
    prop_assert_eq!(
        &accion.error,
        &e.error.map(|i| i18n::text(lang, CODIGOS[i].1))
    );
    // Result: the status as is, and the text of the code or of the fix.
    let resultado = e.resultado.map(|(ok, code)| {
        let texto = match code {
            Some(i) => i18n::text(lang, CODIGOS[i].1),
            None => con_valor(
                &i18n::text(lang, &format!("fix{nombre}Done")),
                valor.as_deref(),
            ),
        };
        (ok, texto)
    });
    prop_assert_eq!(&accion.result, &resultado);
    if let Some((_, texto)) = &accion.result {
        prop_assert_ne!(texto, "Hecho, en español");
    }
    // In Spanish the core's sentence does not come out (in English it matches the catalog, and
    // it was already checked above that the catalog's comes out).
    if lang == "es" && e.cambios.is_empty() {
        prop_assert_ne!(&accion.description, &e.fix.describe());
    }
    // And the two languages say different things.
    let otro = if lang == "en" { "es" } else { "en" };
    if e.cambios.is_empty() {
        prop_assert_ne!(
            &Plan::localized(&plan_de(e), otro).actions[0].description,
            &accion.description
        );
    }
    Ok(())
}

proptest! {
    #![proptest_config(config(256))]

    /// The proposal, title, errors and result of each plan action come from the language's
    /// catalog (with the value put in only once), with or without diagnosis, content changes,
    /// error and result.
    #[test]
    fn cada_arreglo_sale_en_el_idioma_de_la_interfaz(e in escenario(), lang in lang()) {
        comprobar_plan(&e, lang)?;
    }
}

/// Values that randomness does not always reach: Windows paths with backslashes, commas
/// with and without a space, placeholders and braces, in the 12 variants and in both
/// languages.
#[test]
fn los_valores_dificiles_salen_enteros_en_cada_arreglo() {
    let valores = [
        "mods\\sodium.jar",
        "C:\\Program Files\\x y\\a.jar",
        "a/b\\c",
        "a,b",
        "a, b",
        "a,b, c",
        "{value}",
        "a{value}x",
        "{value}{value}",
        "{",
        "}",
        "ñ😀",
    ];
    for v in valores {
        let v = v.to_owned();
        let fixes = [
            FixAction::DisableMod {
                file_name: v.clone(),
            },
            FixAction::RemoveJvmArg { arg: v.clone() },
            FixAction::DeleteInstanceFile {
                relative_path: v.clone(),
            },
            FixAction::InstallDependency { mod_id: v.clone() },
            FixAction::SelectResourcePack { file: v.clone() },
            FixAction::SetShaderPack { file: v.clone() },
            FixAction::UpdateMod {
                mod_id: v.clone(),
                file_name: None,
            },
            FixAction::UpdateMod {
                mod_id: "x".into(),
                file_name: Some(v.clone()),
            },
        ];
        for fix in fixes {
            for lang in i18n::LANGS {
                let e = Escenario {
                    fix: fix.clone(),
                    con_diagnostico: true,
                    cambios: Vec::new(),
                    error: None,
                    resultado: Some((true, None)),
                };
                comprobar_plan(&e, lang).unwrap_or_else(|f| panic!("{fix:?} en {lang}: {f}"));
            }
        }
    }
}

// --- Doctor: diagnostics (B125, B126) ----------------------------------------

/// Catalog variants (`diag<Variante>Title`), in snake_case: the `kind` the Doctor uses to
/// look up its keys.
fn variantes() -> Vec<String> {
    let mut claves: Vec<String> = arb::parse_arb(include_str!("../i18n/app_es.arb"))
        .unwrap()
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    claves.sort_unstable();
    let mut out = Vec::new();
    for key in claves {
        let Some(name) = key
            .strip_prefix("diag")
            .and_then(|k| k.strip_suffix("Title"))
        else {
            continue;
        };
        let mut snake = String::new();
        for (i, c) in name.chars().enumerate() {
            if c.is_uppercase() && i > 0 {
                snake.push('_');
            }
            snake.extend(c.to_lowercase());
        }
        out.push(snake);
    }
    assert!(out.len() >= 40, "pocas variantes: {out:?}");
    out
}

/// Parameters a variant uses in some of its texts or languages.
fn parametros(variante: &str) -> Vec<String> {
    let prefijo: String = std::iter::once("diag".to_owned())
        .chain(
            variante
                .split(['_', '-'])
                .map(|w| w[..1].to_uppercase() + &w[1..]),
        )
        .collect();
    let mut names = Vec::new();
    for lang in i18n::LANGS {
        for suffix in ["Title", "Body"] {
            let plantilla = i18n::text(lang, &format!("{prefijo}{suffix}"));
            assert_ne!(
                plantilla,
                format!("{prefijo}{suffix}"),
                "{lang}: falta {prefijo}{suffix}"
            );
            names.extend(arb::arg_order(&plantilla).unwrap());
        }
    }
    names.sort();
    names.dedup();
    names
}

/// Template with its placeholders replaced by `valores`, in one pass.
fn esperado(plantilla: &str, valores: &BTreeMap<String, String>) -> Option<String> {
    let mut out = String::new();
    let mut resto = plantilla;
    while let Some(i) = resto.find('{') {
        out.push_str(&resto[..i]);
        let j = i + resto[i..].find('}')?;
        out.push_str(valores.get(&resto[i + 1..j])?);
        resto = &resto[j + 1..];
    }
    out.push_str(resto);
    Some(out)
}

/// Value of a parameter: odd text, with braces and with placeholders of the template itself
/// (`{file}`, `{expected}`…) that must not be reinterpreted.
fn valor_de(names: Vec<String>) -> impl Strategy<Value = String> {
    let marcadores: Vec<String> = names
        .iter()
        .map(|n| format!("{{{n}}}"))
        .chain(["{".to_owned(), "}".to_owned()])
        .collect();
    let trozo = prop_oneof![
        prop::sample::select(marcadores),
        "[a-zñ ]{0,4}",
        Just("{{".to_owned()),
        Just(",".to_owned()),
        Just(", ".to_owned()),
        Just("\\".to_owned())
    ];
    prop_oneof![
        weird(),
        prop::collection::vec(trozo, 0..4).prop_map(|v| v.concat())
    ]
}
/// Variants the Doctor chooses from the `kind` and the diagnosis data: (variant, core kind,
/// extra data that selects them or that must not make it jump to another, without
/// appearing in its text). The rest of the variants are their own kind.
type Compuesta = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const COMPUESTAS: [Compuesta; 18] = [
    ("java_version_mismatch_mod", "java_version_mismatch", &[]),
    (
        "java_version_mismatch_tool",
        "java_version_mismatch",
        &[("class_file_major", "61")],
    ),
    ("java_version_mismatch_flag", "java_version_mismatch", &[]),
    (
        "java_version_mismatch_required",
        "java_version_mismatch",
        &[],
    ),
    (
        "java_version_mismatch_required_by",
        "java_version_mismatch",
        &[],
    ),
    (
        "loader_too_old_class",
        "loader_too_old",
        &[("class", "net.minecraftforge.fluids.Fluid")],
    ),
    (
        "mod_code_crash_settings",
        "mod_code_crash",
        &[("settings", "config")],
    ),
    ("out_of_memory", "out_of_memory", &[("scope", "heap")]),
    (
        "out_of_memory_native",
        "out_of_memory",
        &[("scope", "native")],
    ),
    ("bad_jvm_flag", "bad_jvm_flag", &[("flag", "-XmX2G")]),
    ("bad_jvm_flag_arg", "bad_jvm_flag", &[]),
    ("missing_dependency_list", "missing_dependency", &[]),
    ("missing_dependency_by", "missing_dependency", &[]),
    (
        "dependency_version_mismatch_class",
        "dependency_version_mismatch",
        &[],
    ),
    (
        "dependency_version_mismatch_exact",
        "dependency_version_mismatch",
        &[],
    ),
    ("duplicate_mods_files", "duplicate_mods", &[]),
    ("corrupted_archive_mod", "corrupted_archive", &[]),
    ("bisect_culprit_pair", "bisect_culprit", &[]),
];

fn compuesta(variante: &str) -> Option<&'static Compuesta> {
    COMPUESTAS.iter().find(|c| c.0 == variante)
}

/// Leaves in `params` what the Doctor needs to choose exactly this variant when it depends
/// on the value and not only on the datum existing.
fn ajustar(variante: &str, params: &mut BTreeMap<String, String>) {
    match variante {
        // With ", " it is the pair; without it, a single culprit.
        "bisect_culprit_pair" => {
            if let Some(v) = params.get_mut("files") {
                *v = format!("a, {v}");
            }
        }
        "bisect_culprit" => {
            if let Some(v) = params.get_mut("files") {
                *v = v.replace(", ", " ");
            }
        }
        // An argument that is not "-Xmx" (case does not matter) has its own variant.
        "bad_jvm_flag_arg" => {
            if let Some(v) = params.get_mut("flag") {
                *v = format!("-Dx{v}");
            }
        }
        _ => {}
    }
}

/// Diagnosis with the core's real `kind` and the data that select the variant.
/// `world_tick_crash_known` and `bad_jvm_flag` carry their datum in `culprit` and not in the
/// parameters (like the core).
fn diagnostico(variante: &str, params: &BTreeMap<String, String>) -> lcore::doctor::Diagnosis {
    let mut params = params.clone();
    let (kind, extras) = compuesta(variante).map_or((variante, &[][..]), |c| (c.1, c.2));
    for (k, v) in extras {
        params.insert((*k).to_owned(), (*v).to_owned());
    }
    let culprit = match kind {
        "world_tick_crash_known" => params.remove("entity"),
        "bad_jvm_flag" => params.remove("flag"),
        _ => None,
    };
    lcore::doctor::Diagnosis {
        id: variante.into(),
        kind: kind.into(),
        category: lcore::doctor::Category::Unknown,
        severity: lcore::doctor::Severity::Warning,
        title: "Título del núcleo".into(),
        explanation: "Explicación del núcleo".into(),
        confidence: 50,
        culprit,
        params,
        fix: None,
        alternatives: Vec::new(),
        evidence: None,
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// For every diagnosis in the catalog, with odd parameters, in both languages: title and
    /// body come from the catalog with each value put in once (even if it carries braces or
    /// placeholders) or, if a parameter is missing, fall back to the core's text without
    /// breaking anything.
    #[test]
    fn los_diagnosticos_salen_del_catalogo_con_cada_valor_una_vez(
        (variante, nombres, valores, quitar) in prop::sample::select(variantes()).prop_flat_map(|v| {
            let nombres = parametros(&v);
            let n = nombres.len();
            let valores = prop::collection::vec(valor_de(nombres.clone()), n);
            (Just(v), Just(nombres), valores, prop::option::of(0..n.max(1)))
        }),
        lang in lang(),
    ) {
        let mut params: BTreeMap<String, String> = nombres.iter().cloned().zip(valores).collect();
        // `expected` has its own handling ("*" and "||"): it is tested separately.
        if let Some(v) = params.get_mut("expected") {
            *v = v.replace('|', "!").replace('*', "+");
        }
        ajustar(&variante, &mut params);
        // In the variants chosen by their data, removing one chooses another.
        if let Some(q) = quitar.and_then(|i| nombres.get(i)).filter(|_| compuesta(&variante).is_none_or(|c| c.0 == c.1)) {
            params.remove(q);
        }
        let d = diagnostico(&variante, &params);
        let r = DoctorReport { healthy: false, diagnoses: vec![d], ..report_vacio() };
        let got = &Report::localized(&r, lang).diagnoses[0];
        let prefijo: String = std::iter::once("diag".to_owned())
            .chain(variante.split(['_', '-']).map(|w| w[..1].to_uppercase() + &w[1..]))
            .collect();
        for (suffix, got, nucleo) in [("Title", &got.title, "Título del núcleo"), ("Body", &got.explanation, "Explicación del núcleo")] {
            let plantilla = i18n::text(lang, &format!("{prefijo}{suffix}"));
            let want = esperado(&plantilla, &params).unwrap_or_else(|| nucleo.to_owned());
            prop_assert_eq!(got, &want, "{} {}", prefijo, suffix);
            prop_assert!(!got.is_empty());
        }
    }

    /// With all the parameters, the English report is not the Spanish one.
    #[test]
    fn el_informe_en_ingles_no_sale_en_espanol(
        (variante, valores) in prop::sample::select(variantes()).prop_flat_map(|v| {
            let nombres = parametros(&v);
            let valores = prop::collection::vec("[a-z]{1,6}", nombres.len());
            (Just(v), valores)
        }),
    ) {
        let mut params: BTreeMap<String, String> = parametros(&variante).into_iter().zip(valores).collect();
        ajustar(&variante, &mut params);
        let d = diagnostico(&variante, &params);
        let r = DoctorReport { healthy: false, diagnoses: vec![d], ..report_vacio() };
        let (es, en) = (&Report::localized(&r, "es").diagnoses[0], &Report::localized(&r, "en").diagnoses[0]);
        prop_assert_ne!(&en.title, "Título del núcleo");
        prop_assert_ne!(&en.explanation, "Explicación del núcleo");
        prop_assert!(en.title != es.title || en.explanation != es.explanation, "{}: igual en los dos idiomas", variante);
    }
}

/// A single culprit or a pair depending on whether there is ", " (with a bare comma it is
/// one): it is checked with fixed values because with randomness the comma without a space
/// comes up rarely.
#[test]
fn bisect_distingue_la_pareja_por_la_coma_con_espacio() {
    for files in ["a,b", "a, b", "a,b, c", "a ,b", "a,  b", ",", ", ", "x"] {
        let pareja = files.contains(", ");
        let variante = if pareja {
            "bisect_culprit_pair"
        } else {
            "bisect_culprit"
        };
        for lang in i18n::LANGS {
            // `files` is always present: it is what decides between one variant and another.
            let mut params: BTreeMap<String, String> = parametros(variante)
                .into_iter()
                .map(|n| (n, "z".to_owned()))
                .collect();
            params.insert("files".to_owned(), files.to_owned());
            let d = diagnostico("bisect_culprit", &params);
            let r = DoctorReport {
                healthy: false,
                diagnoses: vec![d],
                ..report_vacio()
            };
            let got = &Report::localized(&r, lang).diagnoses[0];
            let prefijo = if pareja {
                "diagBisectCulpritPair"
            } else {
                "diagBisectCulprit"
            };
            let titulo = esperado(&i18n::text(lang, &format!("{prefijo}Title")), &params).unwrap();
            let cuerpo = esperado(&i18n::text(lang, &format!("{prefijo}Body")), &params).unwrap();
            assert_eq!(
                (&got.title, &got.explanation),
                (&titulo, &cuerpo),
                "{files:?} en {lang}"
            );
        }
    }
}
