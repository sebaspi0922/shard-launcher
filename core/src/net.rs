//! Single HTTP client: own User-Agent, timeouts, retries with backoff and a JSON
//! cache with validation (ETag / Last-Modified) to work without a network.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use reqwest::{RequestBuilder, Response, StatusCode, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::fsutil::{now_secs, read_json, write_json_std};
use crate::{Error, Result};

pub const USER_AGENT: &str = concat!(
    "Shard/",
    env!("CARGO_PKG_VERSION"),
    " (fast, open-source Minecraft launcher)"
);

/// The most that is read into memory from a response (JSON, text, SHA-1...). Files
/// go to disk with `download`, which has its own cap.
pub(crate) const TOPE_CUERPO: u64 = 32 << 20;

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 4,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(10),
        }
    }
}

impl RetryPolicy {
    /// Wait before attempt `attempt` (1 = first retry), with jitter.
    fn delay(&self, attempt: u32) -> Duration {
        let exp = self
            .base_delay
            .saturating_mul(1 << attempt.saturating_sub(1).min(16));
        let capped = exp.min(self.max_delay);
        let jitter = capped.mul_f64(fastrand::f64() * 0.25);
        capped + jitter
    }
}

#[derive(Debug, Clone)]
pub struct Http {
    /// It is created on first use and, if that fails, it is tried again on each one:
    /// without system certificates it cannot be created, and that must not prevent what
    /// does not use the network (paths, instances, `--offline`). Shared with the clones:
    /// the first that needs it creates it for all.
    client: Arc<ClientePerezoso>,
    cache_dir: PathBuf,
    offline: bool,
    retry: RetryPolicy,
    /// Tests: hosts that can also be redirected to.
    hosts_extra: Vec<String>,
    /// Cache writes in progress (they run in the background).
    escrituras: Arc<Escrituras>,
}

/// Count of pending cache writes and a notice that they finished.
#[derive(Debug, Default)]
struct Escrituras {
    en_curso: AtomicUsize,
    acabada: tokio::sync::Notify,
}

/// The client and the lock that serializes its construction: without it, several
/// tasks asking for the client at once (`download_all` launches one per file) would
/// each build one and discard all but one.
#[derive(Debug, Default)]
struct ClientePerezoso {
    cliente: OnceLock<reqwest::Client>,
    /// The one for requests with credentials: it only follows redirects to the same origin.
    credenciales: OnceLock<reqwest::Client>,
    construccion: Mutex<()>,
    /// Tests: how many times a client was actually built.
    #[cfg(test)]
    construidos: std::sync::atomic::AtomicUsize,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheEntry {
    url: String,
    etag: Option<String>,
    last_modified: Option<String>,
    fetched_at: i64,
    body: String,
}

/// What a server says of a file so that it can be asked later whether it changed.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Validators {
    etag: Option<String>,
    last_modified: Option<String>,
}

impl Validators {
    /// `None` if the server gives none.
    pub(crate) fn of(resp: &Response) -> Option<Self> {
        let etag = header_string(resp, header::ETAG);
        let last_modified = header_string(resp, header::LAST_MODIFIED);
        (etag.is_some() || last_modified.is_some()).then_some(Self {
            etag,
            last_modified,
        })
    }
}

impl Http {
    /// It neither fails nor touches the network: the client (which loads the
    /// certificates) is created on the first `client()`, so what does not use the network
    /// (paths, instances, `--offline`) does not pay for it.
    pub fn new(cache_dir: PathBuf, offline: bool) -> Self {
        Self {
            client: Arc::default(),
            cache_dir,
            offline,
            retry: RetryPolicy::default(),
            hosts_extra: Vec::new(),
            escrituras: Arc::default(),
        }
    }

    /// Tests: uses this client (short timeouts, another DNS resolver...).
    #[cfg(test)]
    pub(crate) fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = Arc::new(ClientePerezoso {
            cliente: OnceLock::from(client),
            ..Default::default()
        });
        self
    }

    /// Tests: besides `HOSTS_REDIRECCION`, redirects to these hosts are allowed. It must
    /// be called before the first use of the client.
    #[cfg(test)]
    pub(crate) fn with_hosts_de_redireccion(mut self, hosts: Vec<String>) -> Self {
        self.hosts_extra = hosts;
        self
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// The HTTP client; if it does not exist yet, creation is attempted. With `offline`
    /// it is a client that does not resolve names and whose only path is a nonexistent
    /// proxy: neither names nor literal IPs manage to connect. It also serves the code
    /// of other crates (SISU) that make their own requests.
    pub fn client(&self) -> Result<&reqwest::Client> {
        let perezoso = &*self.client;
        if let Some(c) = perezoso.cliente.get() {
            return Ok(c);
        }
        // One thread builds; the others wait and see the result. If it fails, the error goes
        // back to whoever asked and the next one retries.
        let _turno = perezoso
            .construccion
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(c) = perezoso.cliente.get() {
            return Ok(c);
        }
        #[cfg(test)]
        perezoso
            .construidos
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let c = build_client(self.offline, &self.hosts_extra, false)?;
        Ok(perezoso.cliente.get_or_init(|| c))
    }

    /// Uses `client` from now on, before the first request.
    #[cfg(test)]
    pub(crate) fn set_client(&self, client: reqwest::Client) {
        assert!(self.client.cliente.set(client).is_ok());
    }

    /// The client for requests with credentials (see `lleva_credenciales`).
    fn client_credenciales(&self) -> Result<&reqwest::Client> {
        let perezoso = &*self.client;
        if let Some(c) = perezoso.credenciales.get() {
            return Ok(c);
        }
        let _turno = perezoso
            .construccion
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(c) = perezoso.credenciales.get() {
            return Ok(c);
        }
        let c = build_client(self.offline, &self.hosts_extra, true)?;
        Ok(perezoso.credenciales.get_or_init(|| c))
    }

    /// Tests: whether the client was already built.
    #[cfg(test)]
    pub(crate) fn client_built(&self) -> bool {
        self.client.cliente.get().is_some()
    }

    /// Tests: how many clients were really built.
    #[cfg(test)]
    pub(crate) fn clientes_construidos(&self) -> usize {
        self.client
            .construidos
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether the client is already built (the first request will not pay for it). It
    /// does not build it.
    pub fn client_listo(&self) -> bool {
        self.client.cliente.get().is_some()
    }

    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// A network error when working without a network is, in fact, `Offline`.
    pub(crate) fn offline_error(&self, e: Error) -> Error {
        match e {
            Error::Network(ref n) if self.offline => Error::Offline {
                url: n.url().map(ToString::to_string).unwrap_or_default(),
            },
            e => e,
        }
    }

    /// Sends the request that `build` builds, retrying connection errors, 429 and 5xx
    /// (not TLS or certificate ones). Returns the last response whatever its status.
    /// With `offline` nothing goes out: it fails with `Error::Offline`.
    pub async fn send(
        &self,
        build: impl Fn(&reqwest::Client) -> RequestBuilder,
    ) -> Result<Response> {
        self.send_with(build, false, self.retry.max_attempts).await
    }

    /// Like [`Http::send`], for a request whose body carries credentials (a password or a
    /// token): its redirects only go to the same origin, as with credential headers. A 307 or
    /// 308 sends the body again, so another server would get them.
    pub(crate) async fn send_secret(
        &self,
        build: impl Fn(&reqwest::Client) -> RequestBuilder,
    ) -> Result<Response> {
        self.send_with(build, true, self.retry.max_attempts).await
    }

    async fn send_with(
        &self,
        build: impl Fn(&reqwest::Client) -> RequestBuilder,
        secret: bool,
        max_attempts: u32,
    ) -> Result<Response> {
        let client = self.client()?;
        if self.offline {
            let url = build(client)
                .build()
                .map(|r| r.url().to_string())
                .unwrap_or_default();
            return Err(Error::Offline { url });
        }
        let mut attempt = 0;
        loop {
            attempt += 1;
            let last = attempt >= max_attempts;
            let enviada = match build(client).build() {
                Ok(req) if secret || lleva_credenciales(&req) => {
                    self.client_credenciales()?.execute(req).await
                }
                Ok(req) => client.execute(req).await,
                Err(e) => Err(e),
            };
            match enviada {
                Ok(resp) if !last && is_retryable(resp.status()) => {
                    let wait = retry_after(&resp).unwrap_or_else(|| self.retry.delay(attempt));
                    tracing::debug!(url = %resp.url(), status = %resp.status(), ?wait, "reintento");
                    tokio::time::sleep(wait.min(self.retry.max_delay * 3)).await;
                }
                Ok(resp) => return Ok(resp),
                Err(e) if !last && is_retryable_error(&e) => {
                    let wait = self.retry.delay(attempt);
                    tracing::debug!(error = %e, ?wait, "retrying after a network error");
                    tokio::time::sleep(wait).await;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// GET of a JSON with retries, without a cache.
    pub async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        if self.offline {
            return Err(Error::Offline { url: url.into() });
        }
        let resp = self.send(|c| c.get(url)).await?;
        let text = leer_texto(check_status(resp)?).await?;
        serde_json::from_str(&text).map_err(|e| Error::json(url, e))
    }

    /// GET of a JSON with a disk cache. If the copy is younger than `ttl`, it is not
    /// requested; otherwise it is revalidated. Without a network, if the server fails
    /// transiently (408, 429 or 5xx) or its body cannot be read, the copy is used even if
    /// it is old, after a single attempt: retrying would keep an installed game waiting. A copy
    /// that no longer fits `T` is treated as if it did not exist.
    pub async fn get_json_cached<T: DeserializeOwned>(
        &self,
        url: &str,
        ttl: Duration,
    ) -> Result<T> {
        let path = self.cache_path(url);
        let leida: Option<CacheEntry> = read_json(&path).await.ok().flatten();
        // The copy only counts if it reads as `T`: if not, request again.
        let mut cached = leida.and_then(|entry| {
            let valor = serde_json::from_str::<T>(&entry.body).ok()?;
            Some((entry, valor))
        });

        if let Some((entry, _)) = &cached {
            let age = now_secs().saturating_sub(entry.fetched_at);
            if self.offline || (age >= 0 && (age as u64) < ttl.as_secs()) {
                return Ok(cached.take().unwrap().1);
            }
        }
        if cached.is_none() && self.offline {
            return Err(Error::Offline { url: url.into() });
        }

        let attempts = if cached.is_some() {
            1
        } else {
            self.retry.max_attempts
        };
        let build = |c: &reqwest::Client| {
            let mut req = c.get(url);
            if let Some((entry, _)) = &cached {
                if let Some(etag) = &entry.etag {
                    req = req.header(header::IF_NONE_MATCH, etag);
                }
                if let Some(lm) = &entry.last_modified {
                    req = req.header(header::IF_MODIFIED_SINCE, lm);
                }
            }
            req
        };
        let result = self.send_with(build, false, attempts).await;

        let resp = match result {
            Ok(resp) => resp,
            Err(e) => return copia_o(cached, url, e),
        };

        if resp.status() == StatusCode::NOT_MODIFIED
            && let Some((mut entry, valor)) = cached.take()
        {
            entry.fetched_at = now_secs();
            self.guardar_en_segundo_plano(path, entry);
            return Ok(valor);
        }

        let resp = match check_status(resp) {
            Ok(resp) => resp,
            Err(e) => {
                // 408, 429 and 5xx pass by themselves; 403 or 404 do not (they could be real).
                if let Error::HttpStatus { status, .. } = e
                    && (status == 408 || status == 429 || status >= 500)
                {
                    return copia_o(cached, url, e);
                }
                return Err(e);
            }
        };
        let etag = header_string(&resp, header::ETAG);
        let last_modified = header_string(&resp, header::LAST_MODIFIED);
        // A body cut short or past the cap is a failed download too.
        let body = match leer_texto(resp).await {
            Ok(body) => body,
            Err(e) => return copia_o(cached, url, e),
        };
        let value = serde_json::from_str::<T>(&body).map_err(|e| Error::json(url, e))?;
        let entry = CacheEntry {
            url: url.into(),
            etag,
            last_modified,
            fetched_at: now_secs(),
            body,
        };
        self.guardar_en_segundo_plano(path, entry);
        Ok(value)
    }

    /// Whether `url` still serves the file that came with `copy`. As in
    /// [`Http::get_json_cached`], the copy is also good without a network or if the server fails
    /// transiently.
    pub(crate) async fn still_serves(&self, url: &str, copy: &Validators) -> bool {
        let asked = self
            .send(|c| {
                let mut req = c.get(url);
                if let Some(etag) = &copy.etag {
                    req = req.header(header::IF_NONE_MATCH, etag);
                }
                if let Some(lm) = &copy.last_modified {
                    req = req.header(header::IF_MODIFIED_SINCE, lm);
                }
                req
            })
            .await;
        asked.map_or(true, |resp| {
            resp.status() == StatusCode::NOT_MODIFIED || is_retryable(resp.status())
        })
    }

    /// Saves the entry without making the caller of the JSON wait: with the usual atomic
    /// write (temp file, `sync_all` and rename), but on a blocking thread, which keeps
    /// going even if the program ends right after. If it fails, a warning goes in the
    /// log and it is requested again next time.
    fn guardar_en_segundo_plano(&self, path: PathBuf, entry: CacheEntry) {
        let escrituras = Arc::clone(&self.escrituras);
        escrituras.en_curso.fetch_add(1, Ordering::SeqCst);
        tokio::task::spawn_blocking(move || {
            let guardada = match path.parent() {
                Some(dir) => std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e)),
                None => Ok(()),
            }
            .and_then(|()| write_json_std(&path, &entry));
            if let Err(e) = guardada {
                tracing::warn!(url = %entry.url, error = %e, "could not save to the cache");
            }
            escrituras.en_curso.fetch_sub(1, Ordering::SeqCst);
            escrituras.acabada.notify_waiters();
        });
    }

    /// Waits for the cache writes left in the background to finish (tests and whoever
    /// needs to read the cache next).
    pub async fn esperar_escrituras(&self) {
        loop {
            let acabada = self.escrituras.acabada.notified();
            tokio::pin!(acabada);
            // It is registered before looking at the count so a notice is not lost.
            acabada.as_mut().enable();
            if self.escrituras.en_curso.load(Ordering::SeqCst) == 0 {
                return;
            }
            acabada.await;
        }
    }

    /// Tests: leaves `body` in the cache of `url` as if just requested, to test without
    /// a network what reads fixed URLs (the Mojang manifest...).
    #[cfg(test)]
    pub(crate) async fn seed_cache(&self, url: &str, body: &str) {
        let entry = CacheEntry {
            url: url.into(),
            etag: None,
            last_modified: None,
            fetched_at: now_secs(),
            body: body.into(),
        };
        crate::fsutil::write_json(&self.cache_path(url), &entry)
            .await
            .unwrap();
    }

    fn cache_path(&self, url: &str) -> PathBuf {
        let hash = hex::encode(Sha256::digest(url.as_bytes()));
        self.cache_dir.join(format!("{}.json", &hash[..32]))
    }
}

fn build_client(
    offline: bool,
    extra: &[String],
    credenciales: bool,
) -> reqwest::Result<reqwest::Client> {
    let builder = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60));
    if offline {
        // No name is resolved (`SinRed`) and all traffic goes to a proxy that does not
        // resolve either: so a literal IP does not connect directly, but fails when looking
        // up the proxy. Without certificate roots: there is no connection to verify and so
        // they are not read from the system (`send` creates it only to build the error URL).
        return builder
            .dns_resolver(SinRed)
            .proxy(reqwest::Proxy::all("http://sin-red.invalid:1")?)
            .tls_certs_only(Vec::new())
            .build();
    }
    builder
        .redirect(politica_redirecciones(extra.to_vec(), credenciales))
        .build()
}

/// At most this many consecutive redirects per request (reqwest's).
const MAX_REDIRECCIONES: usize = 10;

/// Servers (and their subdomains) that can be jumped to from another host: those of
/// each source (Modrinth, CurseForge, Mojang, Fabric, Quilt, Forge, NeoForge,
/// Adoptium, the Shard update and Microsoft accounts) and those of GitHub and GitLab,
/// whose downloads end up at `objects.githubusercontent.com` or
/// `release-assets.githubusercontent.com`. This is what downloads touch today,
/// checked with `curl -sI -L`; a legitimate host that is missing is added here.
/// Redirecting to the origin host is always valid.
const HOSTS_REDIRECCION: &[&str] = &[
    "modrinth.com",
    "forgecdn.net",
    "curseforge.com",
    "mojang.com",
    "minecraft.net",
    "minecraftservices.com",
    "fabricmc.net",
    "quiltmc.org",
    "minecraftforge.net",
    "neoforged.net",
    "adoptium.net",
    "shardlauncher.com",
    "sebaspi.com",
    "yushi.moe",
    "github.com",
    "githubusercontent.com",
    "gitlab.com",
    "live.com",
    "microsoftonline.com",
    "microsoft.com",
    "xboxlive.com",
];

fn es_host_de(host: &str, lista: &[&str]) -> bool {
    lista
        .iter()
        .any(|d| host == *d || host.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
}

/// Why a redirect to `siguiente` is not followed, or `None` if it is followed;
/// `previas` are the URLs already requested, the initial one included. Rules:
/// - Never from https to another scheme: the "https only" rule looks at the initial
///   URL and a 302 to http would skip it.
/// - Only to the host of the initial URL or to one of `HOSTS_REDIRECCION` (or of
///   `extra`): a compromised server does not send downloads anywhere.
/// - With `credenciales` (the request carries `x-api-key`, `authorization`...) only
///   to the same origin: reqwest only strips `authorization` and `cookie` when
///   changing host, not the rest.
pub(crate) fn rechazo_de_redireccion(
    previas: &[reqwest::Url],
    siguiente: &reqwest::Url,
    extra: &[String],
    credenciales: bool,
) -> Option<String> {
    if previas.len().saturating_sub(1) >= MAX_REDIRECCIONES {
        return Some(format!("more than {MAX_REDIRECCIONES} redirects in a row"));
    }
    if siguiente.scheme() != "https" && previas.iter().any(|u| u.scheme() == "https") {
        return Some(format!(
            "redirects from https to {siguiente}, which is not https"
        ));
    }
    let origen = previas.first()?;
    let host = siguiente
        .host_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if credenciales {
        let mismo_origen = origen.scheme() == siguiente.scheme()
            && origen.host_str() == siguiente.host_str()
            && origen.port_or_known_default() == siguiente.port_or_known_default();
        return (!mismo_origen)
            .then(|| format!("redirects to {host}, and the request carries credentials that must not leave their server"));
    }
    let conocido = origen
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case(&host))
        || es_host_de(&host, HOSTS_REDIRECCION)
        || extra.iter().any(|h| h.eq_ignore_ascii_case(&host));
    (!conocido).then(|| format!("redirects to {host}, which is not a known server"))
}

/// Follows the redirects that `rechazo_de_redireccion` allows; the others are an
/// error (with `stop()` the 302 would arrive as if it were the response).
fn politica_redirecciones(extra: Vec<String>, credenciales: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |intento| {
        match rechazo_de_redireccion(intento.previous(), intento.url(), &extra, credenciales) {
            None => intento.follow(),
            Some(motivo) => intento.error(motivo),
        }
    })
}

/// Whether the request carries something that must not reach another server.
fn lleva_credenciales(req: &reqwest::Request) -> bool {
    !req.url().username().is_empty()
        || req.url().password().is_some()
        || req.headers().iter().any(|(nombre, valor)| {
            valor.is_sensitive()
                || matches!(
                    nombre.as_str(),
                    "x-api-key" | "authorization" | "proxy-authorization" | "cookie"
                )
        })
}

/// Name resolver that always fails (`--offline` mode).
struct SinRed;

impl reqwest::dns::Resolve for SinRed {
    fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async { Err("no network (--offline)".into()) })
    }
}

/// Errors that would fail the same on repeat: TLS, certificates, the client itself
/// (without system certificates it cannot be created) or a rejected redirect.
pub(crate) fn is_permanent(e: &reqwest::Error) -> bool {
    e.is_builder()
        || e.is_redirect()
        || crate::error::classify_net(e).is_some_and(|c| c.is_permanent())
}

fn is_retryable_error(e: &reqwest::Error) -> bool {
    (e.is_connect() || e.is_timeout() || e.is_request()) && !is_permanent(e)
}

fn is_retryable(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

fn retry_after(resp: &Response) -> Option<Duration> {
    resp.headers()
        .get(header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
}

fn header_string(resp: &Response, name: header::HeaderName) -> Option<String> {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

/// The old copy of the cache, if there is one, is better than the error `e`.
fn copia_o<T>(cached: Option<(CacheEntry, T)>, url: &str, e: Error) -> Result<T> {
    match cached {
        Some((_, valor)) => {
            tracing::warn!(%url, error = %e, "using the cached copy");
            Ok(valor)
        }
        None => Err(e),
    }
}

/// Reads the body of `resp` in chunks and stops as soon as it goes past
/// `TOPE_CUERPO`: a broken or hostile server that never finishes sending does not
/// fill the RAM. A `content-length` that already goes past the cap is not even
/// started. The error is `InvalidInput`: it is not retried.
pub(crate) async fn leer_cuerpo(resp: Response) -> Result<Vec<u8>> {
    leer_cuerpo_hasta(resp, TOPE_CUERPO).await
}

/// Like `leer_cuerpo` with another cap, in bytes: for bodies that must be much smaller,
/// such as an icon.
pub async fn leer_cuerpo_hasta(mut resp: Response, tope: u64) -> Result<Vec<u8>> {
    let demasiado = |resp: &Response| {
        let tope = if tope >= 1 << 20 && tope.is_multiple_of(1 << 20) {
            format!("{} MiB", tope >> 20)
        } else {
            format!("{tope} bytes")
        };
        Error::InvalidInput(format!(
            "the response from {} exceeds {tope}; discarded",
            resp.url()
        ))
    };
    let anunciado = resp.content_length();
    if anunciado.is_some_and(|n| n > tope) {
        return Err(demasiado(&resp));
    }
    // The announced one only guides the reservation; it is not trusted.
    let mut cuerpo = Vec::with_capacity(anunciado.unwrap_or(0).min(1 << 20) as usize);
    while let Some(trozo) = resp.chunk().await? {
        if (cuerpo.len() + trozo.len()) as u64 > tope {
            return Err(demasiado(&resp));
        }
        cuerpo.extend_from_slice(&trozo);
    }
    Ok(cuerpo)
}

/// Like `leer_cuerpo`, as UTF-8 text (invalid bytes are replaced and an initial BOM is
/// removed, as `Response::text` does).
pub(crate) async fn leer_texto(resp: Response) -> Result<String> {
    let cuerpo = leer_cuerpo(resp).await?;
    let texto = String::from_utf8_lossy(&cuerpo);
    Ok(texto.strip_prefix('\u{feff}').unwrap_or(&texto).to_owned())
}

/// Convierte un estado no exitoso en `Error::HttpStatus`.
pub fn check_status(resp: Response) -> Result<Response> {
    let status = resp.status();
    if status.is_success() {
        Ok(resp)
    } else {
        Err(Error::HttpStatus {
            status: status.as_u16(),
            url: resp.url().to_string(),
        })
    }
}

/// Tests: server that answers in plain text to everything that arrives and counts the
/// connections. Its https:// URL gets a TLS error. It reads the ClientHello before
/// answering and does not close until the client's EOF: if unread data remained, the
/// close would be an RST, and Windows discards what was received (the client would
/// see ConnectionReset, not TLS).
#[cfg(test)]
pub(crate) async fn servidor_texto_plano()
-> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = std::sync::Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            c.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                    .await;
                let _ = sock.shutdown().await;
                while matches!(sock.read(&mut buf).await, Ok(n) if n > 0) {}
            });
        }
    });
    (format!("https://127.0.0.1:{port}/x"), count)
}

#[cfg(test)]
mod props;
#[cfg(test)]
mod redirecciones;
#[cfg(test)]
pub(crate) mod servidor;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::atomic::Ordering;
    use wiremock::matchers::{header as h, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn http(dir: &Path) -> Http {
        Http::new(dir.into(), false)
    }

    fn fast() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        }
    }

    #[tokio::test]
    async fn un_error_de_tls_no_se_reintenta() {
        let (url, count) = servidor_texto_plano().await;
        let dir = tempfile::tempdir().unwrap();
        let http = http(dir.path()).with_retry(fast());
        let err = http.get_json::<serde_json::Value>(&url).await.unwrap_err();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
        assert_eq!(count.load(Ordering::SeqCst), 1, "{err}");
        assert_eq!(err.cause(), Some("tls"), "{}", err.detail());
        assert!(err.to_string().contains("127.0.0.1"), "{err}");
    }

    /// The "no network" tests need a port that refuses at once and, on Linux and Windows,
    /// stays closed: a freed port can be taken by another server of the same process before
    /// the request is made (see `puerto_cerrado` for macOS).
    #[tokio::test]
    async fn un_puerto_cerrado_no_lo_toma_otro_servidor() {
        let (_closed, port) = servidor::puerto_cerrado();
        if cfg!(not(target_os = "macos")) {
            assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_err());
        }
        let connect = tokio::net::TcpStream::connect(("127.0.0.1", port));
        let err = tokio::time::timeout(Duration::from_secs(10), connect)
            .await
            .expect("the connection was neither accepted nor refused")
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::ConnectionRefused, "{err}");
        // What the tests did before: the number of a freed port can be bound again.
        let freed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(std::net::TcpListener::bind(("127.0.0.1", freed)).is_ok());
    }

    #[tokio::test]
    async fn conexion_rechazada_da_connect() {
        // A port where nobody listens.
        let (_closed, port) = servidor::puerto_cerrado();
        let dir = tempfile::tempdir().unwrap();
        let err = http(dir.path())
            .with_retry(fast())
            .get_json::<serde_json::Value>(&format!("http://127.0.0.1:{port}/x"))
            .await
            .unwrap_err();
        assert_eq!(err.kind(), "network");
        assert_eq!(err.cause(), Some("connect"), "{}", err.detail());
        assert!(
            err.to_string()
                .starts_with("could not connect to 127.0.0.1"),
            "{err}"
        );
        // Linux: «Connection refused»; Windows: «…actively refused it».
        assert!(err.detail().contains("refused"), "{}", err.detail());
    }

    #[tokio::test]
    async fn servidor_lento_da_timeout() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
            .mount(&server)
            .await;
        let client = reqwest::Client::builder()
            .read_timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let err = http(dir.path())
            .with_client(client)
            .with_retry(fast())
            .get_json::<serde_json::Value>(&format!("{}/x", server.uri()))
            .await
            .unwrap_err();
        assert_eq!(err.cause(), Some("timeout"), "{}", err.detail());
        assert!(err.to_string().contains("took too long"), "{err}");
    }

    #[tokio::test]
    async fn un_json_que_no_encaja_no_es_una_descarga_cortada() {
        // As in auth/mc.rs: `check_status(resp)?.json()` with a complete body that is not
        // the expected JSON. Retrying does not fix it.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>mantenimiento</html>"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = http(dir.path());
        let url = format!("{}/x", server.uri());
        let resp = http.send(|c| c.get(&url)).await.unwrap();
        let err: Error = check_status(resp)
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap_err()
            .into();
        assert_eq!(err.kind(), "network");
        assert_eq!(err.cause(), None, "{}", err.detail());
        assert!(err.to_string().starts_with("network error: "), "{err}");
        assert!(!err.to_string().contains("was cut off"), "{err}");
    }

    #[tokio::test]
    async fn un_cuerpo_cortado_da_interrupted() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // Promises 100 bytes, sends 5 and closes after reading the request.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhola!")
                .await;
            let _ = sock.shutdown().await;
            while matches!(sock.read(&mut buf).await, Ok(n) if n > 0) {}
        });
        let dir = tempfile::tempdir().unwrap();
        let url = format!("http://127.0.0.1:{port}/x");
        let resp = http(dir.path()).send(|c| c.get(&url)).await.unwrap();
        let err: Error = resp.bytes().await.unwrap_err().into();
        assert_eq!(err.cause(), Some("interrupted"), "{}", err.detail());
        assert!(err.to_string().contains("was cut off"), "{err}");
    }

    /// Resolver that never finds anything, like a DNS that is down.
    struct SinDns;

    impl reqwest::dns::Resolve for SinDns {
        fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
            Box::pin(async { Err(std::io::Error::other("Name or service not known").into()) })
        }
    }

    #[tokio::test]
    async fn dns_que_falla_da_dns() {
        let client = reqwest::Client::builder()
            .dns_resolver(Arc::new(SinDns))
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let err = http(dir.path())
            .with_client(client)
            .with_retry(fast())
            .get_json::<serde_json::Value>("http://no-existe.test/x")
            .await
            .unwrap_err();
        assert_eq!(err.cause(), Some("dns"), "{}", err.detail());
        assert!(
            err.to_string()
                .starts_with("could not resolve no-existe.test"),
            "{err}"
        );
        assert!(
            err.detail().contains("Name or service not known"),
            "{}",
            err.detail()
        );
    }

    #[tokio::test]
    async fn sin_red_la_cache_no_necesita_el_cliente() {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), true);
        http.seed_cache("https://x.invalid/a.json", "[7]").await;
        let v: Vec<u32> = http
            .get_json_cached("https://x.invalid/a.json", Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(v, vec![7]);
    }

    // The `client()` tests need reqwest to be able to build the client (system root
    // certificates); on CI for the three platforms they exist.
    #[test]
    fn un_http_nuevo_no_ha_construido_el_cliente() {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false);
        assert!(!http.client_built());
        http.client().unwrap();
        assert!(http.client_built());
    }

    #[test]
    fn dos_client_dan_el_mismo_cliente() {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false);
        let a: *const reqwest::Client = http.client().unwrap();
        let b: *const reqwest::Client = http.client().unwrap();
        assert!(std::ptr::eq(a, b));
    }

    #[test]
    fn el_cliente_construido_en_un_clon_vale_para_todos() {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false);
        let copia = http.clone();
        copia.client().unwrap();
        assert!(http.client_built());
        let a: *const reqwest::Client = http.client().unwrap();
        let b: *const reqwest::Client = copia.client().unwrap();
        assert!(std::ptr::eq(a, b));
    }

    #[test]
    fn muchos_hilos_a_la_vez_construyen_un_solo_cliente() {
        const HILOS: usize = 8;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false);
        let barrera = std::sync::Barrier::new(HILOS);
        let punteros: Vec<usize> = std::thread::scope(|s| {
            let hilos: Vec<_> = (0..HILOS)
                .map(|_| {
                    let http = http.clone();
                    let barrera = &barrera;
                    s.spawn(move || {
                        barrera.wait();
                        http.client().unwrap() as *const reqwest::Client as usize
                    })
                })
                .collect();
            hilos.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(http.clientes_construidos(), 1);
        assert!(punteros.windows(2).all(|w| w[0] == w[1]));
    }

    #[tokio::test]
    async fn servir_de_la_cache_sin_red_no_construye_el_cliente() {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), true);
        http.seed_cache("https://x.invalid/a.json", "[7]").await;
        let _: Vec<u32> = http
            .get_json_cached("https://x.invalid/a.json", Duration::ZERO)
            .await
            .unwrap();
        assert!(!http.client_built());
    }

    #[tokio::test]
    async fn offline_no_envia_nada_ni_con_el_cliente_a_pelo() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let offline = Http::new(dir.path().into(), true);

        let url = format!("{}/x", server.uri().replace("127.0.0.1", "localhost"));
        let err = offline.send(|c| c.get(&url)).await.unwrap_err();
        assert!(
            matches!(&err, Error::Offline { url: u } if *u == url),
            "{err:?}"
        );

        // The client that is handed to other crates does not connect either.
        let err = offline
            .client()
            .unwrap()
            .get(&url)
            .send()
            .await
            .unwrap_err();
        assert!(err.is_connect(), "{err:?}");
        assert!(matches!(
            offline.offline_error(err.into()),
            Error::Offline { .. }
        ));

        // Not with a literal IP either (it does not go through the name resolver).
        let ip = format!("{}/x", server.uri());
        assert!(ip.contains("127.0.0.1"), "{ip}");
        let err = offline.client().unwrap().get(&ip).send().await.unwrap_err();
        assert!(err.is_connect(), "{err:?}");

        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn reintenta_5xx() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(200).set_body_string("[1]"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false).with_retry(fast());
        let v: Vec<u32> = http.get_json(&format!("{}/x", server.uri())).await.unwrap();
        assert_eq!(v, vec![1]);
    }

    #[tokio::test]
    async fn no_reintenta_4xx() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false).with_retry(fast());
        let err = http
            .get_json::<serde_json::Value>(&format!("{}/x", server.uri()))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::HttpStatus { status: 404, .. }));
    }

    #[tokio::test]
    async fn cache_revalida_con_etag_y_sirve_sin_red() {
        let server = MockServer::start().await;
        let url = format!("{}/m.json", server.uri());
        Mock::given(method("GET"))
            .and(h("if-none-match", "\"v1\""))
            .respond_with(ResponseTemplate::new(304))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("etag", "\"v1\"")
                    .set_body_string(r#"{"a":1}"#),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false).with_retry(fast());
        let v: serde_json::Value = http.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["a"], 1);
        // The cache is saved in the background: it has to be awaited before revalidating.
        http.esperar_escrituras().await;
        // TTL cero: revalida y recibe 304.
        let v: serde_json::Value = http.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["a"], 1);

        let offline = Http::new(dir.path().into(), true);
        let v: serde_json::Value = offline.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["a"], 1);
        let err = offline
            .get_json_cached::<serde_json::Value>(&format!("{}/otro", server.uri()), Duration::ZERO)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Offline { .. }));
    }

    /// A body that cannot be read (cut, or past the cap) is a failed download like the
    /// others: the old copy is served, and without one the error stays.
    #[tokio::test]
    async fn con_un_cuerpo_que_no_se_puede_leer_sirve_la_copia_vieja() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(vec![b' '; TOPE_CUERPO as usize + 1]),
            )
            .mount(&server)
            .await;
        let url = format!("{}/m.json", server.uri());
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false).with_retry(fast());
        http.seed_cache(&url, "[7]").await;

        let v: Vec<u32> = http.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v, [7]);
        let err = http
            .get_json_cached::<Vec<u32>>(&format!("{}/otro", server.uri()), Duration::ZERO)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    }

    /// Names of the cache files (without stray temp files).
    fn archivos(dir: &std::path::Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    async fn servidor_con(cuerpo: &str) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string(cuerpo))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn la_copia_guardada_en_segundo_plano_sirve_sin_red() {
        let server = servidor_con(r#"{"a":1,"b":[1,2]}"#).await;
        let url = format!("{}/m.json", server.uri());
        let dir = tempfile::tempdir().unwrap();
        // The cache folder does not exist yet (first use of the app).
        let cache = dir.path().join("http").join("cache");
        let http = Http::new(cache.clone(), false).with_retry(fast());
        let v: serde_json::Value = http.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["b"][1], 2);
        http.esperar_escrituras().await;

        // A single file, without temp files, with the complete entry.
        let nombres = archivos(&cache);
        assert_eq!(nombres.len(), 1, "{nombres:?}");
        assert!(nombres[0].ends_with(".json") && !nombres[0].starts_with('.'));
        let entrada: CacheEntry =
            serde_json::from_slice(&std::fs::read(cache.join(&nombres[0])).unwrap()).unwrap();
        assert_eq!(entrada.url, url);
        assert_eq!(entrada.body, r#"{"a":1,"b":[1,2]}"#);

        // Within the TTL it is not requested again; without a network it is served anyway.
        let v: serde_json::Value = http
            .get_json_cached(&url, Duration::from_secs(300))
            .await
            .unwrap();
        assert_eq!(v["b"][1], 2);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        let sin_red = Http::new(cache, true);
        let v: serde_json::Value = sin_red.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["b"][1], 2);
    }

    #[tokio::test]
    async fn lee_cachas_viejas_en_formato_bonito_y_compacto() {
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), true);
        for (url, bonito) in [
            ("https://x.invalid/bonito", true),
            ("https://x.invalid/compacto", false),
        ] {
            let entrada = serde_json::json!({
                "url": url, "etag": "\"v1\"", "last_modified": null,
                "fetched_at": 1, "body": "{\"a\": 7}",
            });
            let texto = if bonito {
                format!("{}\n", serde_json::to_string_pretty(&entrada).unwrap())
            } else {
                entrada.to_string()
            };
            std::fs::write(http.cache_path(url), texto).unwrap();
            let v: serde_json::Value = http.get_json_cached(url, Duration::ZERO).await.unwrap();
            assert_eq!(v["a"], 7, "{url}");
        }
    }

    #[tokio::test]
    async fn peticiones_seguidas_de_la_misma_url_dejan_un_archivo_valido() {
        let server = servidor_con(r#"{"n":42}"#).await;
        let url = format!("{}/m.json", server.uri());
        let dir = tempfile::tempdir().unwrap();
        let http = Http::new(dir.path().into(), false).with_retry(fast());
        let todas: Vec<_> = (0..8)
            .map(|_| {
                let (http, url) = (http.clone(), url.clone());
                tokio::spawn(async move {
                    http.get_json_cached::<serde_json::Value>(&url, Duration::ZERO)
                        .await
                })
            })
            .collect();
        for t in todas {
            assert_eq!(t.await.unwrap().unwrap()["n"], 42);
        }
        http.esperar_escrituras().await;

        let nombres = archivos(dir.path());
        assert_eq!(nombres.len(), 1, "{nombres:?}");
        let entrada: CacheEntry =
            serde_json::from_slice(&std::fs::read(dir.path().join(&nombres[0])).unwrap()).unwrap();
        assert_eq!(entrada.body, r#"{"n":42}"#);
    }

    #[tokio::test]
    async fn si_no_se_puede_guardar_la_cache_la_respuesta_llega_igual() {
        let server = servidor_con(r#"{"a":1}"#).await;
        let dir = tempfile::tempdir().unwrap();
        // A file where the cache folder should be.
        let ocupado = dir.path().join("cache");
        std::fs::write(&ocupado, b"x").unwrap();
        let http = Http::new(ocupado.clone(), false).with_retry(fast());
        let url = format!("{}/m.json", server.uri());
        let v: serde_json::Value = http.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["a"], 1);
        http.esperar_escrituras().await;
        assert_eq!(std::fs::read(&ocupado).unwrap(), b"x");
    }

    /// How the network is down when Play is pressed.
    #[derive(Clone, Copy)]
    enum Down {
        /// Names fail at once (no connection at all).
        NoDns,
        /// Nobody answers (Wi-Fi without a way out).
        Hangs,
    }

    struct DownResolver(Down, Arc<AtomicUsize>);

    impl reqwest::dns::Resolve for DownResolver {
        fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
            self.1.fetch_add(1, Ordering::SeqCst);
            match self.0 {
                Down::NoDns => Box::pin(async { Err("no network".into()) }),
                Down::Hangs => Box::pin(std::future::pending()),
            }
        }
    }

    /// Prepares the launch of a Fabric instance that has everything on disk, with a manifest
    /// saved an hour ago and the network down: how long it takes, and how many attempts.
    async fn launch_with_the_network_down(down: Down) -> (Duration, usize) {
        use crate::instance::{GameVersion, LoaderKind, NewInstance};
        use crate::launcher::{Core, Options};
        use crate::testutil::sha1_hex;

        const MC: &str = "1.21.1";
        const FABRIC: &str = "fabric-loader-0.16.10-1.21.1";
        let dir = tempfile::tempdir().unwrap();
        let open = |offline| {
            Core::open(Options {
                data_dir: Some(dir.path().to_path_buf()),
                secrets: Some(Arc::new(crate::secrets::MemoryStore::default())),
                offline,
                ..Options::default()
            })
        };

        // Everything installed.
        let core = open(true).await.unwrap();
        let write = |path: PathBuf, data: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        };
        let (jar, index) = (b"client", br#"{"objects":{}}"#);
        let versions = core.paths().versions_dir();
        write(core.paths().assets_dir().join("indexes/empty.json"), index);
        write(versions.join(format!("{MC}/{MC}.jar")), jar);
        let vanilla = serde_json::json!({
            "id": MC,
            "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name} --version ${version_name}",
            "downloads": {"client": {
                "url": "https://down.invalid/c.jar", "sha1": sha1_hex(jar), "size": jar.len(),
            }},
            "assetIndex": {
                "id": "empty", "url": "https://down.invalid/empty.json",
                "sha1": sha1_hex(index), "size": index.len(),
            },
            "libraries": [],
        })
        .to_string();
        core.save_version_json(vanilla.as_bytes()).await.unwrap();
        let profile = serde_json::json!({"id": FABRIC, "inheritsFrom": MC}).to_string();
        core.save_version_json(profile.as_bytes()).await.unwrap();
        let manifest = serde_json::json!({
            "latest": {"release": MC, "snapshot": MC},
            "versions": [{
                "id": MC, "type": "release", "url": "https://down.invalid/v.json",
                "sha1": sha1_hex(vanilla.as_bytes()),
            }],
        });
        let entry = CacheEntry {
            url: crate::meta::MANIFEST_URL.into(),
            etag: None,
            last_modified: None,
            fetched_at: now_secs() - 3600,
            body: manifest.to_string(),
        };
        let cached = core.http().cache_path(crate::meta::MANIFEST_URL);
        write(cached, &serde_json::to_vec(&entry).unwrap());

        // Shard as the player opens it, without --offline.
        let core = open(false).await.unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .dns_resolver(DownResolver(down, attempts.clone()))
            .build()
            .unwrap();
        assert!(core.http().client.cliente.set(client).is_ok());
        core.add_offline_account("Steve").await.unwrap();
        let instance = core
            .create_instance(NewInstance {
                name: "Fabric".into(),
                game: GameVersion {
                    mc: MC.into(),
                    loader: LoaderKind::Fabric,
                    loader_version: Some("0.16.10".into()),
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        core.update_instance(&instance.id, |i| i.java.path = Some("test-java".into()))
            .await
            .unwrap();

        attempts.store(0, Ordering::SeqCst);
        let start = tokio::time::Instant::now();
        core.prepare_launch(&instance.id, &crate::launch::LaunchOptions::default())
            .await
            .unwrap();
        (start.elapsed(), attempts.load(Ordering::SeqCst))
    }

    /// The clock is tokio's: it jumps over the waits.
    #[tokio::test(start_paused = true)]
    async fn an_installed_game_does_not_wait_for_a_network_that_is_down() {
        let (no_dns, tries) = launch_with_the_network_down(Down::NoDns).await;
        let (hangs, tries_hanging) = launch_with_the_network_down(Down::Hangs).await;
        // At most one failed connection (its timeout is 15 s) before using the saved copy.
        assert!(
            no_dns < Duration::from_secs(2) && hangs < Duration::from_secs(20),
            "no DNS: {no_dns:?} and {tries} attempts; \
             nobody answers: {hangs:?} and {tries_hanging} attempts"
        );
    }
}
