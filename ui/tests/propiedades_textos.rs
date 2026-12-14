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

use lcore::doctor::{ActionResult, DoctorReport, FixAction, FixPlan, PlannedAction};
use lcore::Error;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::accounts::{self, Account};
use shard_ui::doctor::{Plan, Report};
use shard_ui::errors::{self, Failure};
use shard_ui::{arb, i18n, settings_backend};

/// Semilla fija y sin persistencia: CI es determinista.
fn config(cases: u32) -> Config {
    Config { cases, rng_seed: RngSeed::Fixed(0x53_4841_5244), failure_persistence: None, ..Config::default() }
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
    let body = src.split_once(desde).expect("fn kind").1.split_once("\n    }\n").expect("fin de fn kind").0;
    body.lines().filter_map(|l| l.split_once("=> \"")).map(|(_, r)| r.split('"').next().unwrap().to_owned()).collect()
}

/// Todos los `Error::kind()` del núcleo, leídos de su código: si aparece uno
/// nuevo, el test lo recoge solo.
fn kinds() -> Vec<String> {
    let mut all = kinds_de(include_str!("../../core/src/error.rs"), "pub fn kind(&self) -> &'static str");
    all.extend(kinds_de(include_str!("../../core/src/auth/mod.rs"), "pub fn kind(&self) -> &'static str"));
    all.sort();
    all.dedup();
    assert!(all.len() >= 25, "pocos kinds leídos: {all:?}");
    all
}

/// Kinds que el núcleo puede dar y que a propósito no tienen texto propio
/// (caen en «Algo salió mal»): ninguno sale de una acción de la UI.
const SIN_TEXTO_PROPIO: [&str; 3] = ["json", "ambiguous_instance", "auth_invalid_credentials"];

/// Todas las causas que da `Error::cause` (red, HTTP y disco).
const CAUSAS: [&str; 17] = [
    "no_ca_certs", "tls_cert_time", "tls_cert_untrusted", "tls", "dns", "timeout", "connect", "interrupted",
    "server_error", "rate_limited", "forbidden", "not_found", "disk_full", "quota", "permission_denied",
    "read_only", "file_too_large",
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
        if !SIN_TEXTO_PROPIO.contains(&kind.as_str()) {
            assert_ne!(key, "errGeneric", "{kind} cae en el texto genérico");
        }
    }
}

/// Clave que debe salir para (kind, causa) según `PROPIAS`.
fn esperada_de(kind: &str, causa: &str) -> &'static str {
    PROPIAS.iter().find(|(k, c, _)| *k == kind && *c == causa).map_or_else(|| errors::key(kind, None), |p| p.2)
}

/// Todos los pares, sin azar: cada causa propia da su clave (certificados,
/// DNS, tiempo agotado…) y la misma causa en cualquier otro kind da la del
/// kind. `Failure` no puede construir un `Error::Network`, así que esta es la
/// única defensa de esas filas.
#[test]
fn cada_causa_propia_da_su_clave_y_en_otro_kind_la_del_kind() {
    let kinds = kinds();
    for (kind, causa, clave) in PROPIAS {
        assert!(kinds.iter().any(|k| k == kind), "el kind {kind} ya no existe en el núcleo");
        assert!(CAUSAS.contains(&causa), "{causa} falta en CAUSAS");
        assert_eq!(errors::key(kind, Some(causa)), clave, "{kind}/{causa}");
        assert_ne!(clave, errors::key(kind, None), "{kind}/{causa} no afina nada");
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
                assert!(existe(lang, key), "{lang}: {kind}/{causa} → {key} no existe");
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
        // Sin espacio al final: Windows lo recorta del nombre del archivo.
        .run(&("[a-z ñ{}]{0,7}[a-zñ{}]", lang()), |(nombre, lang)| {
            let dir = tempfile::tempdir().unwrap();
            let archivo = dir.path().join(&nombre);
            std::fs::write(&archivo, b"x").unwrap();
            let root = archivo.join("datos");
            let e = rt
                .block_on(lcore::Core::open(lcore::Options { data_dir: Some(root.clone()), ..Default::default() }))
                .err()
                .expect("un archivo en medio del camino impide abrir");
            let f = Failure::new(lang, &e);
            prop_assert_ne!(&f.message, &i18n::text(lang, "errGeneric"), "{}", f.detail);
            prop_assert_eq!(&f.message, &i18n::text(lang, errors::key(e.kind(), e.cause())));
            prop_assert!(f.detail.contains(&nombre), "la ruta va en el detalle: {}", f.detail);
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
        // Sin espacio al final: Windows lo recorta del nombre del archivo.
        stem in "[a-z ñ{}]{0,7}[a-zñ{}]",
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

// --- Cuenta activa (B020) ----------------------------------------------------

fn account() -> impl Strategy<Value = Account> {
    // Pocos ids y nombres para que se repitan y se crucen entre cuentas.
    let texto = prop::sample::select(vec!["a", "b", "c", "Steve", "", "{x}", "ñ"]);
    (texto.clone(), texto, any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(id, name, microsoft, unavailable, active)| Account {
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
        (weird(), prop::option::of(weird())).prop_map(|(mod_id, file_name)| FixAction::UpdateMod { mod_id, file_name }),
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
        UpdateMod { mod_id, file_name } => ("UpdateMod", Some(file_name.as_ref().unwrap_or(mod_id).clone())),
    }
}

fn report_vacio() -> DoctorReport {
    DoctorReport { healthy: true, diagnoses: Vec::new(), crash_excerpt: None, crash_report_path: None }
}

/// Plan con una acción sin cambios de contenido y su resultado aplicado.
fn plan_de(fix: &FixAction) -> FixPlan {
    FixPlan {
        instance_id: "i".into(),
        dry_run: false,
        report: report_vacio(),
        offline: false,
        actions: vec![PlannedAction {
            diagnosis_id: "d".into(),
            kind: "k".into(),
            title: "Título del núcleo".into(),
            fix: fix.clone(),
            description: "Descripción en español del núcleo".into(),
            changes: Vec::new(),
            error: None,
            error_code: None,
        }],
        backup: None,
        results: vec![ActionResult { diagnosis_id: "d".into(), ok: true, message: "Hecho, en español".into(), error_code: None }],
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

proptest! {
    #![proptest_config(config(256))]

    /// La propuesta y el resultado de cada arreglo salen del catálogo del
    /// idioma, con el valor puesto una sola vez, y no del texto del núcleo.
    #[test]
    fn cada_arreglo_sale_en_el_idioma_de_la_interfaz(fix in fix_action(), lang in lang()) {
        let (nombre, valor) = nombre_y_valor(&fix);
        let plan = Plan::localized(&plan_de(&fix), lang);
        let accion = &plan.actions[0];
        let propuesta = con_valor(&i18n::text(lang, &format!("fix{nombre}")), valor.as_deref());
        let (ok, hecho) = accion.result.clone().unwrap();
        prop_assert_eq!(&accion.description, &propuesta);
        prop_assert_eq!(hecho, con_valor(&i18n::text(lang, &format!("fix{nombre}Done")), valor.as_deref()));
        prop_assert!(ok);
        prop_assert_ne!(&accion.description, "Descripción en español del núcleo");
        // En inglés no sale la frase en español del núcleo.
        if lang == "en" {
            prop_assert_ne!(&accion.description, &fix.describe());
        }
        // Y los dos idiomas dicen cosas distintas.
        let otro = if lang == "en" { "es" } else { "en" };
        prop_assert_ne!(&Plan::localized(&plan_de(&fix), otro).actions[0].description, &accion.description);
    }
}

// --- Doctor: diagnósticos (B125, B126) ---------------------------------------

/// Variantes del catálogo (`diag<Variante>Title`), en snake_case: el `kind`
/// con el que el Doctor busca sus claves.
fn variantes() -> Vec<String> {
    let mut claves: Vec<&str> = i18n::keys("es").collect();
    claves.sort_unstable();
    let mut out = Vec::new();
    for key in claves {
        let Some(name) = key.strip_prefix("diag").and_then(|k| k.strip_suffix("Title")) else { continue };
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
        .chain(variante.split(['_', '-']).map(|w| w[..1].to_uppercase() + &w[1..]))
        .collect();
    let mut names = Vec::new();
    for lang in i18n::LANGS {
        for suffix in ["Title", "Body"] {
            let plantilla = i18n::text(lang, &format!("{prefijo}{suffix}"));
            assert_ne!(plantilla, format!("{prefijo}{suffix}"), "{lang}: falta {prefijo}{suffix}");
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
    let marcadores: Vec<String> = names.iter().map(|n| format!("{{{n}}}")).chain(["{".to_owned(), "}".to_owned()]).collect();
    let trozo = prop_oneof![prop::sample::select(marcadores), "[a-zñ ]{0,4}", Just("{{".to_owned())];
    prop_oneof![weird(), prop::collection::vec(trozo, 0..4).prop_map(|v| v.concat())]
}
/// Variantes que el Doctor elige a partir del `kind` y de los datos del
/// diagnóstico: (variante, kind del núcleo, datos extra que la seleccionan o
/// que no deben hacerla saltar a otra, sin aparecer en su texto). El resto de
/// variantes son su propio kind.
type Compuesta = (&'static str, &'static str, &'static [(&'static str, &'static str)]);

const COMPUESTAS: [Compuesta; 15] = [
    ("java_version_mismatch_mod", "java_version_mismatch", &[]),
    ("java_version_mismatch_tool", "java_version_mismatch", &[("class_file_major", "61")]),
    ("java_version_mismatch_flag", "java_version_mismatch", &[]),
    ("java_version_mismatch_required", "java_version_mismatch", &[]),
    ("out_of_memory", "out_of_memory", &[("scope", "heap")]),
    ("out_of_memory_native", "out_of_memory", &[("scope", "native")]),
    ("bad_jvm_flag", "bad_jvm_flag", &[("flag", "-XmX2G")]),
    ("bad_jvm_flag_arg", "bad_jvm_flag", &[]),
    ("missing_dependency_list", "missing_dependency", &[]),
    ("missing_dependency_by", "missing_dependency", &[]),
    ("dependency_version_mismatch_class", "dependency_version_mismatch", &[]),
    ("dependency_version_mismatch_exact", "dependency_version_mismatch", &[]),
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
