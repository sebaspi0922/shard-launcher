//! Common core error. Each variant has a stable `kind` that the UI uses to translate the
//! message and Doctor to react. `cause` refines the `kind` (why the network failed, what
//! the server said, why it could not be written) and `detail` gives the technical chain.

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

    /// A program that Shard ran lost the connection: there is no `reqwest::Error`. Same `kind` as
    /// `Network`.
    #[error("{0}")]
    ProgramNetwork(String),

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

    /// No source could give a Java that is missing.
    #[error(
        "Java {major} could not be downloaded: none of its sources worked ({}). Try again in a while, or install Java {major} yourself and Shard will use it",
        failures.iter().map(|(source, _)| *source).collect::<Vec<_>>().join(", ")
    )]
    JavaDownloadFailed {
        major: u32,
        /// Each source, in the order they were tried, and what happened with it.
        failures: Vec<(&'static str, String)>,
    },

    #[error(
        "a game is already running (run `shard settings set allow-multiple-games true` to launch another)"
    )]
    GameAlreadyRunning,

    /// Copies, worlds or deleting: the game must be closed.
    #[error("instance {0} has the game running: close it before continuing")]
    InstanceRunning(String),

    #[error("instance {0} does not exist")]
    InstanceNotFound(String),

    /// `launch --edition` with no instance of that edition. Same `kind` as `InstanceNotFound`.
    #[error(
        "No {0} instances. Create one with `shard instance create <name> --edition {0}{mc}`.",
        mc = if *.0 == "java" { " --mc <version>" } else { "" }
    )]
    NoInstanceOfEdition(&'static str),

    #[error("'{query}' is ambiguous: it could be {}; use the id", candidates.join(", "))]
    AmbiguousInstance {
        query: String,
        /// Ids of the instances that match.
        candidates: Vec<String>,
    },

    /// Creating or importing an instance whose id differs only in capitalization from the name
    /// of a folder in `instances` (with an instance or without one): on Windows and macOS they
    /// would be the same folder.
    #[error(
        "{existing} already exists in instances and differs from {id} only in letter case: on \
         Windows and macOS they would be the same name; use another name or rename {existing}"
    )]
    InstanceIdCaseConflict {
        /// The id that was going to be used.
        id: String,
        /// The name already in `instances` (almost always a folder; it may be a file).
        existing: String,
    },

    /// Only one import at a time in a data folder.
    #[error("another import is running in this data folder: wait for it to finish and try again")]
    ImportRunning,

    /// Empty: no account was asked for and none is active.
    #[error("{}", account_not_found(.0))]
    AccountNotFound(String),

    #[error("the CurseForge API key is missing: save it with `shard settings set-curseforge-key`")]
    CurseForgeKeyMissing,

    #[error("update rejected: {0}")]
    UpdateRejected(String),

    #[error("{0}")]
    InvalidInput(String),

    /// The instance changed after the plan that was shown: applying it would do something else.
    #[error("{0} changed since the plan was made: look at the new plan before upgrading")]
    UpgradeChanged(String),

    /// What was going to be added or renamed would take the name of another one. Same `kind` as
    /// `InvalidInput`.
    #[error("{0}")]
    AlreadyExists(String),

    #[error("the signature of {what} is not valid: not installed")]
    SignatureInvalid { what: String },

    #[error("incompatible Horizon build: {0}")]
    HorizonIncompatible(String),

    #[error("horizon-prepare failed: {0}")]
    HorizonPrepareFailed(String),

    /// e4mc does not publish a build for that loader and that Minecraft version, or a dependency
    /// that its build requires does not have one (`dependency`, Modrinth id).
    #[error("{}", match dependency {
        None => format!("e4mc has no build for {loader} {mc}"),
        Some(d) => format!("e4mc needs {d}, which has no build for {loader} {mc}"),
    })]
    LanUnsupported {
        loader: String,
        mc: String,
        dependency: Option<String>,
    },

    /// A friend's code that does not lead to a world (`lan::Invite`).
    #[error(transparent)]
    Invite(#[from] crate::lan::InviteError),

    /// Own server (`hosting`) that does not exist.
    #[error("hosted server {0} does not exist")]
    ServerNotFound(String),

    /// Turning on an own server without the EULA accepted by the person in Shard. Neither the
    /// CLI without a terminal nor the MCP can accept it: the person is asked.
    #[error(
        "The user must accept the Minecraft EULA in Shard before server {0} can start: they run `shard host eula {0}` in a terminal"
    )]
    ConsentRequired(String),

    #[error("server {0} is already running")]
    ServerRunning(String),

    #[error("server {0} is not running")]
    ServerNotRunning(String),
}

impl Error {
    /// Stable identifier of the error type.
    pub fn kind(&self) -> &'static str {
        match self {
            Error::Io { .. } => "io",
            Error::Json { .. } => "json",
            Error::Network(_) | Error::ProgramNetwork(_) => "network",
            Error::HttpStatus { .. } => "http_status",
            Error::Offline { .. } => "offline",
            Error::InvalidPath(_) => "invalid_path",
            Error::Secrets(_) => "secrets",
            Error::Auth(e) => e.kind(),
            Error::HashMismatch { .. } => "hash_mismatch",
            Error::VersionNotFound(_) => "version_not_found",
            Error::JavaRequired { .. } => "java_required",
            Error::JavaDownloadFailed { .. } => "java_download_failed",
            Error::GameAlreadyRunning => "game_already_running",
            Error::InstanceRunning(_) => "instance_running",
            Error::InstanceNotFound(_) | Error::NoInstanceOfEdition(_) => "instance_not_found",
            Error::AmbiguousInstance { .. } => "ambiguous_instance",
            Error::InstanceIdCaseConflict { .. } => "instance_id_case_conflict",
            Error::ImportRunning => "import_running",
            Error::AccountNotFound(_) => "account_not_found",
            Error::CurseForgeKeyMissing => "curseforge_key_missing",
            Error::UpdateRejected(_) => "update_rejected",
            Error::InvalidInput(_) | Error::AlreadyExists(_) => "invalid_input",
            Error::UpgradeChanged(_) => "upgrade_changed",
            Error::SignatureInvalid { .. } => "signature_invalid",
            Error::HorizonIncompatible(_) => "horizon_incompatible",
            Error::HorizonPrepareFailed(_) => "horizon_prepare_failed",
            Error::LanUnsupported { .. } => "lan_unsupported",
            Error::Invite(e) => e.kind(),
            Error::ServerNotFound(_) => "server_not_found",
            Error::ConsentRequired(_) => "consent_required",
            Error::ServerRunning(_) => "server_running",
            Error::ServerNotRunning(_) => "server_not_running",
        }
    }

    /// Stable, optional subcause within the `kind` (docs/cli-json.md): `None` if it is not
    /// recognized. The network and HTTP causes do not overlap; the I/O one `not_found` does
    /// coincide with the HTTP one, but with another `kind`.
    pub fn cause(&self) -> Option<&'static str> {
        match self {
            Error::Network(e) => classify_net(e).map(NetCause::as_str),
            Error::ProgramNetwork(_) => Some(NetCause::Interrupted.as_str()),
            Error::HttpStatus { status, url } => http_cause(*status, url),
            Error::Io { source, .. } => classify_io(source).map(IoCause::as_str),
            Error::AlreadyExists(_) => Some("already_exists"),
            _ => None,
        }
    }

    /// The complete technical chain (with the causes underneath), for `-v`, the JSON and the
    /// UI's detail.
    pub fn detail(&self) -> String {
        match self {
            Error::Network(e) => chain_detail(e),
            Error::HttpStatus { status, url } => format!("HTTP {status} at {url}"),
            Error::JavaDownloadFailed { major, failures } => {
                let each: Vec<_> = failures
                    .iter()
                    .map(|(s, why)| format!("{s}: {why}"))
                    .collect();
                format!("Java {major}: {}", each.join("; "))
            }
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

/// Why a request failed, according to its error chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NetCause {
    /// No root certificate was loaded: the client cannot use HTTPS.
    NoCaCerts,
    /// Expired or not yet valid certificate: it is usually the system clock.
    TlsCertTime,
    /// Certificate that is not trusted (a proxy that inspects HTTPS…).
    TlsCertUntrusted,
    Tls,
    Dns,
    Timeout,
    Connect,
    /// The response was cut off halfway.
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

    /// Retrying does not fix it: certificates, TLS or the client itself.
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
    // reqwest also marks as "decode" the JSON that does not fit the type of `Response::json()`:
    // that is not a cut-off and retrying does not fix it.
    let json = chain(e).any(|l| l.is::<serde_json::Error>());
    if e.is_body() || (e.is_decode() && !json) {
        Some(NetCause::Interrupted)
    } else if e.is_connect() {
        Some(NetCause::Connect)
    } else {
        None
    }
}

/// Walks the chain looking for a rustls error, a connection `io::Error` or hyper-util's
/// "dns error" (it does not expose the type). `builder`: the error comes from preparing the
/// client, where a rustls `General` means there are no certificates.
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

/// The `source()` chain. `io::Error::source()` skips the error it wraps, so there it descends
/// through `get_ref()`.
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

/// The chain's texts joined with ": ", without repeating what was already said.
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
            // The reason is set by the policy of `net::build_client`.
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

fn http_cause(status: u16, url: &str) -> Option<&'static str> {
    match status {
        // Shard only asks GitHub's API for public lists: a 403 there is its request limit.
        403 if url.starts_with("https://api.github.com/") => Some("rate_limited"),
        500..=599 => Some("server_error"),
        429 => Some("rate_limited"),
        401 | 403 => Some("forbidden"),
        404 | 410 => Some("not_found"),
        _ => None,
    }
}

fn http_message(status: u16, url: &str) -> String {
    let parsed = url::Url::parse(url).ok();
    let host = parsed
        .as_ref()
        .and_then(|u| u.host_str())
        .unwrap_or("the server");
    match http_cause(status, url) {
        Some("server_error") => {
            format!("server {host} is failing right now (HTTP {status}): try again later")
        }
        Some("rate_limited") => {
            format!("{host} asks you to wait (too many requests, HTTP {status}): try again later")
        }
        Some("forbidden") => format!(
            "{host} denied access (HTTP {status}) to {url}: if it uses your account, sign out and back in; otherwise the resource may no longer be available"
        ),
        Some("not_found") => format!("{url} does not exist on the server (HTTP {status})"),
        _ => format!("HTTP {status} at {url}"),
    }
}

/// Why a disk operation failed.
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

/// By the error's kind and, if it does not say, by the system code. It descends through the
/// wrapped `io::Error` values (tar, zip…), which sometimes change the kind.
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

/// Fallback in case the kind was not recognized; the codes change per system.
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

fn account_not_found(query: &str) -> String {
    if query.is_empty() {
        "no account is selected: add one with `shard account login` or `shard account add-offline \
         <name>`"
            .into()
    } else {
        format!("account {query} does not exist")
    }
}

/// Neutral: it is not known whether the operation was reading or writing, nor whether `path`
/// is the path that failed or the source (e.g. the file being extracted), nor whether it is in
/// the data folder; the system text goes in `detail()`.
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

    /// How a certificate error arrives from hyper-rustls: an io::Error that wraps another that
    /// wraps the rustls one.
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
        // Outside client preparation it is just another TLS error.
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
        // A repeated link (io::Error shows its own) does not appear twice.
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
        // With no known cause, the usual text.
        assert_eq!(
            e(418).to_string(),
            "HTTP 418 at https://api.modrinth.com/v2/x"
        );
    }

    /// GitHub's API also says 403 when the request limit runs out: it passes by itself.
    #[test]
    fn the_request_limit_of_github_is_not_a_refusal() {
        for url in [
            crate::horizon::release::DEFAULT_RELEASES_URL,
            crate::bedrock::bol::LATEST_RELEASE_URL,
            crate::update::RELEASES_URL,
        ] {
            let url = url.to_owned();
            let e = Error::HttpStatus { status: 403, url };
            assert_eq!(e.cause(), Some("rate_limited"));
            assert!(e.to_string().contains("too many requests"), "{e}");
        }
    }

    fn io_err(source: io::Error) -> Error {
        Error::io("/datos/shard/instances", source)
    }

    /// The codes are Linux's (on macOS EDQUOT is different).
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
            // The system text stays in the detail.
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
        // Wrapped by another library (tar, zip…) with another kind.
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
        // It is not known whether it was reading or writing.
        let permiso = msg(K::PermissionDenied);
        assert!(permiso.contains("read or write"), "{permiso}");
        // Without CLI advice: the path may not be in the data folder and the UI shows the same
        // text.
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

    /// A real permission: a folder at 500 does not let anything be created inside.
    #[cfg(unix)]
    #[test]
    fn e_s_permiso_real() {
        use std::os::unix::fs::PermissionsExt;
        // root skips permissions.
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
