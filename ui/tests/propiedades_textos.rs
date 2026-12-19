//! Propiedades de los textos de la UI: errores del núcleo (por `kind` y
//! causa), arreglos y diagnósticos del Doctor (en los dos idiomas, con
//! valores raros) y cuenta activa. Todo sin ventana: solo las funciones
//! públicas de `shard_ui` y el núcleo real.
//!
//! Las cuentas Shard retiradas se prueban en `active`; que `launch` no las
//! elija vive dentro de una tarea de tokio y no se alcanza desde aquí.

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

/// Semilla fija y sin persistencia: CI es determinista.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Textos con lo que suele romper plantillas: llaves, marcadores, unicode,
/// separadores de Windows y vacío.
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
        // Rutas con barras invertidas (y mezcladas) y comas con y sin espacio:
        // lo que un normalizador o un `contains(",")` confundiría.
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

/// Nunca vacío (una ruta vacía sale como «ruta desconocida»).
fn weird_nonempty() -> impl Strategy<Value = String> {
    weird().prop_map(|s| if s.is_empty() { "x".to_owned() } else { s })
}

fn lang() -> impl Strategy<Value = &'static str> {
    prop::sample::select(&i18n::LANGS[..])
}

fn existe(lang: &str, key: &str) -> bool {
    i18n::text(lang, key) != key
}

// --- Errores del núcleo (B105, B106) -----------------------------------------

/// Los `=> "kind"` de la función `kind` que empieza en `src[desde..]`. En
/// Windows el checkout puede traer finales de línea CRLF.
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

/// Todos los `Error::kind()` del núcleo, leídos de su código: si aparece uno
/// nuevo, el test lo recoge solo.
fn kinds() -> Vec<String> {
    let mut all = kinds_de(
        include_str!("../../core/src/error.rs"),
        "pub fn kind(&self) -> &'static str",
    );
    all.extend(kinds_de(
        include_str!("../../core/src/auth/mod.rs"),
        "pub fn kind(&self) -> &'static str",
    ));
    all.sort();
    all.dedup();
    assert!(all.len() >= 25, "pocos kinds leídos: {all:?}");
    all
}

/// Todas las causas que da `Error::cause` (red, HTTP y disco).
const CAUSAS: [&str; 17] = [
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
];

/// (kind, causa) → clave propia; el resto de pares, la del kind.
const PROPIAS: [(&str, &str, &str); 15] = [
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

/// (kind, clave sin causa) escrita a mano para cada `Error::kind()`, y no
/// sacada de `errors::key`: así cambiar la clave de un kind (o juntar dos que
/// deben decir cosas distintas) hace fallar el test. Los agrupados a
/// propósito comparten clave: `auth_msa`/`auth_unexpected`,
/// `network`/`http_status`,
/// `io`/`invalid_path`, `invalid_input`/`json`/`ambiguous_instance` y
/// `auth_session_expired`/`auth_refresh_token_missing`.
const CLAVE_DE_KIND: [(&str, &str); 42] = [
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
    ("game_already_running", "errGameAlreadyRunning"),
    ("instance_running", "closeGameFirst"),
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
    ("server_not_found", "errServerNotFound"),
    ("consent_required", "errConsentRequired"),
    ("server_running", "errServerRunning"),
    ("server_not_running", "errServerNotRunning"),
    ("microsoft_required", "errMicrosoftRequired"),
];

/// Cada kind del núcleo da la clave de la tabla y cada kind de la tabla
/// existe: un kind nuevo obliga a decidir su texto aquí.
#[test]
fn cada_kind_del_nucleo_da_la_clave_escrita_a_mano() {
    let del_nucleo = kinds();
    for kind in &del_nucleo {
        let Some((_, esperada)) = CLAVE_DE_KIND.iter().find(|(k, _)| k == kind) else {
            panic!("kind nuevo del núcleo sin clave en CLAVE_DE_KIND: {kind}");
        };
        assert_eq!(errors::key(kind, None), *esperada, "clave de {kind}");
        // Y sin causa, el mensaje que ve la persona es el de esa clave.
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

/// Una cuenta Shard con credenciales malas no habla de Microsoft; un fallo de
/// Microsoft sí lo dice.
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

/// Un fallo inesperado de la cuenta Shard o una acción que una cuenta sin
/// conexión no admite tampoco hablan de Microsoft (#403); uno de Microsoft sí.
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
        assert!(detalle.starts_with("auth_unexpected: "), "{detalle}");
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

/// Clave que debe salir para (kind, causa) según `PROPIAS`.
fn esperada_de(kind: &str, causa: &str) -> &'static str {
    PROPIAS
        .iter()
        .find(|(k, c, _)| *k == kind && *c == causa)
        .map_or_else(|| errors::key(kind, None), |p| p.2)
}

/// Todos los pares, sin azar: cada causa propia da su clave (certificados,
/// DNS, tiempo agotado…) y la misma causa en cualquier otro kind da la del
/// kind. `Failure` no puede construir un `Error::Network`, así que esta es la
/// única defensa de esas filas.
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

    /// Con causas inventadas o raras, o de otro kind, sale una clave que
    /// existe; la causa solo cuenta si es de ese kind.
    #[test]
    fn la_causa_solo_afina_el_kind_al_que_pertenece(
        (kind, causa) in prop_oneof![
            // Un par propio, para que la causa llegue a afinar su kind.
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
        // «Disco lleno» solo para fallos de disco por falta de espacio.
        if key == "errIoDiskFull" {
            prop_assert!(kind == "io" && (causa == "disk_full" || causa == "quota"));
        }
    }

    /// Un fallo de disco real, sea cual sea su tipo, se explica con el texto
    /// de su causa y el detalle conserva la ruta y el texto del sistema.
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

    /// Un fallo HTTP distingue servidor caído y límite de peticiones del resto.
    #[test]
    fn un_error_http_dice_su_causa(
        // Los códigos con causa propia y sus vecinos, o cualquiera.
        status in prop_oneof![prop::sample::select(vec![401u16, 403, 404, 429, 499, 500, 503, 599, 600]), 0u16..1000],
        url in weird_nonempty(),
        lang in lang(),
    ) {
        let e = Error::HttpStatus { status, url: url.clone() };
        let f = Failure::new(lang, &e);
        let (key, causa) = match status {
            500..=599 => ("errHttpServer", Some("server_error")),
            429 => ("errHttpServer", Some("rate_limited")),
            401 | 403 => ("errNetwork", Some("forbidden")),
            404 => ("errNetwork", Some("not_found")),
            _ => ("errNetwork", None),
        };
        prop_assert_eq!(&f.message, &i18n::text(lang, key));
        prop_assert_eq!(f.cause.as_deref(), causa);
        let prefijo = causa.map_or("http_status: ".to_owned(), |c| format!("http_status/{c}: "));
        prop_assert!(f.detail.starts_with(&prefijo), "{}", f.detail);
        prop_assert!(f.detail.contains(&url) && f.detail.contains(&status.to_string()), "{}", f.detail);
    }

    /// Los errores sin causa: texto del kind y detalle «kind: …» con el dato.
    #[test]
    fn un_error_sin_causa_usa_el_texto_de_su_kind(
        s in weird_nonempty(),
        n in any::<u32>(),
        cual in 0usize..10,
        lang in lang(),
    ) {
        // (error, clave que debe salir), escrita a mano y no con `errors::key`.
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

/// B106: si no se puede abrir la carpeta de datos, la pantalla recibe
/// `Failure::new` del error real de `Core::open` (no «Algo salió mal»).
/// El cableado de `main.rs` (pasar ese fallo a Inicio y Ajustes) queda fuera:
/// es el binario y necesita ventana.
#[test]
fn abrir_la_carpeta_de_datos_con_un_archivo_en_medio_dice_el_error_real() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut runner = proptest::test_runner::TestRunner::new(config(12));
    runner
        // Empieza por una letra fija: «con», «nul»… son nombres de dispositivo en
        // Windows; y no acaba en espacio, que Windows recorta.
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

    /// Fallos del sistema de archivos → `io`; formato o tamaño no válido →
    /// `invalid_input`; nunca un fallo de disco disfrazado de dato no válido.
    #[test]
    fn copiar_el_fondo_distingue_disco_de_formato(
        // Empieza por una letra fija: «con», «nul»… son nombres de dispositivo
        // en Windows (también con extensión); y no acaba en espacio, que
        // Windows recorta.
        stem in "f[a-z ñ{}]{0,7}[a-zñ{}]",
        ext in prop::sample::select(vec!["png", "PNG", "jpg", "JPeG", "webp", "gif", "txt", "pngx", ""]),
        origen in 0u8..4,
        bytes in prop::collection::vec(any::<u8>(), 0..64),
        destino_roto in any::<bool>(),
    ) {
        let t = tempfile::tempdir().unwrap();
        let nombre = if ext.is_empty() { stem.clone() } else { format!("{stem}.{ext}") };
        let src = t.path().join(&nombre);
        // 0: archivo, 1: no existe, 2: es una carpeta, 3: ilegible (solo Unix).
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
            // La carpeta de destino es un archivo: no se puede crear.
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
                // Y el fallo lleva una ruta (la del origen o la del destino).
                prop_assert!(e.to_string().contains("fondos") || e.to_string().contains(&nombre), "{}", e);
            }
        }
    }
}

/// Tope de tamaño del fondo (`MAX_BACKGROUND_BYTES`, 64 MiB).
const MAX_FONDO: u64 = 64 * 1024 * 1024;

/// Un origen de `bytes` bytes hecho con `set_len` (disperso: no escribe nada).
fn imagen_de(dir: &std::path::Path, bytes: u64) -> PathBuf {
    let src = dir.join("grande.png");
    std::fs::File::create(&src).unwrap().set_len(bytes).unwrap();
    src
}

/// Una imagen que pasa del tope no es un fallo de disco: es una imagen no
/// válida; con el tope justo, se copia entera.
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

/// Si no se puede crear la copia en la carpeta de destino (solo lectura) es
/// un fallo de disco con ruta, no un dato no válido.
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
        return; // root: los permisos no impiden nada
    }
    let e = r.expect_err("la carpeta no deja escribir");
    assert_eq!(e.kind(), "io", "{e}");
    assert!(e.to_string().contains("fondos"), "lleva la ruta: {e}");
}

// --- Cuenta activa (B020) ----------------------------------------------------

fn account() -> impl Strategy<Value = Account> {
    // Pocos ids y nombres para que se repitan y se crucen entre cuentas.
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

    /// La cuenta activa es la marcada si está disponible; si no, la primera
    /// disponible; si no hay ninguna disponible, ninguna. Jamás una retirada.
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

    /// Las cuentas Shard del núcleo llegan marcadas como no disponibles y
    /// solo la que tiene el id activo sale marcada.
    #[test]
    fn solo_las_cuentas_shard_salen_no_disponibles(
        kind in prop::sample::select(vec![
            lcore::auth::AccountKind::Msa, lcore::auth::AccountKind::Offline, lcore::auth::AccountKind::Shard,
        ]),
        id in weird(),
        name in weird(),
        activa in prop::option::of(weird()),
    ) {
        let core = lcore::auth::Account { id: id.clone(), name, kind, skin_url: None, added_at: 0, last_used: None };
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
        Just(FixAction::ClearWorldLocks),
        weird().prop_map(|mod_id| FixAction::InstallDependency { mod_id }),
        weird().prop_map(|file| FixAction::SelectResourcePack { file }),
        weird().prop_map(|file| FixAction::SetShaderPack { file }),
        (weird(), prop::option::of(weird()))
            .prop_map(|(mod_id, file_name)| FixAction::UpdateMod { mod_id, file_name }),
    ]
}

/// (nombre de la clave, valor que se interpola) de cada arreglo.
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

/// Códigos de error del núcleo (kind, causa) y la clave que les toca, escrita
/// a mano.
const CODIGOS: [((&str, Option<&str>), &str); 6] = [
    (("network", Some("dns")), "errNetDns"),
    (("io", Some("disk_full")), "errIoDiskFull"),
    (("http_status", Some("rate_limited")), "errHttpServer"),
    (("io", None), "errIo"),
    (("auth_missing_client_id", None), "errAuthMissingClientId"),
    (("network", None), "errNetwork"),
];

/// Una acción del plan y todo lo que la UI traduce de ella.
#[derive(Clone, Debug)]
struct Escenario {
    fix: FixAction,
    /// El informe del plan trae el diagnóstico de la acción (su título sale
    /// del catálogo); si no, vale el título del núcleo.
    con_diagnostico: bool,
    /// Cambios de contenido: (archivo, versión, archivo que reemplaza).
    cambios: Vec<(String, String, Option<String>)>,
    /// Código de error de la acción (no se puede aplicar).
    error: Option<usize>,
    /// Resultado ya aplicado: (bien, código de error).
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

/// La plantilla con su único `{value}` sustituido por `valor`, sin volver a
/// mirar el valor.
fn con_valor(plantilla: &str, valor: Option<&str>) -> String {
    match (plantilla.split_once("{value}"), valor) {
        (Some((a, b)), Some(v)) => format!("{a}{v}{b}"),
        (None, None) => plantilla.to_owned(),
        _ => panic!("la plantilla {plantilla:?} y el valor {valor:?} no casan"),
    }
}

/// Lo que la UI debe mostrar del plan de `e` en `lang`, sacado del catálogo.
fn comprobar_plan(e: &Escenario, lang: &str) -> Result<(), TestCaseError> {
    let (nombre, valor) = nombre_y_valor(&e.fix);
    let accion = Plan::localized(&plan_de(e), lang).actions.remove(0);
    // Título: el del diagnóstico en el catálogo, o el del núcleo si no hay.
    let titulo = if e.con_diagnostico {
        i18n::text(lang, "diagAccessDeniedWritingTitle")
    } else {
        "Título del núcleo".to_owned()
    };
    prop_assert_eq!(&accion.title, &titulo);
    // Propuesta: la del arreglo, o la lista de cambios.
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
    // Error de la acción: el texto de su código en el idioma, no el del núcleo.
    prop_assert_eq!(
        &accion.error,
        &e.error.map(|i| i18n::text(lang, CODIGOS[i].1))
    );
    // Resultado: el estado tal cual, y el texto del código o el del arreglo.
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
    // En español no sale la frase del núcleo (en inglés coincide con el
    // catálogo, y ya se comprobó arriba que sale el del catálogo).
    if lang == "es" && e.cambios.is_empty() {
        prop_assert_ne!(&accion.description, &e.fix.describe());
    }
    // Y los dos idiomas dicen cosas distintas.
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

    /// La propuesta, el título, los errores y el resultado de cada acción
    /// del plan salen del catálogo del idioma (con el valor puesto una sola
    /// vez), con o sin diagnóstico, cambios de contenido, error y resultado.
    #[test]
    fn cada_arreglo_sale_en_el_idioma_de_la_interfaz(e in escenario(), lang in lang()) {
        comprobar_plan(&e, lang)?;
    }
}

/// Valores que el azar no siempre alcanza: rutas de Windows con barras
/// invertidas, comas con y sin espacio, marcadores y llaves, en las 12
/// variantes y en los dos idiomas.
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

// --- Doctor: diagnósticos (B125, B126) ---------------------------------------

/// Variantes del catálogo (`diag<Variante>Title`), en snake_case: el `kind`
/// con el que el Doctor busca sus claves.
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

/// Parámetros que usa una variante en alguno de sus textos o idiomas.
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

/// Plantilla con sus marcadores sustituidos por `valores`, de una pasada.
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

/// Valor de un parámetro: texto raro, con llaves y con marcadores de la
/// propia plantilla (`{file}`, `{expected}`…) que no deben reinterpretarse.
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
/// Variantes que el Doctor elige a partir del `kind` y de los datos del
/// diagnóstico: (variante, kind del núcleo, datos extra que la seleccionan o
/// que no deben hacerla saltar a otra, sin aparecer en su texto). El resto de
/// variantes son su propio kind.
type Compuesta = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const COMPUESTAS: [Compuesta; 15] = [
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

/// Deja en `params` lo que el Doctor necesita para elegir justo esta
/// variante cuando depende del valor y no solo de que el dato exista.
fn ajustar(variante: &str, params: &mut BTreeMap<String, String>) {
    match variante {
        // Con «, » es la pareja; sin él, un solo culpable.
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
        // Un argumento que no es «-Xmx» (da igual la mayúscula) tiene su variante.
        "bad_jvm_flag_arg" => {
            if let Some(v) = params.get_mut("flag") {
                *v = format!("-Dx{v}");
            }
        }
        _ => {}
    }
}

/// Diagnóstico con el `kind` real del núcleo y los datos que seleccionan la
/// variante. `world_tick_crash_known` y `bad_jvm_flag` llevan su dato en
/// `culprit` y no en los parámetros (como el núcleo).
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
        evidence: None,
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Para todo diagnóstico del catálogo, con parámetros raros, en los dos
    /// idiomas: título y cuerpo salen del catálogo con cada valor puesto una
    /// vez (aunque lleve llaves o marcadores) o, si falta un parámetro,
    /// caen al texto del núcleo sin romper nada.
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
        // `expected` tiene tratamiento propio («*» y «||»): se prueba aparte.
        if let Some(v) = params.get_mut("expected") {
            *v = v.replace('|', "!").replace('*', "+");
        }
        ajustar(&variante, &mut params);
        // En las variantes que se eligen por sus datos, quitar uno elige otra.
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

    /// Con todos los parámetros, el informe en inglés no es el del español.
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

/// Un solo culpable o una pareja según haya «, » (con coma sola es uno): se
/// comprueba con valores fijos porque con azar la coma sin espacio sale poco.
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
            // `files` va siempre: es lo que decide entre una variante y otra.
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
