//! Error común del núcleo. Cada variante tiene un `kind` estable que la UI usa
//! para traducir el mensaje y Doctor para reaccionar. `cause` afina el `kind`
//! (por qué falló la red, qué dijo el servidor) y `detail` da la cadena técnica.

use std::error::Error as StdError;
use std::path::PathBuf;

use crate::auth::AuthError;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("error de E/S en {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON inválido en {context}: {source}")]
    Json {
        context: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("{}", net_message(.0))]
    Network(#[from] reqwest::Error),

    #[error("{}", http_message(*.status, .url))]
    HttpStatus { status: u16, url: String },

    #[error("sin conexión y sin copia en caché de {url}")]
    Offline { url: String },

    #[error("ruta no válida: {0}")]
    InvalidPath(String),

    #[error("almacén de secretos: {0}")]
    Secrets(String),

    #[error(transparent)]
    Auth(#[from] AuthError),

    #[error("el archivo descargado de {url} no coincide (esperado {expected}, obtenido {actual})")]
    HashMismatch {
        url: String,
        expected: String,
        actual: String,
    },

    #[error("la versión {0} no existe")]
    VersionNotFound(String),

    #[error("hace falta Java {major}: instálala con `shard java install {major}`")]
    JavaRequired { major: u32 },

    #[error("ya hay una partida en marcha (activa «permitir varias partidas» para lanzar otra)")]
    GameAlreadyRunning,

    /// Copias, mundos o borrar: hace falta el juego cerrado.
    #[error("la instancia {0} tiene el juego en marcha: ciérralo antes de continuar")]
    InstanceRunning(String),

    #[error("no existe la instancia {0}")]
    InstanceNotFound(String),

    #[error("«{query}» es ambiguo: puede ser {}; usa el id", candidates.join(", "))]
    AmbiguousInstance {
        query: String,
        /// Ids de las instancias que encajan.
        candidates: Vec<String>,
    },

    #[error("no existe la cuenta {0}")]
    AccountNotFound(String),

    #[error(
        "falta la clave de API de CurseForge: guárdala con `shard settings set-curseforge-key`"
    )]
    CurseForgeKeyMissing,

    #[error("actualización rechazada: {0}")]
    UpdateRejected(String),

    #[error("{0}")]
    InvalidInput(String),

    #[error("la firma de {what} no es válida: no se instaló")]
    SignatureInvalid { what: String },

    #[error("build de Horizon no compatible: {0}")]
    HorizonIncompatible(String),

    #[error("horizon-prepare falló: {0}")]
    HorizonPrepareFailed(String),
}

impl Error {
    /// Identificador estable del tipo de error.
    pub fn kind(&self) -> &'static str {
        match self {
            Error::Io { .. } => "io",
            Error::Json { .. } => "json",
            Error::Network(_) => "network",
            Error::HttpStatus { .. } => "http_status",
            Error::Offline { .. } => "offline",
            Error::InvalidPath(_) => "invalid_path",
            Error::Secrets(_) => "secrets",
            Error::Auth(e) => e.kind(),
            Error::HashMismatch { .. } => "hash_mismatch",
            Error::VersionNotFound(_) => "version_not_found",
            Error::JavaRequired { .. } => "java_required",
            Error::GameAlreadyRunning => "game_already_running",
            Error::InstanceRunning(_) => "instance_running",
            Error::InstanceNotFound(_) => "instance_not_found",
            Error::AmbiguousInstance { .. } => "ambiguous_instance",
            Error::AccountNotFound(_) => "account_not_found",
            Error::CurseForgeKeyMissing => "curseforge_key_missing",
            Error::UpdateRejected(_) => "update_rejected",
            Error::InvalidInput(_) => "invalid_input",
            Error::SignatureInvalid { .. } => "signature_invalid",
            Error::HorizonIncompatible(_) => "horizon_incompatible",
            Error::HorizonPrepareFailed(_) => "horizon_prepare_failed",
        }
    }

    /// Subcausa estable y opcional dentro del `kind` (docs/cli-json.md):
    /// `None` si no se reconoce. Las causas de red e HTTP no se solapan.
    pub fn cause(&self) -> Option<&'static str> {
        match self {
            Error::Network(e) => classify_net(e).map(NetCause::as_str),
            Error::HttpStatus { status, .. } => http_cause(*status),
            _ => None,
        }
    }

    /// La cadena técnica completa (con las causas de debajo), para `-v`, el
    /// JSON y el detalle de la UI.
    pub fn detail(&self) -> String {
        match self {
            Error::Network(e) => chain_detail(e),
            Error::HttpStatus { status, url } => format!("HTTP {status} en {url}"),
            _ => chain_detail(self),
        }
    }

    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn json(context: impl Into<String>, source: serde_json::Error) -> Self {
        Error::Json {
            context: context.into(),
            source,
        }
    }
}

/// Por qué falló una petición, según su cadena de errores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NetCause {
    /// No se cargó ningún certificado raíz: el cliente no puede usar HTTPS.
    NoCaCerts,
    /// Certificado caducado o aún no válido: suele ser el reloj del sistema.
    TlsCertTime,
    /// Certificado que no es de confianza (proxy que inspecciona HTTPS…).
    TlsCertUntrusted,
    Tls,
    Dns,
    Timeout,
    Connect,
    /// La respuesta se cortó a medias.
    Interrupted,
}

impl NetCause {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            NetCause::NoCaCerts => "no_ca_certs",
            NetCause::TlsCertTime => "tls_cert_time",
            NetCause::TlsCertUntrusted => "tls_cert_untrusted",
            NetCause::Tls => "tls",
            NetCause::Dns => "dns",
            NetCause::Timeout => "timeout",
            NetCause::Connect => "connect",
            NetCause::Interrupted => "interrupted",
        }
    }

    /// Reintentar no lo arregla: certificados, TLS o el propio cliente.
    pub(crate) fn is_permanent(self) -> bool {
        matches!(
            self,
            NetCause::NoCaCerts | NetCause::TlsCertTime | NetCause::TlsCertUntrusted | NetCause::Tls
        )
    }
}

pub(crate) fn classify_net(e: &reqwest::Error) -> Option<NetCause> {
    if e.is_timeout() {
        return Some(NetCause::Timeout);
    }
    if let Some(cause) = classify_chain(e, e.is_builder()) {
        return Some(cause);
    }
    // reqwest también marca como «decode» el JSON que no encaja con el tipo
    // de `Response::json()`: eso no es un corte y reintentar no lo arregla.
    let json = chain(e).any(|l| l.is::<serde_json::Error>());
    if e.is_body() || (e.is_decode() && !json) {
        Some(NetCause::Interrupted)
    } else if e.is_connect() {
        Some(NetCause::Connect)
    } else {
        None
    }
}

/// Recorre la cadena buscando un error de rustls, un `io::Error` de conexión
/// o el «dns error» de hyper-util (no expone el tipo). `builder`: el error
/// viene de preparar el cliente, donde un `General` de rustls es que no hay
/// certificados.
pub(crate) fn classify_chain(e: &(dyn StdError + 'static), builder: bool) -> Option<NetCause> {
    use std::io::ErrorKind as K;
    for link in chain(e) {
        if let Some(tls) = link.downcast_ref::<rustls::Error>() {
            use rustls::CertificateError as C;
            return Some(match tls {
                rustls::Error::General(_) if builder => NetCause::NoCaCerts,
                rustls::Error::InvalidCertificate(
                    C::Expired
                    | C::ExpiredContext { .. }
                    | C::NotValidYet
                    | C::NotValidYetContext { .. },
                ) => NetCause::TlsCertTime,
                rustls::Error::InvalidCertificate(_) => NetCause::TlsCertUntrusted,
                _ => NetCause::Tls,
            });
        }
        if let Some(io) = link.downcast_ref::<std::io::Error>() {
            match io.kind() {
                K::ConnectionRefused
                | K::ConnectionReset
                | K::ConnectionAborted
                | K::NetworkUnreachable
                | K::HostUnreachable
                | K::NetworkDown => return Some(NetCause::Connect),
                K::TimedOut => return Some(NetCause::Timeout),
                _ => {}
            }
        }
        if link.to_string() == "dns error" {
            return Some(NetCause::Dns);
        }
    }
    None
}

/// La cadena de `source()`. `io::Error::source()` se salta el error que
/// envuelve, así que ahí se baja por `get_ref()`.
fn chain<'a>(e: &'a (dyn StdError + 'static)) -> impl Iterator<Item = &'a (dyn StdError + 'static)> {
    fn next<'a>(e: &'a (dyn StdError + 'static)) -> Option<&'a (dyn StdError + 'static)> {
        match e.downcast_ref::<std::io::Error>() {
            Some(io) => io.get_ref().map(|inner| inner as _),
            None => e.source(),
        }
    }
    std::iter::successors(Some(e), |e| next(*e))
}

/// Los textos de la cadena unidos con «: », sin repetir lo que ya se dijo.
fn chain_detail(e: &(dyn StdError + 'static)) -> String {
    let mut out = String::new();
    for link in chain(e) {
        let text = link.to_string();
        if text.is_empty() || out.contains(&text) {
            continue;
        }
        if !out.is_empty() {
            out.push_str(": ");
        }
        out.push_str(&text);
    }
    out
}

fn net_message(e: &reqwest::Error) -> String {
    let host = e
        .url()
        .and_then(|u| u.host_str())
        .unwrap_or("el servidor");
    let Some(cause) = classify_net(e) else {
        if e.is_builder() {
            return format!("error al preparar el cliente HTTP: {}", chain_detail(e));
        }
        return format!("error de red: {e}");
    };
    match cause {
        NetCause::NoCaCerts => format!(
            "no se pudieron cargar los certificados del sistema, así que no se puede usar HTTPS: {}",
            if cfg!(target_os = "linux") {
                "instala el paquete ca-certificates (o indica un archivo con SSL_CERT_FILE)"
            } else {
                "revisa los certificados raíz del sistema"
            }
        ),
        NetCause::TlsCertTime => format!(
            "el certificado de {host} no es válido para la fecha actual: revisa la fecha y hora del sistema"
        ),
        NetCause::TlsCertUntrusted => format!(
            "el certificado de {host} no es de confianza: si usas un proxy o antivirus que inspecciona HTTPS, añade su certificado al sistema; si no, actualiza los certificados del sistema"
        ),
        NetCause::Tls => format!(
            "falló la conexión segura (TLS) con {host}: comprueba que no haya un proxy o cortafuegos interceptando HTTPS"
        ),
        NetCause::Dns => format!(
            "no se pudo encontrar {host} (DNS): comprueba que tienes conexión a internet y que el DNS funciona, o usa --offline para trabajar con lo que hay en caché"
        ),
        NetCause::Timeout => format!(
            "{host} tardó demasiado en responder: vuelve a intentarlo en un rato (o usa --offline)"
        ),
        NetCause::Connect => format!(
            "no se pudo conectar con {host}: comprueba tu conexión a internet, el cortafuegos o el proxy (o usa --offline)"
        ),
        NetCause::Interrupted => {
            format!("la descarga desde {host} se cortó a medias: vuelve a intentarlo")
        }
    }
}

fn http_cause(status: u16) -> Option<&'static str> {
    match status {
        500..=599 => Some("server_error"),
        429 => Some("rate_limited"),
        401 | 403 => Some("forbidden"),
        404 => Some("not_found"),
        _ => None,
    }
}

fn http_message(status: u16, url: &str) -> String {
    let parsed = url::Url::parse(url).ok();
    let host = parsed
        .as_ref()
        .and_then(|u| u.host_str())
        .unwrap_or("el servidor");
    match http_cause(status) {
        Some("server_error") => {
            format!("el servidor {host} falla ahora (HTTP {status}): vuelve a intentarlo más tarde")
        }
        Some("rate_limited") => format!(
            "{host} pide esperar (demasiadas peticiones, HTTP {status}): vuelve a intentarlo en un minuto"
        ),
        Some("forbidden") => format!(
            "{host} rechazó el acceso (HTTP {status}) a {url}: si usa tu cuenta, cierra sesión y vuelve a entrar; si no, el recurso puede haber dejado de estar disponible"
        ),
        Some("not_found") => format!("no existe {url} en el servidor (HTTP {status})"),
        _ => format!("HTTP {status} en {url}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    /// Como llega un error de certificado desde hyper-rustls: un io::Error
    /// que envuelve otro que envuelve el de rustls.
    fn envuelto(e: rustls::Error) -> io::Error {
        io::Error::other(io::Error::new(io::ErrorKind::InvalidData, e))
    }

    fn causa(e: &(dyn std::error::Error + 'static), builder: bool) -> Option<&'static str> {
        classify_chain(e, builder).map(NetCause::as_str)
    }

    #[test]
    fn certificados_de_rustls() {
        use rustls::CertificateError as C;
        let caducado = envuelto(rustls::Error::InvalidCertificate(C::Expired));
        assert_eq!(causa(&caducado, false), Some("tls_cert_time"));
        let futuro = envuelto(rustls::Error::InvalidCertificate(C::NotValidYet));
        assert_eq!(causa(&futuro, false), Some("tls_cert_time"));
        let ajeno = envuelto(rustls::Error::InvalidCertificate(C::UnknownIssuer));
        assert_eq!(causa(&ajeno, false), Some("tls_cert_untrusted"));
        let otro = envuelto(rustls::Error::InvalidMessage(
            rustls::InvalidMessage::InvalidContentType,
        ));
        assert_eq!(causa(&otro, false), Some("tls"));
    }

    #[test]
    fn sin_certificados_al_preparar_el_cliente() {
        let e = rustls::Error::General("No CA certificates were loaded from the system".into());
        assert_eq!(causa(&e, true), Some("no_ca_certs"));
        // Fuera de la preparación del cliente es un error de TLS más.
        assert_eq!(causa(&e, false), Some("tls"));
    }

    #[test]
    fn errores_de_conexion_por_su_tipo() {
        let e = io::Error::from(io::ErrorKind::ConnectionRefused);
        assert_eq!(causa(&e, false), Some("connect"));
        let e = io::Error::from(io::ErrorKind::TimedOut);
        assert_eq!(causa(&e, false), Some("timeout"));
        let e = io::Error::other("cualquier cosa");
        assert_eq!(causa(&e, false), None);
    }

    #[test]
    fn el_detalle_baja_por_los_io_error_envueltos() {
        use rustls::CertificateError as C;
        let e = envuelto(rustls::Error::InvalidCertificate(C::UnknownIssuer));
        let d = chain_detail(&e);
        assert!(d.contains("UnknownIssuer"), "{d}");
        // Un eslabón repetido (io::Error muestra el suyo) no sale dos veces.
        assert_eq!(d.matches("UnknownIssuer").count(), 1, "{d}");
    }

    #[test]
    fn http_por_estado() {
        let e = |status| Error::HttpStatus {
            status,
            url: "https://api.modrinth.com/v2/x".into(),
        };
        assert_eq!(e(503).cause(), Some("server_error"));
        assert_eq!(e(429).cause(), Some("rate_limited"));
        assert_eq!(e(401).cause(), Some("forbidden"));
        assert_eq!(e(403).cause(), Some("forbidden"));
        assert_eq!(e(404).cause(), Some("not_found"));
        assert_eq!(e(418).cause(), None);
        for status in [503, 429, 403, 404, 418] {
            assert_eq!(e(status).kind(), "http_status");
            assert!(e(status).to_string().contains(&status.to_string()));
            assert_eq!(e(status).detail(), format!("HTTP {status} en https://api.modrinth.com/v2/x"));
        }
        assert!(e(503).to_string().contains("api.modrinth.com"), "{}", e(503));
        assert!(e(503).to_string().contains("más tarde"), "{}", e(503));
        assert!(e(404).to_string().contains("https://api.modrinth.com/v2/x"), "{}", e(404));
        // Sin causa conocida, el texto de siempre.
        assert_eq!(e(418).to_string(), "HTTP 418 en https://api.modrinth.com/v2/x");
    }

    #[test]
    fn otros_errores_sin_causa_y_con_detalle() {
        let e = Error::InstanceNotFound("x".into());
        assert_eq!(e.cause(), None);
        assert_eq!(e.detail(), e.to_string());
    }
}
