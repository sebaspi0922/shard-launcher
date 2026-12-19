//! Cliente HTTP único: User-Agent propio, timeouts, reintentos con backoff y
//! caché de JSON con validación (ETag / Last-Modified) para trabajar sin red.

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

/// Lo máximo que se lee en memoria de una respuesta (JSON, texto, SHA-1…).
/// Los archivos van a disco con `download`, que tiene su propio tope.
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
    /// Espera antes del intento `attempt` (1 = primer reintento), con jitter.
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
    /// Se crea en el primer uso y, si falla, se vuelve a probar en cada uno:
    /// sin certificados del sistema no se puede crear, y eso no debe impedir
    /// lo que no usa la red (rutas, instancias, `--offline`). Compartido con
    /// los clones: el primero que lo necesita lo crea para todos.
    client: Arc<ClientePerezoso>,
    cache_dir: PathBuf,
    offline: bool,
    retry: RetryPolicy,
    /// Pruebas: hosts a los que también se puede redirigir.
    hosts_extra: Vec<String>,
    /// Escrituras de caché en curso (van en segundo plano).
    escrituras: Arc<Escrituras>,
}

/// Cuenta de las escrituras de caché pendientes y aviso de que acabaron.
#[derive(Debug, Default)]
struct Escrituras {
    en_curso: AtomicUsize,
    acabada: tokio::sync::Notify,
}

/// El cliente y el cerrojo que serializa su construcción: sin él, varias
/// tareas que piden el cliente a la vez (`download_all` lanza una por
/// archivo) construirían uno cada una y descartarían todos menos uno.
#[derive(Debug, Default)]
struct ClientePerezoso {
    cliente: OnceLock<reqwest::Client>,
    /// El de las peticiones con credenciales: solo sigue redirecciones al
    /// mismo origen.
    credenciales: OnceLock<reqwest::Client>,
    construccion: Mutex<()>,
    /// Pruebas: cuántas veces se llegó a construir un cliente.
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

impl Http {
    /// No falla ni toca la red: el cliente (que carga los certificados) se
    /// crea en el primer `client()`, así que lo que no usa la red (rutas,
    /// instancias, `--offline`) no paga por él.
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

    /// Pruebas: usa este cliente (timeouts cortos, otro resolver DNS…).
    #[cfg(test)]
    pub(crate) fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = Arc::new(ClientePerezoso {
            cliente: OnceLock::from(client),
            ..Default::default()
        });
        self
    }

    /// Pruebas: además de `HOSTS_REDIRECCION`, se redirige a estos hosts. Hay
    /// que llamarlo antes del primer uso del cliente.
    #[cfg(test)]
    pub(crate) fn with_hosts_de_redireccion(mut self, hosts: Vec<String>) -> Self {
        self.hosts_extra = hosts;
        self
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// El cliente HTTP; si aún no existe, se intenta crear. Con `offline` es
    /// un cliente que no resuelve nombres y cuyo único camino es un proxy
    /// inexistente: ni nombres ni IP literales llegan a conectar. También
    /// sirve para el código de otros crates (SISU) que hace sus propias
    /// peticiones.
    pub fn client(&self) -> Result<&reqwest::Client> {
        let perezoso = &*self.client;
        if let Some(c) = perezoso.cliente.get() {
            return Ok(c);
        }
        // Un solo hilo construye; los demás esperan y ven el resultado. Si
        // falla, el error vuelve a quien lo pidió y el siguiente lo reintenta.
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

    /// El cliente de las peticiones con credenciales (ver `lleva_credenciales`).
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

    /// Pruebas: si ya se construyó el cliente.
    #[cfg(test)]
    pub(crate) fn client_built(&self) -> bool {
        self.client.cliente.get().is_some()
    }

    /// Pruebas: cuántos clientes se construyeron de verdad.
    #[cfg(test)]
    pub(crate) fn clientes_construidos(&self) -> usize {
        self.client
            .construidos
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Si el cliente ya está construido (la primera petición no pagará por
    /// él). No lo construye.
    pub fn client_listo(&self) -> bool {
        self.client.cliente.get().is_some()
    }

    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// Un error de red cuando se trabaja sin red es, en realidad, `Offline`.
    pub(crate) fn offline_error(&self, e: Error) -> Error {
        match e {
            Error::Network(ref n) if self.offline => Error::Offline {
                url: n.url().map(ToString::to_string).unwrap_or_default(),
            },
            e => e,
        }
    }

    /// Envía la petición que construye `build`, reintentando errores de
    /// conexión, 429 y 5xx (no los de TLS ni certificados). Devuelve la última
    /// respuesta sea cual sea su estado. Con `offline` no sale nada: falla con
    /// `Error::Offline`.
    pub async fn send(
        &self,
        build: impl Fn(&reqwest::Client) -> RequestBuilder,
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
            let last = attempt >= self.retry.max_attempts;
            let enviada = match build(client).build() {
                Ok(req) if lleva_credenciales(&req) => {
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

    /// GET de un JSON con reintentos, sin caché.
    pub async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        if self.offline {
            return Err(Error::Offline { url: url.into() });
        }
        let resp = self.send(|c| c.get(url)).await?;
        let text = leer_texto(check_status(resp)?).await?;
        serde_json::from_str(&text).map_err(|e| Error::json(url, e))
    }

    /// GET de un JSON con caché en disco. Si la copia tiene menos de `ttl`, no
    /// se pide; si no, se revalida. Sin red, o si el servidor falla de forma
    /// pasajera (408, 429 o 5xx), se usa la copia aunque esté vieja. Una copia
    /// que ya no encaja con `T` se trata como si no existiera.
    pub async fn get_json_cached<T: DeserializeOwned>(
        &self,
        url: &str,
        ttl: Duration,
    ) -> Result<T> {
        let path = self.cache_path(url);
        let leida: Option<CacheEntry> = read_json(&path).await.ok().flatten();
        // La copia solo cuenta si se lee como `T`: si no, pedir de nuevo.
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

        let result = self
            .send(|c| {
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
            })
            .await;

        let resp = match result {
            Ok(resp) => resp,
            Err(e) => {
                // Sin red: la copia vieja es mejor que nada.
                if let Some((_, valor)) = cached {
                    tracing::warn!(%url, error = %e, "using the cached copy");
                    return Ok(valor);
                }
                return Err(e);
            }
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
                // 408, 429 y 5xx pasan solos; 403 o 404 no (podrían ser reales).
                if let Error::HttpStatus { status, .. } = e
                    && (status == 408 || status == 429 || status >= 500)
                    && let Some((_, valor)) = cached
                {
                    tracing::warn!(%url, error = %e, "using the cached copy");
                    return Ok(valor);
                }
                return Err(e);
            }
        };
        let etag = header_string(&resp, header::ETAG);
        let last_modified = header_string(&resp, header::LAST_MODIFIED);
        let body = leer_texto(resp).await?;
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

    /// Guarda la entrada sin hacer esperar a quien pidió el JSON: con la
    /// escritura atómica de siempre (temporal, `sync_all` y renombrado), pero
    /// en un hilo bloqueante, que sigue aunque el programa acabe justo
    /// después. Si falla, se avisa en el log y se vuelve a pedir la próxima vez.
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

    /// Espera a que terminen las escrituras de caché que quedaron en segundo
    /// plano (las pruebas y quien necesite leer la caché a continuación).
    pub async fn esperar_escrituras(&self) {
        loop {
            let acabada = self.escrituras.acabada.notified();
            tokio::pin!(acabada);
            // Se apunta antes de mirar la cuenta para no perder un aviso.
            acabada.as_mut().enable();
            if self.escrituras.en_curso.load(Ordering::SeqCst) == 0 {
                return;
            }
            acabada.await;
        }
    }

    /// Pruebas: deja `body` en la caché de `url` como recién pedido, para
    /// probar sin red lo que lee URLs fijas (el manifiesto de Mojang…).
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
        // Ningún nombre se resuelve (`SinRed`) y todo el tráfico va a un proxy
        // que tampoco se resuelve: así una IP literal no conecta directo, sino
        // que falla al buscar el proxy. Sin raíces de certificados: no hay
        // conexión que verificar y así no se leen del sistema (`send` lo crea
        // solo para armar la URL del error).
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

/// Como mucho tantas redirecciones seguidas por petición (las de reqwest).
const MAX_REDIRECCIONES: usize = 10;

/// Servidores (y sus subdominios) a los que se puede saltar desde otro host:
/// los de cada fuente (Modrinth, CurseForge, Mojang, Fabric, Quilt, Forge,
/// NeoForge, Adoptium, la actualización de Shard y las cuentas de Microsoft)
/// y los de GitHub y GitLab, cuyas descargas acaban en
/// `objects.githubusercontent.com` o `release-assets.githubusercontent.com`.
/// Es lo que tocan hoy las descargas, comprobado con `curl -sI -L`; un host
/// legítimo que falte se añade aquí. Redirigir al host de origen siempre vale.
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

/// Por qué no se sigue una redirección a `siguiente`, o `None` si se sigue;
/// `previas` son las URLs ya pedidas, la inicial incluida. Reglas:
/// - Nunca de https a otro esquema: la regla «solo https» mira la URL inicial
///   y un 302 a http se la saltaría.
/// - Solo al host de la URL inicial o a uno de `HOSTS_REDIRECCION` (o de
///   `extra`): un servidor comprometido no manda las descargas a cualquier
///   sitio.
/// - Con `credenciales` (la petición lleva `x-api-key`, `authorization`…)
///   solo al mismo origen: reqwest solo quita `authorization` y `cookie` al
///   cambiar de host, no el resto.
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

/// Sigue las redirecciones que permite `rechazo_de_redireccion`; las demás
/// son un error (con `stop()` el 302 llegaría como si fuera la respuesta).
fn politica_redirecciones(extra: Vec<String>, credenciales: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |intento| {
        match rechazo_de_redireccion(intento.previous(), intento.url(), &extra, credenciales) {
            None => intento.follow(),
            Some(motivo) => intento.error(motivo),
        }
    })
}

/// Si la petición lleva algo que no debe llegar a otro servidor.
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

/// Resolutor de nombres que siempre falla (modo `--offline`).
struct SinRed;

impl reqwest::dns::Resolve for SinRed {
    fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async { Err("no network (--offline)".into()) })
    }
}

/// Errores que fallarían igual al repetir: TLS, certificados, el propio
/// cliente (sin certificados del sistema no se puede crear) o una
/// redirección rechazada.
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

/// Lee el cuerpo de `resp` por trozos y corta en cuanto pasa de
/// `TOPE_CUERPO`: un servidor roto o hostil que no acaba de mandar no llena
/// la RAM. Un `content-length` que ya pasa del tope ni se empieza a leer.
/// El error es `InvalidInput`: no se reintenta.
pub(crate) async fn leer_cuerpo(mut resp: Response) -> Result<Vec<u8>> {
    let demasiado = |resp: &Response| {
        Error::InvalidInput(format!(
            "the response from {} exceeds {} MiB; discarded",
            resp.url(),
            TOPE_CUERPO >> 20
        ))
    };
    let anunciado = resp.content_length();
    if anunciado.is_some_and(|n| n > TOPE_CUERPO) {
        return Err(demasiado(&resp));
    }
    // El anunciado solo orienta la reserva; no se fía de él.
    let mut cuerpo = Vec::with_capacity(anunciado.unwrap_or(0).min(1 << 20) as usize);
    while let Some(trozo) = resp.chunk().await? {
        if (cuerpo.len() + trozo.len()) as u64 > TOPE_CUERPO {
            return Err(demasiado(&resp));
        }
        cuerpo.extend_from_slice(&trozo);
    }
    Ok(cuerpo)
}

/// Como `leer_cuerpo`, como texto UTF-8 (lo no válido se sustituye y un BOM
/// inicial se quita, como hace `Response::text`).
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

/// Pruebas: servidor que responde en texto plano a todo lo que llegue y
/// cuenta las conexiones. A su URL https:// le toca un error de TLS.
/// Lee el ClientHello antes de responder y no cierra hasta el EOF del
/// cliente: si quedaran datos sin leer, el cierre sería un RST, y Windows
/// descarta lo recibido (el cliente vería ConnectionReset, no TLS).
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

    #[tokio::test]
    async fn conexion_rechazada_da_connect() {
        // Un puerto que estaba libre y se cierra: nadie escucha.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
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
        // Como en auth/mc.rs: `check_status(resp)?.json()` con un cuerpo
        // completo que no es el JSON esperado. Reintentar no lo arregla.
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
        // Promete 100 bytes, manda 5 y cierra tras leer la petición.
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

    /// Resolver que nunca encuentra nada, como un DNS caído.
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

    // Los tests de `client()` necesitan que reqwest pueda construir el cliente
    // (certificados raíz del sistema); en CI de las tres plataformas los hay.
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

        // El cliente que se entrega a otros crates tampoco conecta.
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

        // Tampoco con una IP literal (no pasa por el resolutor de nombres).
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
        // La caché se guarda en segundo plano: hay que esperarla para revalidar.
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

    /// Nombres de los archivos de la caché (sin temporales sueltos).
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
        // La carpeta de la caché aún no existe (primer uso de la app).
        let cache = dir.path().join("http").join("cache");
        let http = Http::new(cache.clone(), false).with_retry(fast());
        let v: serde_json::Value = http.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["b"][1], 2);
        http.esperar_escrituras().await;

        // Un solo archivo, sin temporales, con la entrada completa.
        let nombres = archivos(&cache);
        assert_eq!(nombres.len(), 1, "{nombres:?}");
        assert!(nombres[0].ends_with(".json") && !nombres[0].starts_with('.'));
        let entrada: CacheEntry =
            serde_json::from_slice(&std::fs::read(cache.join(&nombres[0])).unwrap()).unwrap();
        assert_eq!(entrada.url, url);
        assert_eq!(entrada.body, r#"{"a":1,"b":[1,2]}"#);

        // Dentro del TTL no se vuelve a pedir; sin red se sirve igual.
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
        // Un archivo donde debería estar la carpeta de la caché.
        let ocupado = dir.path().join("cache");
        std::fs::write(&ocupado, b"x").unwrap();
        let http = Http::new(ocupado.clone(), false).with_retry(fast());
        let url = format!("{}/m.json", server.uri());
        let v: serde_json::Value = http.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["a"], 1);
        http.esperar_escrituras().await;
        assert_eq!(std::fs::read(&ocupado).unwrap(), b"x");
    }
}
