//! Cliente HTTP único: User-Agent propio, timeouts, reintentos con backoff y
//! caché de JSON con validación (ETag / Last-Modified) para trabajar sin red.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use reqwest::{RequestBuilder, Response, StatusCode, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::fsutil::{now_secs, read_json, write_json};
use crate::{Error, Result};

pub const USER_AGENT: &str = concat!(
    "Shard/",
    env!("CARGO_PKG_VERSION"),
    " (personal Minecraft launcher)"
);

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
}

/// El cliente y el cerrojo que serializa su construcción: sin él, varias
/// tareas que piden el cliente a la vez (`download_all` lanza una por
/// archivo) construirían uno cada una y descartarían todos menos uno.
#[derive(Debug, Default)]
struct ClientePerezoso {
    cliente: OnceLock<reqwest::Client>,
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

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// El cliente HTTP; si aún no existe, se intenta crear.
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
        let c = build_client()?;
        Ok(perezoso.cliente.get_or_init(|| c))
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

    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// Envía la petición que construye `build`, reintentando errores de
    /// conexión, 429 y 5xx (no los de TLS ni certificados). Devuelve la última
    /// respuesta sea cual sea su estado.
    pub async fn send(
        &self,
        build: impl Fn(&reqwest::Client) -> RequestBuilder,
    ) -> Result<Response> {
        let client = self.client()?;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let last = attempt >= self.retry.max_attempts;
            match build(client).send().await {
                Ok(resp) if !last && is_retryable(resp.status()) => {
                    let wait = retry_after(&resp).unwrap_or_else(|| self.retry.delay(attempt));
                    tracing::debug!(url = %resp.url(), status = %resp.status(), ?wait, "reintento");
                    tokio::time::sleep(wait.min(self.retry.max_delay * 3)).await;
                }
                Ok(resp) => return Ok(resp),
                Err(e) if !last && is_retryable_error(&e) => {
                    let wait = self.retry.delay(attempt);
                    tracing::debug!(error = %e, ?wait, "reintento por error de red");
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
        let resp = check_status(resp)?;
        let text = resp.text().await?;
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
                    tracing::warn!(%url, error = %e, "uso la copia en caché");
                    return Ok(valor);
                }
                return Err(e);
            }
        };

        if resp.status() == StatusCode::NOT_MODIFIED
            && let Some((mut entry, valor)) = cached.take()
        {
            entry.fetched_at = now_secs();
            let _ = write_json(&path, &entry).await;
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
                    tracing::warn!(%url, error = %e, "uso la copia en caché");
                    return Ok(valor);
                }
                return Err(e);
            }
        };
        let etag = header_string(&resp, header::ETAG);
        let last_modified = header_string(&resp, header::LAST_MODIFIED);
        let body = resp.text().await?;
        let value = serde_json::from_str::<T>(&body).map_err(|e| Error::json(url, e))?;
        let entry = CacheEntry {
            url: url.into(),
            etag,
            last_modified,
            fetched_at: now_secs(),
            body,
        };
        if let Err(e) = write_json(&path, &entry).await {
            tracing::warn!(%url, error = %e, "no se pudo guardar en caché");
        }
        Ok(value)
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
        write_json(&self.cache_path(url), &entry).await.unwrap();
    }

    fn cache_path(&self, url: &str) -> PathBuf {
        let hash = hex::encode(Sha256::digest(url.as_bytes()));
        self.cache_dir.join(format!("{}.json", &hash[..32]))
    }
}

fn build_client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
}

/// Errores que fallarían igual al repetir: TLS, certificados o el propio
/// cliente (sin certificados del sistema no se puede crear).
pub(crate) fn is_permanent(e: &reqwest::Error) -> bool {
    e.is_builder() || crate::error::classify_net(e).is_some_and(|c| c.is_permanent())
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
pub(crate) async fn servidor_texto_plano() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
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
pub(crate) mod servidor;
#[cfg(test)]
mod props;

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
            err.to_string().starts_with("no se pudo conectar con 127.0.0.1"),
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
        assert!(err.to_string().contains("tardó demasiado"), "{err}");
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
        assert!(err.to_string().starts_with("error de red: "), "{err}");
        assert!(!err.to_string().contains("se cortó"), "{err}");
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
        assert!(err.to_string().contains("se cortó a medias"), "{err}");
    }

    /// Resolver que nunca encuentra nada, como un DNS caído.
    struct SinDns;

    impl reqwest::dns::Resolve for SinDns {
        fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
            Box::pin(async {
                Err(std::io::Error::other("Name or service not known").into())
            })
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
            err.to_string().starts_with("no se pudo encontrar no-existe.test"),
            "{err}"
        );
        assert!(err.detail().contains("Name or service not known"), "{}", err.detail());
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
        let http = Http::new(dir.path().into(), false)
            .with_retry(fast());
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
        let http = Http::new(dir.path().into(), false)
            .with_retry(fast());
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
        let http = Http::new(dir.path().into(), false)
            .with_retry(fast());
        let v: serde_json::Value = http.get_json_cached(&url, Duration::ZERO).await.unwrap();
        assert_eq!(v["a"], 1);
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
}
