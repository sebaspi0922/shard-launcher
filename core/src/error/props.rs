//! Propiedades de los errores con causa: la clasificación de la red y del
//! disco, el detalle técnico y los estados HTTP.

use std::collections::BTreeSet;
use std::fmt;
use std::io::{self, ErrorKind as K};
use std::path::PathBuf;

use proptest::prelude::*;

use super::*;
use crate::proptest_util::{config, tricky_path, weird_string};

/// Eslabón de texto que envuelve a otro error.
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

/// Cadena de eslabones de texto, el primero por fuera.
fn cadena_de_textos(textos: &[String]) -> Option<Caja> {
    let (primero, resto) = textos.split_first()?;
    Some(Box::new(Capa {
        texto: primero.clone(),
        dentro: cadena_de_textos(resto),
    }))
}

// --- classify_chain ---------------------------------------------------------

/// Un eslabón de la cadena de un error de red.
#[derive(Debug, Clone)]
enum Eslabon {
    /// Error de rustls y la causa que le toca fuera de la preparación del cliente.
    Rustls(rustls::Error, &'static str),
    /// `io::Error` de ese tipo; con `true` envuelve al siguiente eslabón.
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

fn eslabon() -> impl Strategy<Value = Eslabon> {
    prop_oneof![
        2 => tls(),
        3 => (prop::sample::select(KINDS), any::<bool>()).prop_map(|(k, d)| Eslabon::Io(k, d)),
        3 => weird_string()
            .prop_filter("«dns error» tiene su propiedad", |t| t != "dns error")
            .prop_map(Eslabon::Texto),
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

/// Qué causa debe dar la cadena: la del primer eslabón que decide; un
/// `io::Error` sin interior corta la cadena.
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

    /// Para cualquier cadena de errores (rustls, `io::Error` de cualquier
    /// tipo con o sin interior, textos) la causa es la del primer eslabón que
    /// decide; TLS y certificados son permanentes (no se reintentan) y las
    /// de conexión no. Nunca entra en pánico.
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

    /// Un «dns error» al fondo de cualquier número de capas de texto es DNS.
    #[test]
    fn dns_al_fondo_de_las_capas(capas in prop::collection::vec(weird_string(), 0..5)) {
        let mut textos = capas;
        textos.push("dns error".into());
        let cadena = cadena_de_textos(&textos).unwrap();
        prop_assert_eq!(classify_chain(&*cadena, false), Some(NetCause::Dns));
    }

    // --- chain_detail -------------------------------------------------------

    /// El detalle lleva el texto de cada eslabón, sin repetir los que ya
    /// salieron ni los vacíos.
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

    /// Con textos distintos y que no se contienen, el detalle es la cadena
    /// entera unida con «: », en orden.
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

    /// `Error::detail()` de un error de disco baja por todos los `io::Error`
    /// envueltos: lleva el texto de cada eslabón.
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

    /// Para cualquier estado, la causa es la documentada, el mensaje lleva el
    /// estado (y el host si hay causa) y el detalle es «HTTP <estado> en <url>».
    #[test]
    fn estados_http(
        status in prop_oneof![any::<u16>(), 400u16..600, prop::sample::select(&[401u16, 403, 404, 429, 500, 503][..])],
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
            404 => Some("not_found"),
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
            prop_assert_eq!(&msg, &format!("HTTP {status} en {url}"));
        }
        prop_assert_eq!(e.detail(), format!("HTTP {status} en {url}"));
    }
}

// --- Errores de disco ---------------------------------------------------------

/// Causa de E/S por el tipo (tabla de `docs/cli-json.md`).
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

/// Causa de E/S por el código del sistema.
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

/// Un error de E/S sin envolver: por tipo o por código del sistema.
fn io_base() -> impl Strategy<Value = io::Error> {
    prop_oneof![
        prop::sample::select(KINDS).prop_map(io::Error::from),
        (0i32..200).prop_map(io::Error::from_raw_os_error),
        (prop::sample::select(KINDS), "[a-z ]{0,12}").prop_map(|(k, t)| io::Error::new(k, t)),
    ]
}

/// Capas de `io::Error` que no dicen nada por sí mismas (tar, zip…).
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

    /// Para todo tipo de error de E/S o código del sistema (0..200), con 0 a
    /// 3 capas de `io::Error` alrededor: sin pánico; la causa es la que dice
    /// el tipo o, si no, el código, y envolver no la cambia; el mensaje lleva
    /// la ruta (o «(ruta desconocida)»); sin causa conserva el texto del
    /// origen. «Demasiado grande» y «disco lleno» no se confunden: cada tipo
    /// o código da una sola causa.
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
            prop_assert!(msg.contains("(ruta desconocida)"), "{msg}");
        } else {
            prop_assert!(msg.contains(&PathBuf::from(&ruta).display().to_string()), "{msg}");
        }
        if esperada.is_none() {
            prop_assert!(msg.contains("error de E/S"), "{msg}");
            prop_assert!(msg.contains(&texto_origen), "{msg}");
        } else {
            prop_assert!(!msg.contains("error de E/S"), "{msg}");
            prop_assert!(!msg.contains("os error"), "{msg}");
        }
        prop_assert!(e.detail().contains(&texto_origen), "{}", e.detail());
    }
}

/// Las causas que da el código son exactamente las de la tabla de
/// `docs/cli-json.md`, ni una más ni una menos.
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
        if let Some(c) = http_cause(status) {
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
    assert_eq!(en_codigo, documentadas);
}
