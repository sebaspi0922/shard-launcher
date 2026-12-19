//! Error común del núcleo. Cada variante tiene un `kind` estable que la UI usa
//! para traducir el mensaje y Doctor para reaccionar. `cause` afina el `kind`
//! (por qué falló la red, qué dijo el servidor, por qué no se pudo escribir) y
//! `detail` da la cadena técnica.

use std::error::Error as StdError;
use std::path::PathBuf;

use crate::auth::AuthError;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", io_message(path, source))]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid JSON in {context}: {source}")]
    Json {
        context: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("{}", net_message(.0))]
    Network(#[from] reqwest::Error),

    #[error("{}", http_message(*.status, .url))]
    HttpStatus { status: u16, url: String },

    #[error("offline and no cached copy of {url}")]
    Offline { url: String },

    #[error("invalid path: {0}")]
    InvalidPath(String),

    #[error("secret store: {0}")]
    Secrets(String),

    #[error(transparent)]
    Auth(#[from] AuthError),

    #[error("the file downloaded from {url} does not match (expected {expected}, got {actual})")]
    HashMismatch {
        url: String,
        expected: String,
        actual: String,
    },

    #[error("version {0} does not exist")]
    VersionNotFound(String),

    #[error("Java {major} is required: install it with `shard java install {major}`")]
    JavaRequired { major: u32 },

    #[error(
        "a game is already running (run `shard settings set allow-multiple-games true` to launch another)"
    )]
    GameAlreadyRunning,

    /// Copias, mundos o borrar: hace falta el juego cerrado.
    #[error("instance {0} has the game running: close it before continuing")]
    InstanceRunning(String),

    #[error("instance {0} does not exist")]
    InstanceNotFound(String),

    /// `launch --edition` sin ninguna instancia de esa edición. Mismo `kind` que
    /// `InstanceNotFound`.
    #[error("No {0} instances. Create one with `shard instance create <name> --edition {0}`.")]
    NoInstanceOfEdition(&'static str),

    #[error("'{query}' is ambiguous: it could be {}; use the id", candidates.join(", "))]
    AmbiguousInstance {
        query: String,
        /// Ids de las instancias que encajan.
        candidates: Vec<String>,
    },

    /// Crear o importar una instancia cuyo id solo se diferencia en mayúsculas del nombre
    /// de una carpeta de `instances` (con instancia o sin ella): en Windows y macOS serían
    /// la misma carpeta.
    #[error(
        "{existing} already exists in instances and differs from {id} only in letter case: on \
         Windows and macOS they would be the same name; use another name or rename {existing}"
    )]
    InstanceIdCaseConflict {
        /// El id que se iba a usar.
        id: String,
        /// El nombre que ya está en `instances` (casi siempre una carpeta; puede ser un archivo).
        existing: String,
    },

    #[error("account {0} does not exist")]
    AccountNotFound(String),

    #[error("the CurseForge API key is missing: save it with `shard settings set-curseforge-key`")]
    CurseForgeKeyMissing,

    #[error("update rejected: {0}")]
    UpdateRejected(String),

    #[error("{0}")]
    InvalidInput(String),

    #[error("the signature of {what} is not valid: not installed")]
    SignatureInvalid { what: String },

    #[error("incompatible Horizon build: {0}")]
    HorizonIncompatible(String),

    #[error("horizon-prepare failed: {0}")]
    HorizonPrepareFailed(String),

    /// e4mc no publica build para ese loader y esa versión de Minecraft, o no la tiene una
    /// dependencia que su build exige (`dependency`, id de Modrinth).
    #[error("{}", match dependency {
        None => format!("e4mc has no build for {loader} {mc}"),
        Some(d) => format!("e4mc needs {d}, which has no build for {loader} {mc}"),
    })]
    LanUnsupported {
        loader: String,
        mc: String,
        dependency: Option<String>,
    },
    /// Servidor propio (`hosting`) que no existe.
    #[error("hosted server {0} does not exist")]
    ServerNotFound(String),

    /// Prender un servidor propio sin el EULA aceptado por la persona en Shard.
    /// Ni la CLI sin terminal ni el MCP pueden aceptarlo: se pide a la persona.
    #[error("The user must accept the Minecraft EULA in Shard before server {0} can start")]
    ConsentRequired(String),

    #[error("server {0} is already running")]
    ServerRunning(String),

    #[error("server {0} is not running")]
    ServerNotRunning(String),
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
            Error::InstanceNotFound(_) | Error::NoInstanceOfEdition(_) => "instance_not_found",
            Error::AmbiguousInstance { .. } => "ambiguous_instance",
            Error::InstanceIdCaseConflict { .. } => "instance_id_case_conflict",
            Error::AccountNotFound(_) => "account_not_found",
            Error::CurseForgeKeyMissing => "curseforge_key_missing",
            Error::UpdateRejected(_) => "update_rejected",
            Error::InvalidInput(_) => "invalid_input",
            Error::SignatureInvalid { .. } => "signature_invalid",
            Error::HorizonIncompatible(_) => "horizon_incompatible",
            Error::HorizonPrepareFailed(_) => "horizon_prepare_failed",
            Error::LanUnsupported { .. } => "lan_unsupported",
            Error::ServerNotFound(_) => "server_not_found",
            Error::ConsentRequired(_) => "consent_required",
            Error::ServerRunning(_) => "server_running",
            Error::ServerNotRunning(_) => "server_not_running",
        }
    }

    /// Subcausa estable y opcional dentro del `kind` (docs/cli-json.md):
    /// `None` si no se reconoce. Las causas de red e HTTP no se solapan; la
    /// de E/S `not_found` sí coincide con la de HTTP, pero con otro `kind`.
    pub fn cause(&self) -> Option<&'static str> {
        match self {
            Error::Network(e) => classify_net(e).map(NetCause::as_str),
            Error::HttpStatus { status, .. } => http_cause(*status),
            Error::Io { source, .. } => classify_io(source).map(IoCause::as_str),
            _ => None,
        }
    }

    /// La cadena técnica completa (con las causas de debajo), para `-v`, el
    /// JSON y el detalle de la UI.
    pub fn detail(&self) -> String {
        match self {
            Error::Network(e) => chain_detail(e),
            Error::HttpStatus { status, url } => format!("HTTP {status} at {url}"),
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
            NetCause::NoCaCerts
                | NetCause::TlsCertTime
                | NetCause::TlsCertUntrusted
                | NetCause::Tls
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
fn chain<'a>(
    e: &'a (dyn StdError + 'static),
) -> impl Iterator<Item = &'a (dyn StdError + 'static)> {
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
    let host = e.url().and_then(|u| u.host_str()).unwrap_or("the server");
    let Some(cause) = classify_net(e) else {
        if e.is_redirect() {
            // El motivo lo pone la política de `net::build_client`.
            let motivo = e.source().map(ToString::to_string).unwrap_or_default();
            return format!("redirect not followed: {motivo}");
        }
        if e.is_builder() {
            return format!("could not set up the HTTP client: {}", chain_detail(e));
        }
        return format!("network error: {e}");
    };
    match cause {
        NetCause::NoCaCerts => format!(
            "could not load the system certificates, so HTTPS is unavailable: {}",
            if cfg!(target_os = "linux") {
                "install the ca-certificates package (or point SSL_CERT_FILE at a certificate file)"
            } else {
                "check the system root certificates"
            }
        ),
        NetCause::TlsCertTime => format!(
            "the certificate of {host} is not valid for the current date: check the system date and time"
        ),
        NetCause::TlsCertUntrusted => format!(
            "the certificate of {host} is not trusted: if a proxy or antivirus inspects HTTPS, add its certificate to the system; otherwise update the system certificates"
        ),
        NetCause::Tls => format!(
            "the secure connection (TLS) to {host} failed: check that no proxy or firewall is intercepting HTTPS"
        ),
        NetCause::Dns => format!(
            "could not resolve {host} (DNS): check your internet connection and DNS, or use --offline to work from the cache"
        ),
        NetCause::Timeout => {
            format!("{host} took too long to respond: try again in a while (or use --offline)")
        }
        NetCause::Connect => format!(
            "could not connect to {host}: check your internet connection, firewall or proxy (or use --offline)"
        ),
        NetCause::Interrupted => {
            format!("the download from {host} was cut off: try again")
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
        .unwrap_or("the server");
    match http_cause(status) {
        Some("server_error") => {
            format!("server {host} is failing right now (HTTP {status}): try again later")
        }
        Some("rate_limited") => format!(
            "{host} asks you to wait (too many requests, HTTP {status}): try again in a minute"
        ),
        Some("forbidden") => format!(
            "{host} denied access (HTTP {status}) to {url}: if it uses your account, sign out and back in; otherwise the resource may no longer be available"
        ),
        Some("not_found") => format!("{url} does not exist on the server (HTTP {status})"),
        _ => format!("HTTP {status} at {url}"),
    }
}

/// Por qué falló una operación de disco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IoCause {
    DiskFull,
    Quota,
    FileTooLarge,
    PermissionDenied,
    ReadOnly,
    NotFound,
}

impl IoCause {
    fn as_str(self) -> &'static str {
        match self {
            IoCause::DiskFull => "disk_full",
            IoCause::Quota => "quota",
            IoCause::FileTooLarge => "file_too_large",
            IoCause::PermissionDenied => "permission_denied",
            IoCause::ReadOnly => "read_only",
            IoCause::NotFound => "not_found",
        }
    }
}

/// Por el tipo del error y, si no lo dice, por el código del sistema. Baja
/// por los `io::Error` envueltos (tar, zip…), que a veces cambian el tipo.
fn classify_io(e: &std::io::Error) -> Option<IoCause> {
    use std::io::ErrorKind as K;
    let mut link = Some(e);
    while let Some(io) = link {
        let cause = match io.kind() {
            K::StorageFull => Some(IoCause::DiskFull),
            K::QuotaExceeded => Some(IoCause::Quota),
            K::FileTooLarge => Some(IoCause::FileTooLarge),
            K::PermissionDenied => Some(IoCause::PermissionDenied),
            K::ReadOnlyFilesystem => Some(IoCause::ReadOnly),
            K::NotFound => Some(IoCause::NotFound),
            _ => io.raw_os_error().and_then(os_cause),
        };
        if cause.is_some() {
            return cause;
        }
        link = io.get_ref().and_then(|inner| inner.downcast_ref());
    }
    None
}

/// Respaldo por si el tipo no se reconoció; los códigos cambian por sistema.
#[cfg(unix)]
fn os_cause(code: i32) -> Option<IoCause> {
    match code {
        libc::ENOSPC => Some(IoCause::DiskFull),
        libc::EDQUOT => Some(IoCause::Quota),
        libc::EFBIG => Some(IoCause::FileTooLarge),
        libc::EACCES | libc::EPERM => Some(IoCause::PermissionDenied),
        libc::EROFS => Some(IoCause::ReadOnly),
        libc::ENOENT => Some(IoCause::NotFound),
        _ => None,
    }
}

#[cfg(windows)]
fn os_cause(code: i32) -> Option<IoCause> {
    // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL, ERROR_DISK_QUOTA_EXCEEDED,
    // ERROR_FILE_TOO_LARGE, ERROR_ACCESS_DENIED, ERROR_WRITE_PROTECT,
    // ERROR_FILE_NOT_FOUND y ERROR_PATH_NOT_FOUND.
    match code {
        39 | 112 => Some(IoCause::DiskFull),
        1295 => Some(IoCause::Quota),
        223 => Some(IoCause::FileTooLarge),
        5 => Some(IoCause::PermissionDenied),
        19 => Some(IoCause::ReadOnly),
        2 | 3 => Some(IoCause::NotFound),
        _ => None,
    }
}

#[cfg(not(any(unix, windows)))]
fn os_cause(_code: i32) -> Option<IoCause> {
    None
}

/// Neutro: no se sabe si la operación leía o escribía, ni si `path` es la
/// ruta que falló o el origen (p. ej. el archivo que se extraía), ni si está
/// en la carpeta de datos; el texto del sistema va en `detail()`.
fn io_message(path: &std::path::Path, source: &std::io::Error) -> String {
    let path = if path.as_os_str().is_empty() {
        "(unknown path)".to_string()
    } else {
        path.display().to_string()
    };
    match classify_io(source) {
        Some(IoCause::DiskFull) => {
            format!("no space left on the disk ({path}): free some space and try again")
        }
        Some(IoCause::Quota) => format!(
            "disk quota exceeded ({path}): free space or ask for more quota, then try again"
        ),
        Some(IoCause::FileTooLarge) => format!(
            "a file is too large for the disk at {path} (FAT32, for example, does not allow files over 4 GiB): use another disk"
        ),
        Some(IoCause::PermissionDenied) => {
            format!("no permission to read or write {path}: check its permissions")
        }
        Some(IoCause::ReadOnly) => format!(
            "{path} is on a read-only disk: remount it with write access or use another disk"
        ),
        Some(IoCause::NotFound) => format!("{path} does not exist: check the path"),
        None => format!("I/O error at {path}: {source}"),
    }
}

#[cfg(test)]
mod props;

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
            assert_eq!(
                e(status).detail(),
                format!("HTTP {status} at https://api.modrinth.com/v2/x")
            );
        }
        assert!(
            e(503).to_string().contains("api.modrinth.com"),
            "{}",
            e(503)
        );
        assert!(e(503).to_string().contains("try again later"), "{}", e(503));
        assert!(
            e(404).to_string().contains("https://api.modrinth.com/v2/x"),
            "{}",
            e(404)
        );
        // Sin causa conocida, el texto de siempre.
        assert_eq!(
            e(418).to_string(),
            "HTTP 418 at https://api.modrinth.com/v2/x"
        );
    }

    fn io_err(source: io::Error) -> Error {
        Error::io("/datos/shard/instances", source)
    }

    /// Los códigos son los de Linux (en macOS EDQUOT es otro).
    #[cfg(target_os = "linux")]
    #[test]
    fn e_s_por_codigo_del_sistema() {
        let casos: &[(i32, &str, &str)] = &[
            (28, "disk_full", "free some space"),
            (122, "quota", "quota"),
            (27, "file_too_large", "too large"),
            (13, "permission_denied", "permission"),
            (30, "read_only", "read-only"),
            (2, "not_found", "does not exist"),
        ];
        for &(code, cause, texto) in casos {
            let e = io_err(io::Error::from_raw_os_error(code));
            assert_eq!(e.kind(), "io");
            assert_eq!(e.cause(), Some(cause), "código {code}");
            let msg = e.to_string();
            assert!(msg.contains("/datos/shard/instances"), "{msg}");
            assert!(msg.contains(texto), "{msg}");
            assert!(!msg.contains("os error"), "{msg}");
            // El texto del sistema queda en el detalle.
            assert!(
                e.detail().contains(&format!("os error {code}")),
                "{}",
                e.detail()
            );
        }
    }

    #[test]
    fn e_s_por_tipo() {
        use io::ErrorKind as K;
        let casos = [
            (K::StorageFull, "disk_full"),
            (K::QuotaExceeded, "quota"),
            (K::FileTooLarge, "file_too_large"),
            (K::PermissionDenied, "permission_denied"),
            (K::ReadOnlyFilesystem, "read_only"),
            (K::NotFound, "not_found"),
        ];
        for (kind, cause) in casos {
            let e = io_err(io::Error::from(kind));
            assert_eq!(e.cause(), Some(cause), "{kind:?}");
            assert!(e.to_string().contains("/datos/shard/instances"), "{e}");
        }
        // Envuelto por otra biblioteca (tar, zip…) con otro tipo.
        let e = io_err(io::Error::other(io::Error::from(K::StorageFull)));
        assert_eq!(e.cause(), Some("disk_full"));
    }

    #[test]
    fn e_s_mensajes() {
        use io::ErrorKind as K;
        let msg = |k| io_err(io::Error::from(k)).to_string();
        assert_eq!(
            msg(K::StorageFull),
            "no space left on the disk (/datos/shard/instances): free some space and try again"
        );
        // No se sabe si se leía o se escribía.
        let permiso = msg(K::PermissionDenied);
        assert!(permiso.contains("read or write"), "{permiso}");
        // Sin consejos del CLI: la ruta puede no ser de la carpeta de datos
        // y la UI muestra el mismo texto.
        assert!(!permiso.contains("--data-dir"), "{permiso}");
        let ro = msg(K::ReadOnlyFilesystem);
        assert!(
            ro.contains("read-only") && ro.contains("write access"),
            "{ro}"
        );
    }

    #[test]
    fn e_s_sin_causa_conocida_conserva_el_texto() {
        let e = io_err(io::Error::other("task interrupted"));
        assert_eq!(e.cause(), None);
        assert_eq!(
            e.to_string(),
            "I/O error at /datos/shard/instances: task interrupted"
        );
    }

    #[test]
    fn e_s_sin_ruta() {
        let e = Error::io("", io::Error::from(io::ErrorKind::StorageFull));
        let msg = e.to_string();
        assert!(!msg.contains("write :"), "{msg}");
        assert!(msg.contains("free some space"), "{msg}");
    }

    /// Permiso de verdad: una carpeta en 500 no deja crear nada dentro.
    #[cfg(unix)]
    #[test]
    fn e_s_permiso_real() {
        use std::os::unix::fs::PermissionsExt;
        // root se salta los permisos.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let dest = dir.path().join("instances");
        let e = std::fs::create_dir(&dest)
            .map_err(|e| Error::io(&dest, e))
            .unwrap_err();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(e.cause(), Some("permission_denied"));
        assert!(e.to_string().starts_with("no permission"), "{e}");
        assert!(e.to_string().contains(&dest.display().to_string()), "{e}");
    }

    #[test]
    fn otros_errores_sin_causa_y_con_detalle() {
        let e = Error::InstanceNotFound("x".into());
        assert_eq!(e.cause(), None);
        assert_eq!(e.detail(), e.to_string());
    }
}
