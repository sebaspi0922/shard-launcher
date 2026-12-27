//! Properties of errors with a cause: the classification of network and disk, the technical
//! detail and the HTTP statuses.

use std::collections::BTreeSet;
use std::fmt;
use std::io::{self, ErrorKind as K};
use std::path::PathBuf;

use proptest::prelude::*;

use super::*;
use crate::proptest_util::{config, tricky_path, weird_string};

/// Text link that wraps another error.
#[derive(Debug)]
struct Capa {
    texto: String,
    dentro: Option<Box<dyn StdError + Send + Sync>>,
}

impl fmt::Display for Capa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.texto)
    }
}

impl StdError for Capa {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.dentro.as_deref().map(|e| e as _)
    }
}

type Caja = Box<dyn StdError + Send + Sync>;

/// Chain of text links, the first one outermost.
fn cadena_de_textos(textos: &[String]) -> Option<Caja> {
    let (primero, resto) = textos.split_first()?;
    Some(Box::new(Capa {
        texto: primero.clone(),
        dentro: cadena_de_textos(resto),
    }))
}

// --- classify_chain ---------------------------------------------------------

/// A link in a network error's chain.
#[derive(Debug, Clone)]
enum Eslabon {
    /// A rustls error and the cause it gets outside client preparation.
    Rustls(rustls::Error, &'static str),
    /// `io::Error` of that kind; with `true` it wraps the next link.
    Io(K, bool),
    Texto(String),
}

fn tls() -> impl Strategy<Value = Eslabon> {
    use rustls::CertificateError as C;
    use rustls::Error as E;
    use rustls::pki_types::UnixTime;
    let t = UnixTime::since_unix_epoch(std::time::Duration::from_secs(1_700_000_000));
    let casos: Vec<(E, &'static str)> = vec![
        (E::InvalidCertificate(C::Expired), "tls_cert_time"),
        (
            E::InvalidCertificate(C::ExpiredContext {
                time: t,
                not_after: t,
            }),
            "tls_cert_time",
        ),
        (E::InvalidCertificate(C::NotValidYet), "tls_cert_time"),
        (
            E::InvalidCertificate(C::NotValidYetContext {
                time: t,
                not_before: t,
            }),
            "tls_cert_time",
        ),
        (
            E::InvalidCertificate(C::UnknownIssuer),
            "tls_cert_untrusted",
        ),
        (E::InvalidCertificate(C::BadSignature), "tls_cert_untrusted"),
        (E::InvalidCertificate(C::Revoked), "tls_cert_untrusted"),
        (E::InvalidCertificate(C::BadEncoding), "tls_cert_untrusted"),
        (
            E::InvalidCertificate(C::InvalidPurpose),
            "tls_cert_untrusted",
        ),
        (
            E::InvalidCertificate(C::NotValidForName),
            "tls_cert_untrusted",
        ),
        (
            E::InvalidCertificate(C::ApplicationVerificationFailure),
            "tls_cert_untrusted",
        ),
        (E::General("sin motivo".into()), "tls"),
        (
            E::InvalidMessage(rustls::InvalidMessage::InvalidContentType),
            "tls",
        ),
        (
            E::AlertReceived(rustls::AlertDescription::HandshakeFailure),
            "tls",
        ),
        (E::NoCertificatesPresented, "tls"),
        (E::DecryptError, "tls"),
        (E::HandshakeNotComplete, "tls"),
    ];
    prop::sample::select(casos).prop_map(|(e, c)| Eslabon::Rustls(e, c))
}

const KINDS: &[K] = &[
    K::NotFound,
    K::PermissionDenied,
    K::ConnectionRefused,
    K::ConnectionReset,
    K::HostUnreachable,
    K::NetworkUnreachable,
    K::ConnectionAborted,
    K::NotConnected,
    K::AddrInUse,
    K::AddrNotAvailable,
    K::NetworkDown,
    K::BrokenPipe,
    K::AlreadyExists,
    K::WouldBlock,
    K::NotADirectory,
    K::IsADirectory,
    K::DirectoryNotEmpty,
    K::ReadOnlyFilesystem,
    K::StaleNetworkFileHandle,
    K::InvalidInput,
    K::InvalidData,
    K::TimedOut,
    K::WriteZero,
    K::StorageFull,
    K::NotSeekable,
    K::QuotaExceeded,
    K::FileTooLarge,
    K::ResourceBusy,
    K::ExecutableFileBusy,
    K::Deadlock,
    K::CrossesDevices,
    K::TooManyLinks,
    K::InvalidFilename,
    K::ArgumentListTooLong,
    K::Interrupted,
    K::Unsupported,
    K::UnexpectedEof,
    K::OutOfMemory,
    K::Other,
];

/// Texts that look like "dns error" without being one: they give no DNS cause.
const CASI_DNS: &[&str] = &[
    "dnsmasq falló",
    "no es un dns error",
    "dns error: x",
    "dns error ",
    " dns error",
    "dns  error",
    "DNS error",
    "Dns Error",
    "dns",
    "error",
    "dns errors",
    "adns error",
    "error de dns",
    "dns error\n",
];

fn eslabon() -> impl Strategy<Value = Eslabon> {
    prop_oneof![
        2 => tls(),
        3 => (prop::sample::select(KINDS), any::<bool>()).prop_map(|(k, d)| Eslabon::Io(k, d)),
        3 => weird_string()
            .prop_filter("«dns error» tiene su propiedad", |t| t != "dns error")
            .prop_map(Eslabon::Texto),
        1 => prop::sample::select(CASI_DNS).prop_map(|t| Eslabon::Texto(t.to_owned())),
    ]
}

fn construir(links: &[Eslabon]) -> Option<Caja> {
    let (primero, resto) = links.split_first()?;
    Some(match primero {
        Eslabon::Rustls(e, _) => Box::new(e.clone()),
        Eslabon::Io(k, con_interior) => match construir(resto) {
            Some(dentro) if *con_interior => Box::new(io::Error::new(*k, dentro)),
            _ => Box::new(io::Error::from(*k)),
        },
        Eslabon::Texto(t) => Box::new(Capa {
            texto: t.clone(),
            dentro: construir(resto),
        }),
    })
}

/// Which cause the chain must give: that of the first link that decides; an `io::Error`
/// with no inner error cuts the chain.
fn esperada(links: &[Eslabon], builder: bool) -> Option<&'static str> {
    for l in links {
        match l {
            Eslabon::Rustls(rustls::Error::General(_), _) if builder => return Some("no_ca_certs"),
            Eslabon::Rustls(_, c) => return Some(c),
            Eslabon::Io(k, interior) => {
                match k {
                    K::ConnectionRefused
                    | K::ConnectionReset
                    | K::ConnectionAborted
                    | K::NetworkUnreachable
                    | K::HostUnreachable
                    | K::NetworkDown => return Some("connect"),
                    K::TimedOut => return Some("timeout"),
                    _ => {}
                }
                if !interior {
                    return None;
                }
            }
            Eslabon::Texto(_) => {}
        }
    }
    None
}

const PERMANENTES: [&str; 4] = ["no_ca_certs", "tls_cert_time", "tls_cert_untrusted", "tls"];

proptest! {
    #![proptest_config(config(256))]

    /// For any error chain (rustls, `io::Error` of any kind with or without an inner error,
    /// texts) the cause is that of the first link that decides; TLS and certificates are
    /// permanent (not retried) and the connection ones are not. It never panics.
    #[test]
    fn la_causa_de_red_es_la_del_primer_eslabon_que_decide(
        links in prop::collection::vec(eslabon(), 1..6),
        builder in any::<bool>(),
    ) {
        let cadena = construir(&links).unwrap();
        let causa = classify_chain(&*cadena, builder);
        prop_assert_eq!(causa.map(NetCause::as_str), esperada(&links, builder));
        if let Some(c) = causa {
            prop_assert_eq!(c.is_permanent(), PERMANENTES.contains(&c.as_str()), "{}", c.as_str());
        }
    }

    /// A "dns error" at the bottom of any number of text layers is DNS.
    #[test]
    fn dns_al_fondo_de_las_capas(capas in prop::collection::vec(weird_string(), 0..5)) {
        let mut textos = capas;
        textos.push("dns error".into());
        let cadena = cadena_de_textos(&textos).unwrap();
        prop_assert_eq!(classify_chain(&*cadena, false), Some(NetCause::Dns));
    }

    /// A text that only looks like "dns error" (contains it, has something extra or missing,
    /// another capitalization) in any layer is not DNS.
    #[test]
    fn lo_que_se_parece_a_dns_no_es_dns(
        textos in prop::collection::vec(prop::sample::select(CASI_DNS).prop_map(String::from), 1..5),
    ) {
        let cadena = cadena_de_textos(&textos).unwrap();
        prop_assert_eq!(classify_chain(&*cadena, false), None);
    }

    // --- chain_detail -------------------------------------------------------

    /// The detail carries the text of each link, without repeating those that already appeared or
    /// the empty ones.
    #[test]
    fn el_detalle_no_repite_eslabones(
        textos in prop::collection::vec(
            prop::sample::select(&["", "a", "ab", "b", "falló", "x: y", "dns error"][..]).prop_map(String::from),
            0..8,
        ),
    ) {
        let Some(cadena) = cadena_de_textos(&textos) else { return Ok(()) };
        let d = chain_detail(&*cadena);
        for t in textos.iter().filter(|t| !t.is_empty()) {
            prop_assert!(d.contains(t.as_str()), "{d:?} sin {t:?}");
        }
        let mut vistos = BTreeSet::new();
        let normal: Vec<String> = textos
            .iter()
            .filter(|t| !t.is_empty() && vistos.insert(t.as_str()))
            .cloned()
            .collect();
        match cadena_de_textos(&normal) {
            Some(c) => prop_assert_eq!(chain_detail(&*c), d),
            None => prop_assert_eq!(d, ""),
        }
    }

    /// With distinct texts that do not contain each other, the detail is the whole chain joined
    /// with ": ", in order.
    #[test]
    fn el_detalle_une_los_eslabones_con_dos_puntos(
        ids in prop::collection::vec(0u8..9, 0..9),
    ) {
        let mut vistos = BTreeSet::new();
        let textos: Vec<String> = ids
            .into_iter()
            .filter(|i| vistos.insert(*i))
            .map(|i| format!("eslabón {i}"))
            .collect();
        let Some(cadena) = cadena_de_textos(&textos) else { return Ok(()) };
        prop_assert_eq!(chain_detail(&*cadena), textos.join(": "));
    }

    /// `Error::detail()` of a disk error descends through all the wrapped `io::Error` values: it
    /// carries the text of each link.
    #[test]
    fn el_detalle_de_un_error_de_disco_lleva_toda_la_cadena(
        textos in prop::collection::vec("[a-z]{3,8} [0-9]", 1..5),
        ruta in tricky_path(),
    ) {
        let dentro = cadena_de_textos(&textos).unwrap();
        let e = Error::io(PathBuf::from(ruta), io::Error::other(dentro));
        let d = e.detail();
        for t in &textos {
            prop_assert!(d.contains(t.as_str()), "{d:?} sin {t:?}");
        }
    }

    // --- HTTP ---------------------------------------------------------------

    /// For any status, the cause is the documented one, the message carries the status (and the
    /// host if there is a cause) and the detail is "HTTP <status> en <url>".
    #[test]
    fn estados_http(
        status in prop_oneof![any::<u16>(), 400u16..600, prop::sample::select(&[401u16, 403, 404, 410, 429, 499, 500, 503, 599, 600][..])],
        host in "[a-z]{1,8}\\.(com|net|org)",
        ruta in "[a-z0-9/]{0,10}",
        valida in any::<bool>(),
    ) {
        let url = if valida { format!("https://{host}/{ruta}") } else { format!("sin url {ruta}") };
        let e = Error::HttpStatus { status, url: url.clone() };
        let esperada = match status {
            500..=599 => Some("server_error"),
            429 => Some("rate_limited"),
            401 | 403 => Some("forbidden"),
            404 | 410 => Some("not_found"),
            _ => None,
        };
        prop_assert_eq!(e.cause(), esperada);
        prop_assert_eq!(e.kind(), "http_status");
        let msg = e.to_string();
        prop_assert!(msg.contains(&status.to_string()), "{msg}");
        if esperada.is_some() && valida {
            prop_assert!(msg.contains(&host), "{msg}");
        }
        if esperada.is_none() {
            prop_assert_eq!(&msg, &format!("HTTP {status} at {url}"));
        }
        prop_assert_eq!(e.detail(), format!("HTTP {status} at {url}"));
    }
}

// --- Errores de disco ---------------------------------------------------------

/// I/O cause by kind (table in `docs/cli-json.md`).
fn causa_por_tipo(k: K) -> Option<&'static str> {
    match k {
        K::StorageFull => Some("disk_full"),
        K::QuotaExceeded => Some("quota"),
        K::FileTooLarge => Some("file_too_large"),
        K::PermissionDenied => Some("permission_denied"),
        K::ReadOnlyFilesystem => Some("read_only"),
        K::NotFound => Some("not_found"),
        _ => None,
    }
}

/// I/O cause by system code.
#[cfg(unix)]
fn causa_por_codigo(c: i32) -> Option<&'static str> {
    match c {
        libc::ENOSPC => Some("disk_full"),
        libc::EDQUOT => Some("quota"),
        libc::EFBIG => Some("file_too_large"),
        libc::EACCES | libc::EPERM => Some("permission_denied"),
        libc::EROFS => Some("read_only"),
        libc::ENOENT => Some("not_found"),
        _ => None,
    }
}

#[cfg(windows)]
fn causa_por_codigo(c: i32) -> Option<&'static str> {
    match c {
        39 | 112 => Some("disk_full"),
        1295 => Some("quota"),
        223 => Some("file_too_large"),
        5 => Some("permission_denied"),
        19 => Some("read_only"),
        2 | 3 => Some("not_found"),
        _ => None,
    }
}

#[cfg(not(any(unix, windows)))]
fn causa_por_codigo(_: i32) -> Option<&'static str> {
    None
}

/// An unwrapped I/O error: by kind or by system code.
fn io_base() -> impl Strategy<Value = io::Error> {
    prop_oneof![
        prop::sample::select(KINDS).prop_map(io::Error::from),
        (0i32..2000).prop_map(io::Error::from_raw_os_error),
        (prop::sample::select(KINDS), "[a-z ]{0,12}").prop_map(|(k, t)| io::Error::new(k, t)),
    ]
}

/// `io::Error` layers that say nothing by themselves (tar, zip…).
fn envolver(base: io::Error, capas: &[bool]) -> io::Error {
    capas.iter().fold(base, |e, otro| {
        if *otro {
            io::Error::other(e)
        } else {
            io::Error::new(K::InvalidData, e)
        }
    })
}

proptest! {
    #![proptest_config(config(256))]

    /// For every kind of I/O error or system code (0..2000), with 0 to 3 layers of `io::Error`
    /// around it: no panic; the cause is the one the kind says or, if not, the code, and wrapping
    /// does not change it; the message carries the path (or "(ruta desconocida)"), says what
    /// corresponds to its cause (and nothing of the others); with no cause it keeps the origin's
    /// text. (`io::Error::from_raw_os_error` already gives a kind, so here the code almost never
    /// decides: `os_cause` is tested separately, with all the codes.)
    #[test]
    fn errores_de_disco(
        base in io_base(),
        capas in prop::collection::vec(any::<bool>(), 0..4),
        ruta in tricky_path(),
    ) {
        let esperada = causa_por_tipo(base.kind())
            .or_else(|| base.raw_os_error().and_then(causa_por_codigo));
        let origen = envolver(base, &capas);
        let texto_origen = origen.to_string();
        let e = Error::io(PathBuf::from(&ruta), origen);
        prop_assert_eq!(e.cause(), esperada);
        let msg = e.to_string();
        if ruta.is_empty() {
            prop_assert!(msg.contains("(unknown path)"), "{msg}");
        } else {
            prop_assert!(msg.contains(&PathBuf::from(&ruta).display().to_string()), "{msg}");
        }
        if esperada.is_none() {
            prop_assert!(msg.contains("I/O error"), "{msg}");
            prop_assert!(msg.contains(&texto_origen), "{msg}");
        } else {
            prop_assert!(!msg.contains("I/O error"), "{msg}");
            prop_assert!(!msg.contains("os error"), "{msg}");
        }
        // The text corresponds to the cause: it says its own thing and nothing of the others'.
        // Only what Shard writes counts: the quoted system text (on Windows, in English: "…the
        // member does not exist. (os error 1387)") does not.
        let propio = msg.replace(&texto_origen, "");
        for (causa, palabra) in PALABRAS_DE_DISCO {
            prop_assert_eq!(
                propio.contains(palabra),
                esperada == Some(*causa),
                "{:?} en {:?}, causa {:?}",
                palabra,
                msg,
                esperada
            );
        }
        prop_assert!(e.detail().contains(&texto_origen), "{}", e.detail());
    }
}

/// The case that failed on Windows: with no recognized cause, the message quotes the system
/// text, which may carry words from other causes; what Shard adds does not.
#[test]
fn citar_el_texto_del_sistema_no_cambia_la_causa() {
    let texto = "A member could not be added because the member does not exist; \
                 no space left, quota, too large, no permission, read-only";
    let e = Error::io(PathBuf::from("x"), io::Error::other(texto));
    assert_eq!(e.cause(), None);
    let msg = e.to_string();
    assert!(msg.contains(texto), "{msg}");
    let propio = msg.replace(texto, "");
    for (_, palabra) in PALABRAS_DE_DISCO {
        assert!(!propio.contains(palabra), "{palabra:?} en {msg:?}");
    }
}

/// What the message of each disk cause says and the others do not.
const PALABRAS_DE_DISCO: &[(&str, &str)] = &[
    ("disk_full", "no space left"),
    ("quota", "quota"),
    ("file_too_large", "too large"),
    ("permission_denied", "no permission"),
    ("read_only", "read-only"),
    ("not_found", "does not exist"),
];

/// The fallback by system code, directly: with a real `io::Error` the kind almost always
/// decides and this branch is not reached. All the codes from 0 to 5000 (covers Windows ones,
/// e.g. 223 and 1295) and the negative ones.
#[test]
fn el_codigo_del_sistema_da_su_causa() {
    for codigo in (-5..5000).chain([i32::MAX, i32::MIN]) {
        assert_eq!(
            os_cause(codigo).map(IoCause::as_str),
            causa_por_codigo(codigo),
            "código {codigo}"
        );
    }
}

/// The causes that the code gives are exactly those of the table in `docs/cli-json.md`, not
/// one more or one less.
#[test]
fn las_causas_son_las_documentadas() {
    let doc = include_str!("../../../docs/cli-json.md");
    let mut documentadas: BTreeSet<(String, String)> = BTreeSet::new();
    for linea in doc.lines() {
        let celdas: Vec<&str> = linea.split('|').map(str::trim).collect();
        if let [_, error, causa, _, ..] = celdas[..]
            && error.starts_with('`')
            && causa.starts_with('`')
            && error != "`error`"
        {
            documentadas.insert((
                error.trim_matches('`').into(),
                causa.trim_matches('`').into(),
            ));
        }
    }
    let par = |e: &str, c: &str| (e.to_owned(), c.to_owned());
    let mut en_codigo: BTreeSet<(String, String)> = [
        NetCause::NoCaCerts,
        NetCause::TlsCertTime,
        NetCause::TlsCertUntrusted,
        NetCause::Tls,
        NetCause::Dns,
        NetCause::Timeout,
        NetCause::Connect,
        NetCause::Interrupted,
    ]
    .into_iter()
    .map(|c| par("network", c.as_str()))
    .collect();
    for status in 0..=u16::MAX {
        if let Some(c) = http_cause(status, "") {
            en_codigo.insert(par("http_status", c));
        }
    }
    for c in [
        IoCause::DiskFull,
        IoCause::Quota,
        IoCause::FileTooLarge,
        IoCause::PermissionDenied,
        IoCause::ReadOnly,
        IoCause::NotFound,
    ] {
        en_codigo.insert(par("io", c.as_str()));
    }
    let taken = Error::AlreadyExists("x".into());
    en_codigo.insert(par(taken.kind(), taken.cause().unwrap()));
    assert_eq!(en_codigo, documentadas);
}

// --- Errores de red reales ------------------------------------------------------

/// Un fallo de red de verdad, provocado contra un servidor local.
#[derive(Debug, Clone, Copy)]
enum Fallo {
    /// https against a server that speaks plain text.
    Tls,
    /// Nadie escucha en ese puerto.
    Rechazada,
    /// A name that does not exist (`.invalid` never resolves).
    Dns,
    /// The server sends a few bytes and hangs.
    Timeout,
    /// The server cuts off in the middle of the promised body.
    Cortado,
}

const FALLOS: [Fallo; 5] = [
    Fallo::Tls,
    Fallo::Rechazada,
    Fallo::Dns,
    Fallo::Timeout,
    Fallo::Cortado,
];

const HOST_INEXISTENTE: &str = "shard-no-existe.invalid";

/// The `reqwest` error of that failure.
async fn error_real(fallo: Fallo) -> reqwest::Error {
    // Only the timeout failure carries a limit: a slow DNS must not be confused with it.
    let limite = match fallo {
        Fallo::Timeout => std::time::Duration::from_millis(400),
        _ => std::time::Duration::from_secs(60),
    };
    let cliente = reqwest::Client::builder()
        .no_proxy()
        .timeout(limite)
        .build()
        .unwrap();
    match fallo {
        Fallo::Tls => {
            let (url, _) = crate::net::servidor_texto_plano().await;
            cliente.get(url).send().await.unwrap_err()
        }
        Fallo::Rechazada => {
            let (_cerrado, puerto) = crate::net::servidor::puerto_cerrado();
            cliente
                .get(format!("http://127.0.0.1:{puerto}/"))
                .send()
                .await
                .unwrap_err()
        }
        Fallo::Dns => cliente
            .get(format!("http://{HOST_INEXISTENTE}/"))
            .send()
            .await
            .unwrap_err(),
        Fallo::Timeout => {
            let srv = crate::net::servidor::servidor().await;
            match cliente.get(srv.url("/lento")).send().await {
                Ok(resp) => resp.bytes().await.unwrap_err(),
                Err(e) => e,
            }
        }
        Fallo::Cortado => {
            let srv = crate::net::servidor::servidor().await;
            let resp = cliente.get(srv.url("/corta/61")).send().await.unwrap();
            resp.bytes().await.unwrap_err()
        }
    }
}

fn error_de_red(fallo: Fallo) -> Error {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    Error::from(rt.block_on(error_real(fallo)))
}

/// The texts of each link of an error, outermost first, also descending through the wrapped
/// `io::Error` values.
fn eslabones(e: &(dyn StdError + 'static)) -> Vec<String> {
    let mut textos = vec![e.to_string()];
    let mut actual = e;
    loop {
        let siguiente = match actual.downcast_ref::<io::Error>() {
            Some(io) => io.get_ref().map(|i| i as &(dyn StdError + 'static)),
            None => actual.source(),
        };
        let Some(s) = siguiente else { break };
        textos.push(s.to_string());
        actual = s;
    }
    textos
}

/// With a real network error, the detail carries the whole chain of links (not just the
/// message on top), in order and without repeating any.
#[test]
fn el_detalle_de_un_error_de_red_real_lleva_toda_la_cadena() {
    for fallo in FALLOS {
        let e = error_de_red(fallo);
        let Error::Network(red) = &e else {
            panic!("{fallo:?}: {e:?}")
        };
        let textos = eslabones(red);
        assert!(textos.len() > 1, "{fallo:?}: sin cadena: {textos:?}");
        let mut esperado: Vec<&str> = Vec::new();
        for t in &textos {
            if !t.is_empty() && !esperado.join(": ").contains(t.as_str()) {
                esperado.push(t);
            }
        }
        let detalle = e.detail();
        assert_eq!(detalle, esperado.join(": "), "{fallo:?}");
        // What is further down is not what the message on top already says.
        assert!(detalle.len() > textos[0].len(), "{fallo:?}: {detalle}");
        // The user message is not the technical detail.
        assert_ne!(e.to_string(), detalle, "{fallo:?}");
    }
}

/// Each real network cause gives its cause and a message that says its own thing: the host,
/// what happened and the advice.
#[test]
fn el_mensaje_de_red_corresponde_a_la_causa() {
    // (failure, cause, host, words of the message)
    let casos: [(Fallo, &str, &str, &[&str]); 5] = [
        (
            Fallo::Tls,
            "tls",
            "127.0.0.1",
            &["secure connection (TLS)", "proxy or firewall"],
        ),
        (
            Fallo::Rechazada,
            "connect",
            "127.0.0.1",
            &["could not connect", "firewall or proxy", "--offline"],
        ),
        (
            Fallo::Dns,
            "dns",
            HOST_INEXISTENTE,
            &["(DNS)", "DNS", "--offline"],
        ),
        (
            Fallo::Timeout,
            "timeout",
            "127.0.0.1",
            &["took too long", "try again", "--offline"],
        ),
        (
            Fallo::Cortado,
            "interrupted",
            "127.0.0.1",
            &["was cut off", "try again"],
        ),
    ];
    for (fallo, causa, host, palabras) in casos {
        let e = error_de_red(fallo);
        assert_eq!(e.cause(), Some(causa), "{fallo:?}: {}", e.detail());
        let msg = e.to_string();
        assert!(msg.contains(host), "{fallo:?}: sin el host {host}: {msg}");
        for p in palabras {
            assert!(msg.contains(p), "{fallo:?}: sin {p:?}: {msg}");
        }
    }
}
