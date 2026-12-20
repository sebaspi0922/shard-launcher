//! Network properties: what is not retried and how a body that does not arrive
//! properly is classified.

use std::time::Duration;

use proptest::prelude::*;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::servidor::servidor;
use super::*;
use crate::download::{DownloadTask, Sha256File, download_one, download_sha256};
use crate::proptest_util::config;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn politica(intentos: u32) -> RetryPolicy {
    RetryPolicy {
        max_attempts: intentos,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
    }
}

/// Bodies of a 200 response that are not a `Vec<u32>` in JSON.
fn cuerpo_que_no_encaja() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("<html>mantenimiento</html>".to_owned()),
        Just(String::new()),
        Just(r#"{"a":[1]}"#.to_owned()),
        Just(r#""texto""#.to_owned()),
        Just("[1,2".to_owned()),
        Just("[-1]".to_owned()),
        Just("[1.5]".to_owned()),
        "[ -~]{0,40}",
    ]
    .prop_filter("tiene que no encajar", |c| {
        serde_json::from_str::<Vec<u32>>(c).is_err()
    })
}

/// HTTP error statuses: the ones that matter fixed (408, 429, 403, 404, 500, 503)
/// and the rest of the 400..600 range.
fn estado_de_error() -> impl Strategy<Value = u16> {
    prop_oneof![
        Just(408u16),
        Just(429),
        Just(403),
        Just(404),
        Just(500),
        Just(503),
        400u16..600,
    ]
}

/// A TLS error (https against a plain-text server) costs a single connection, with
/// any retry policy and through any path: `send`, `get_json`, `download_one` or
/// `download_sha256`. The four paths are enumerated with 1 to 5 attempts (not
/// sampled: an uncovered path would let the same bug through in it).
#[test]
fn un_error_de_tls_cuesta_una_conexion() {
    for camino in 0u8..4 {
        for intentos in 1u32..=5 {
            let dir = tempfile::tempdir().unwrap();
            let (err, conexiones) = rt().block_on(async {
                let (url, cuenta) = servidor_texto_plano().await;
                let http =
                    Http::new(dir.path().join("cache"), false).with_retry(politica(intentos));
                let err = match camino {
                    0 => http.send(|c| c.get(&url)).await.map(|_| ()).unwrap_err(),
                    1 => http.get_json::<serde_json::Value>(&url).await.unwrap_err(),
                    2 => {
                        let task = DownloadTask {
                            url: url.clone(),
                            dest: dir.path().join("a.jar"),
                            sha1: None,
                            size: None,
                        };
                        download_one(&http, &task).await.unwrap_err()
                    }
                    _ => {
                        let file = Sha256File {
                            url: &url,
                            sha256: "00",
                            size: None,
                        };
                        download_sha256(&http, &file, &dir.path().join("b.bin"), |_, _| {})
                            .await
                            .unwrap_err()
                    }
                };
                (err, cuenta.load(std::sync::atomic::Ordering::SeqCst))
            });
            let caso = format!("camino {camino}, {intentos} intentos");
            assert_eq!(err.kind(), "network", "{caso}");
            assert_eq!(err.cause(), Some("tls"), "{caso}: {}", err.detail());
            assert_eq!(conexiones, 1, "{caso}");
        }
    }
}

proptest! {
    #![proptest_config(config(12))]

    /// A body that arrives whole but is not the expected JSON is not a cut-off download:
    /// no cause (`cause` absent), not the word "se cortó" (it was cut off), and a single
    /// request. With `get_json` it is `Error::Json`.
    #[test]
    fn un_json_que_no_encaja_no_es_un_corte(cuerpo in cuerpo_que_no_encaja()) {
        let dir = tempfile::tempdir().unwrap();
        let (err, json, peticiones) = rt().block_on(async {
            let srv = servidor().await;
            let url = srv.url(&format!("/hex/{}", hex::encode(cuerpo.as_bytes())));
            let http = Http::new(dir.path().join("cache"), false).with_retry(politica(3));
            let resp = http.send(|c| c.get(&url)).await.unwrap();
            let err: Error = check_status(resp)
                .unwrap()
                .json::<Vec<u32>>()
                .await
                .unwrap_err()
                .into();
            let json = http.get_json::<Vec<u32>>(&url).await.unwrap_err();
            (err, json, srv.peticiones())
        });
        prop_assert_eq!(err.kind(), "network");
        prop_assert_eq!(err.cause(), None, "{}", err.detail());
        prop_assert!(!err.to_string().contains("was cut off"), "{err}");
        prop_assert!(matches!(json, Error::Json { .. }), "{json:?}");
        prop_assert_eq!(peticiones, 2);
    }

    /// If the server cuts the connection in the middle of the promised body, whatever
    /// the body (even valid JSON), the cause is `interrupted` when reading it as bytes
    /// or as JSON.
    #[test]
    fn un_cuerpo_cortado_es_interrupted(
        cuerpo in prop_oneof![cuerpo_que_no_encaja(), Just("[1,2,3]".to_owned())],
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = rt().block_on(async {
            let srv = servidor().await;
            let url = srv.url(&format!("/corta/{}", hex::encode(cuerpo.as_bytes())));
            let http = Http::new(dir.path().join("cache"), false).with_retry(politica(3));
            let a = http.send(|c| c.get(&url)).await.unwrap().bytes().await.unwrap_err();
            let b = http
                .send(|c| c.get(&url))
                .await
                .unwrap()
                .json::<Vec<u32>>()
                .await
                .unwrap_err();
            (Error::from(a), Error::from(b))
        });
        for e in [a, b] {
            prop_assert_eq!(e.cause(), Some("interrupted"), "{}", e.detail());
            prop_assert!(e.to_string().contains("was cut off"), "{e}");
        }
    }

    /// With a usable copy, a transient server failure (408, 429 or 5xx) is never worse
    /// than having no network: the copy is returned and kept on disk. Other errors (403,
    /// 404...) are still errors.
    #[test]
    fn con_copia_un_fallo_pasajero_sirve_la_copia(
        estado in estado_de_error(),
        copia in proptest::collection::vec(any::<u32>(), 0..6),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let cuerpo = serde_json::to_string(&copia).unwrap();
        let (res, guardado) = rt().block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(estado))
                .mount(&server)
                .await;
            let url = format!("{}/x.json", server.uri());
            let http = Http::new(dir.path().join("cache"), false).with_retry(politica(2));
            http.seed_cache(&url, &cuerpo).await;
            let res = http.get_json_cached::<Vec<u32>>(&url, Duration::ZERO).await;
            (res, cuerpo_en_cache(&http, &url).await)
        });
        if estado == 408 || estado == 429 || estado >= 500 {
            prop_assert_eq!(res.unwrap(), copia, "estado {}", estado);
        } else {
            prop_assert!(
                matches!(res, Err(Error::HttpStatus { status, .. }) if status == estado),
                "estado {estado}: {res:?}"
            );
        }
        prop_assert_eq!(guardado.as_deref(), Some(cuerpo.as_str()));
    }

    /// A copy that no longer fits the type (the structure changed between versions)
    /// blocks nothing: with a healthy network it is requested again and the cache is
    /// repaired, even if its TTL has not expired.
    #[test]
    fn una_copia_ilegible_se_repara_con_red(viejo in cuerpo_que_no_encaja()) {
        let dir = tempfile::tempdir().unwrap();
        let (res, peticiones, guardado) = rt().block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(200).set_body_string("[1,2,3]"))
                .mount(&server)
                .await;
            let url = format!("{}/x.json", server.uri());
            let http = Http::new(dir.path().join("cache"), false).with_retry(politica(2));
            http.seed_cache(&url, &viejo).await;
            let res = http
                .get_json_cached::<Vec<u32>>(&url, Duration::from_secs(3600))
                .await;
            let peticiones = server.received_requests().await.unwrap().len();
            (res, peticiones, cuerpo_en_cache(&http, &url).await)
        });
        prop_assert_eq!(res.unwrap(), vec![1, 2, 3]);
        prop_assert_eq!(peticiones, 1);
        prop_assert_eq!(guardado.as_deref(), Some("[1,2,3]"));
    }

    /// An unreadable copy without a network (offline or refused connection) gives the
    /// network error, not a `Json` that says nothing about what is happening; and with a
    /// failing server it is not swapped for the copy's error.
    #[test]
    fn una_copia_ilegible_sin_red_da_error_de_red(
        viejo in cuerpo_que_no_encaja(),
        estado in estado_de_error(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (offline, rechazada, con_estado) = rt().block_on(async {
            let cache = dir.path().join("cache");
            let puerto = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let caida = format!("http://127.0.0.1:{puerto}/x.json");
            let sin_red = Http::new(cache.clone(), true);
            sin_red.seed_cache(&caida, &viejo).await;
            let offline = sin_red
                .get_json_cached::<Vec<u32>>(&caida, Duration::from_secs(3600))
                .await;
            let con_red = Http::new(cache.clone(), false).with_retry(politica(1));
            let rechazada = con_red
                .get_json_cached::<Vec<u32>>(&caida, Duration::ZERO)
                .await;

            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(estado))
                .mount(&server)
                .await;
            let url = format!("{}/y.json", server.uri());
            con_red.seed_cache(&url, &viejo).await;
            let con_estado = con_red.get_json_cached::<Vec<u32>>(&url, Duration::ZERO).await;
            (offline, rechazada, con_estado)
        });
        prop_assert!(matches!(offline, Err(Error::Offline { .. })), "{offline:?}");
        prop_assert!(
            matches!(&rechazada, Err(e) if e.kind() == "network"),
            "{rechazada:?}"
        );
        prop_assert!(
            matches!(con_estado, Err(Error::HttpStatus { status, .. }) if status == estado),
            "{con_estado:?}"
        );
    }

    /// A body that does not fit is never cached: neither without a previous copy (the
    /// file is not created) nor with one (the earlier one stays).
    #[test]
    fn un_cuerpo_que_no_encaja_no_llega_a_la_cache(nuevo in cuerpo_que_no_encaja()) {
        let dir = tempfile::tempdir().unwrap();
        let (sin_copia, guardado_sin, con_copia, guardado_con) = rt().block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(200).set_body_string(nuevo.clone()))
                .mount(&server)
                .await;
            let http = Http::new(dir.path().join("cache"), false).with_retry(politica(2));
            let a = format!("{}/a.json", server.uri());
            let sin_copia = http.get_json_cached::<Vec<u32>>(&a, Duration::ZERO).await;
            let guardado_sin = cuerpo_en_cache(&http, &a).await;
            let b = format!("{}/b.json", server.uri());
            http.seed_cache(&b, "[7]").await;
            let con_copia = http.get_json_cached::<Vec<u32>>(&b, Duration::ZERO).await;
            (sin_copia, guardado_sin, con_copia, cuerpo_en_cache(&http, &b).await)
        });
        prop_assert!(matches!(sin_copia, Err(Error::Json { .. })), "{sin_copia:?}");
        prop_assert_eq!(guardado_sin, None);
        prop_assert!(matches!(con_copia, Err(Error::Json { .. })), "{con_copia:?}");
        prop_assert_eq!(guardado_con.as_deref(), Some("[7]"));
    }
}

/// The body saved in the cache of `url`, if there is a readable entry (after waiting
/// for the writes left in the background).
async fn cuerpo_en_cache(http: &Http, url: &str) -> Option<String> {
    http.esperar_escrituras().await;
    let texto = std::fs::read_to_string(http.cache_path(url)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&texto).ok()?;
    v["body"].as_str().map(str::to_owned)
}

/// An http or https URL on one of a few hosts (from the list, from outside, and with
/// suffix traps), so that they repeat.
fn url_de_prueba() -> impl Strategy<Value = reqwest::Url> {
    const HOSTS: &[&str] = &[
        "github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
        "api.modrinth.com",
        "GitHub.com",
        "127.0.0.1:8080",
        "127.0.0.1:9090",
        "ejemplo.org",
        "xgithub.com",
        "githubusercontent.com.ejemplo.org",
    ];
    (any::<bool>(), prop::sample::select(HOSTS), 0u8..3).prop_map(|(https, host, n)| {
        let esquema = if https { "https" } else { "http" };
        reqwest::Url::parse(&format!("{esquema}://{host}/r/{n}")).unwrap()
    })
}

/// The hosts of `url_de_prueba` that are in the list, written apart from the
/// implementation.
fn en_la_lista(url: &reqwest::Url) -> bool {
    matches!(
        url.host_str(),
        Some(
            "github.com"
                | "objects.githubusercontent.com"
                | "release-assets.githubusercontent.com"
                | "api.modrinth.com"
        )
    )
}

fn al_host_original(previas: &[reqwest::Url], siguiente: &reqwest::Url) -> bool {
    previas[0].host_str() == siguiente.host_str()
}

fn al_origen_original(previas: &[reqwest::Url], siguiente: &reqwest::Url) -> bool {
    previas[0].scheme() == siguiente.scheme()
        && previas[0].host_str() == siguiente.host_str()
        && previas[0].port_or_known_default() == siguiente.port_or_known_default()
}

proptest! {
    #![proptest_config(config(512))]

    /// The redirect is followed if and only if nothing requested before went over https
    /// and now it drops to http, there are fewer than 10 hops and it goes to the origin
    /// host or to one in the list. `previas` carries the initial URL, so the hops are
    /// one less.
    #[test]
    fn una_redireccion_nunca_baja_de_https_ni_sale_de_la_lista(
        previas in prop::collection::vec(url_de_prueba(), 1..=14),
        siguiente in url_de_prueba(),
    ) {
        let saltos = previas.len() - 1;
        let hubo_https = previas.iter().any(|u| u.scheme() == "https");
        let baja = hubo_https && siguiente.scheme() == "http";
        let conocido = en_la_lista(&siguiente) || al_host_original(&previas, &siguiente);
        prop_assert_eq!(
            rechazo_de_redireccion(&previas, &siguiente, &[], false).is_none(),
            !baja && saltos < 10 && conocido,
            "{:?} -> {}", previas.iter().map(|u| u.as_str()).collect::<Vec<_>>(), siguiente
        );
    }

    /// With credentials it is only followed to the same origin (and with the same https
    /// and hop rules), whether or not the host is in the list.
    #[test]
    fn con_credenciales_solo_se_redirige_al_mismo_origen(
        previas in prop::collection::vec(url_de_prueba(), 1..=14),
        siguiente in url_de_prueba(),
    ) {
        let saltos = previas.len() - 1;
        let hubo_https = previas.iter().any(|u| u.scheme() == "https");
        let baja = hubo_https && siguiente.scheme() == "http";
        prop_assert_eq!(
            rechazo_de_redireccion(&previas, &siguiente, &[], true).is_none(),
            !baja && saltos < 10 && al_origen_original(&previas, &siguiente),
            "{:?} -> {}", previas.iter().map(|u| u.as_str()).collect::<Vec<_>>(), siguiente
        );
    }
}

/// The cases that matter, by hand: GitHub keeps working.
#[test]
fn redirecciones_de_github_y_bajadas_a_http() {
    let u = |s: &str| reqwest::Url::parse(s).unwrap();
    let ok = |previas: &[reqwest::Url], s: &str| {
        rechazo_de_redireccion(previas, &u(s), &[], false).is_none()
    };
    let github = [u("https://github.com/a/b/releases/download/v1/x.mrpack")];
    assert!(ok(&github, "https://objects.githubusercontent.com/x"));
    assert!(ok(
        &github,
        "https://release-assets.githubusercontent.com/x"
    ));
    assert!(!ok(&github, "http://objects.githubusercontent.com/x"));
    // Outside the list, or with the name of one in the list as a trap.
    assert!(!ok(&github, "https://ejemplo.org/x"));
    assert!(!ok(&github, "https://xgithubusercontent.com/x"));
    assert!(!ok(&github, "https://githubusercontent.com.ejemplo.org/x"));
    assert!(!ok(&github, "https://127.0.0.1/x"));
    // Once on https, it does not go back to http later either.
    let cadena = [
        u("http://a.test/1"),
        u("https://b.test/2"),
        u("https://c.test/3"),
    ];
    assert!(!ok(&cadena, "http://a.test/4"));
    assert!(ok(&cadena[..1], "https://a.test/2"));
    // The initial one and 9 hops: the tenth is missing, which is followed; the eleventh
    // is not.
    let diez: Vec<_> = (0..10).map(|i| u(&format!("http://a.test/{i}"))).collect();
    assert!(ok(&diez, "http://a.test/10"));
    let once: Vec<_> = (0..11).map(|i| u(&format!("http://a.test/{i}"))).collect();
    assert!(!ok(&once, "http://a.test/11"));
    // An extra host (tests) is valid too.
    assert!(
        rechazo_de_redireccion(
            &github,
            &u("https://ejemplo.org/x"),
            &["EJEMPLO.org".into()],
            false
        )
        .is_none()
    );
}

proptest! {
    // Each case reads up to a few dozen MiB over loopback.
    #![proptest_config(config(12))]

    /// An endless body (with or without `content-length`, which lies or not) does not
    /// fill the RAM: reading it as JSON (with and without a cache) or as a Maven SHA-1
    /// gives an invalid-input error, leaves no copy in the cache and the server does not
    /// get to send everything it had (with a full read, it does).
    #[test]
    fn un_cuerpo_sin_fin_no_se_lee_entero(
        camino in 0u8..3,
        anuncia in prop_oneof![Just(0u64), Just(TOPE_CUERPO + 1), Just(1u64 << 40), Just(u64::MAX / 2)],
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (err, servidos) = rt().block_on(async {
            let srv = servidor().await;
            let url = srv.url(&format!("/infinito/{anuncia}"));
            let http = Http::new(dir.path().join("cache"), false).with_retry(politica(1));
            let err = tokio::time::timeout(Duration::from_secs(20), async {
                match camino {
                    0 => http.get_json::<serde_json::Value>(&url).await.map(|_| ()),
                    1 => http
                        .get_json_cached::<serde_json::Value>(&url, Duration::ZERO)
                        .await
                        .map(|_| ()),
                    _ => crate::download::maven_sha1(&http, &url).await.map(|_| ()),
                }
            })
            .await
            .expect("la lectura no terminó")
            .unwrap_err();
            http.esperar_escrituras().await;
            (err, srv.max_servidos())
        });
        prop_assert_eq!(err.kind(), "invalid_input", "{}", err);
        prop_assert!(
            servidos < super::servidor::TOPE_INFINITO,
            "el servidor mandó {servidos} bytes: se leyó el cuerpo entero"
        );
        prop_assert!(
            std::fs::read_dir(dir.path().join("cache")).map_or(true, |mut d| d.next().is_none()),
            "quedó algo en la caché"
        );
    }
}

/// At the edge: a JSON of exactly `TOPE_CUERPO` bytes is read and one of a byte more
/// is not. Without `content-length` (hand-made server, `/relleno`), so the cut is
/// decided by the chunked read; with `content-length` (wiremock), the header already
/// suffices to reject the one-byte-larger one.
#[test]
fn el_tope_es_exacto() {
    let dir = tempfile::tempdir().unwrap();
    let (justo, pasado, pasado_anunciado) = rt().block_on(async {
        let srv = servidor().await;
        let http = Http::new(dir.path().join("cache"), false).with_retry(politica(1));
        let justo = http
            .get_json::<Vec<u32>>(&srv.url(&format!("/relleno/{TOPE_CUERPO}")))
            .await;
        let pasado = http
            .get_json::<Vec<u32>>(&srv.url(&format!("/relleno/{}", TOPE_CUERPO + 1)))
            .await;
        let server = MockServer::start().await;
        let mut v = vec![b' '; (TOPE_CUERPO + 1) as usize];
        v[0] = b'[';
        *v.last_mut().unwrap() = b']';
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(v))
            .mount(&server)
            .await;
        let pasado_anunciado = http
            .get_json::<Vec<u32>>(&format!("{}/x", server.uri()))
            .await;
        (justo, pasado, pasado_anunciado)
    });
    assert_eq!(justo.unwrap(), Vec::<u32>::new());
    for err in [pasado.unwrap_err(), pasado_anunciado.unwrap_err()] {
        assert_eq!(err.kind(), "invalid_input", "{err}");
    }
}

/// A JSON with an initial BOM is still read (as before with `Response::text`).
#[test]
fn un_json_con_bom_se_lee() {
    let dir = tempfile::tempdir().unwrap();
    let mut cuerpo = vec![0xEF, 0xBB, 0xBF];
    cuerpo.extend_from_slice(b"[1,2]");
    let v = rt().block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(cuerpo))
            .mount(&server)
            .await;
        let http = Http::new(dir.path().join("cache"), false).with_retry(politica(1));
        http.get_json::<Vec<u32>>(&format!("{}/x", server.uri()))
            .await
    });
    assert_eq!(v.unwrap(), vec![1, 2]);
}
