//! Propiedades de la red: lo que no se reintenta y cómo se clasifica un
//! cuerpo que no llega bien.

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

/// Cuerpos de una respuesta 200 que no son un `Vec<u32>` en JSON.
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

/// Estados de error HTTP: los que importan fijos (408, 429, 403, 404, 500,
/// 503) y el resto del rango 400..600.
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

/// Un error de TLS (https contra un servidor en texto plano) cuesta una
/// sola conexión, con cualquier política de reintentos y por cualquier
/// camino: `send`, `get_json`, `download_one` o `download_sha256`. Se
/// enumeran los cuatro caminos con 1 a 5 intentos (no se muestrean: un
/// camino sin cubrir dejaría pasar el mismo bug en él).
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

    /// Un cuerpo que llega entero pero no es el JSON esperado no es una
    /// descarga cortada: sin causa (`cause` ausente), ni una palabra de
    /// «se cortó», y una sola petición. Con `get_json` es `Error::Json`.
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
        prop_assert!(!err.to_string().contains("se cortó"), "{err}");
        prop_assert!(matches!(json, Error::Json { .. }), "{json:?}");
        prop_assert_eq!(peticiones, 2);
    }

    /// Si el servidor corta la conexión a mitad del cuerpo prometido, sea el
    /// cuerpo que sea (incluso un JSON válido), la causa es `interrupted` al
    /// leerlo como bytes o como JSON.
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
            prop_assert!(e.to_string().contains("se cortó a medias"), "{e}");
        }
    }

    /// Con una copia que sirve, un fallo pasajero del servidor (408, 429 o
    /// 5xx) nunca es peor que no tener red: se devuelve la copia y se
    /// conserva en disco. Los demás errores (403, 404…) siguen siendo error.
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

    /// Una copia que ya no encaja con el tipo (cambió la estructura entre
    /// versiones) no bloquea nada: con red sana se vuelve a pedir y la caché
    /// queda reparada, aunque su TTL no haya vencido.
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

    /// Una copia ilegible sin red (offline o conexión rechazada) da el error
    /// de red, no un `Json` que no dice nada de lo que pasa; y con un
    /// servidor que falla no se cambia por el error de la copia.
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

    /// Nunca se guarda en caché un cuerpo que no encaja: ni sin copia previa
    /// (no se crea el archivo) ni con ella (se queda la de antes).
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

/// El cuerpo guardado en la caché de `url`, si hay entrada legible (tras
/// esperar a las escrituras que quedaron en segundo plano).
async fn cuerpo_en_cache(http: &Http, url: &str) -> Option<String> {
    http.esperar_escrituras().await;
    let texto = std::fs::read_to_string(http.cache_path(url)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&texto).ok()?;
    v["body"].as_str().map(str::to_owned)
}

/// Una URL de http o https en uno de unos pocos hosts (de la lista, de fuera
/// y con trampas de sufijo), para que se repitan.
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

/// Los hosts de `url_de_prueba` que están en la lista, escritos aparte de la
/// implementación.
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

    /// Se sigue la redirección si y solo si nada de lo pedido antes iba por
    /// https y ahora se baja a http, van menos de 10 saltos y se va al host
    /// de origen o a uno de la lista. `previas` lleva la URL inicial, así que
    /// los saltos son uno menos.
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

    /// Con credenciales solo se sigue al mismo origen (y con las mismas
    /// reglas de https y de saltos), esté o no el host en la lista.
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

/// Los casos que importan, a mano: GitHub sigue funcionando.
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
    // Fuera de la lista, o con el nombre de uno de la lista como trampa.
    assert!(!ok(&github, "https://ejemplo.org/x"));
    assert!(!ok(&github, "https://xgithubusercontent.com/x"));
    assert!(!ok(&github, "https://githubusercontent.com.ejemplo.org/x"));
    assert!(!ok(&github, "https://127.0.0.1/x"));
    // Una vez en https, tampoco se vuelve a http más adelante.
    let cadena = [
        u("http://a.test/1"),
        u("https://b.test/2"),
        u("https://c.test/3"),
    ];
    assert!(!ok(&cadena, "http://a.test/4"));
    assert!(ok(&cadena[..1], "https://a.test/2"));
    // La inicial y 9 saltos: falta el décimo, que se sigue; el undécimo no.
    let diez: Vec<_> = (0..10).map(|i| u(&format!("http://a.test/{i}"))).collect();
    assert!(ok(&diez, "http://a.test/10"));
    let once: Vec<_> = (0..11).map(|i| u(&format!("http://a.test/{i}"))).collect();
    assert!(!ok(&once, "http://a.test/11"));
    // Un host extra (pruebas) también vale.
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
    // Cada caso lee hasta unas decenas de MiB de loopback.
    #![proptest_config(config(12))]

    /// Un cuerpo sin fin (con o sin `content-length`, que miente o no) no
    /// llena la RAM: leerlo como JSON (con y sin caché) o como SHA-1 de Maven
    /// da un error de entrada no válida, no deja copia en caché y el
    /// servidor no llega a mandar todo lo que tenía (con la lectura entera,
    /// sí lo manda).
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

/// En el borde: un JSON de justo `TOPE_CUERPO` bytes se lee y uno de un byte
/// más no. Sin `content-length` (servidor a mano, `/relleno`), así que el
/// corte lo decide la lectura por trozos; con `content-length` (wiremock), la
/// cabecera ya basta para rechazar el de un byte más.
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

/// Un JSON con BOM inicial se sigue leyendo (como antes con `Response::text`).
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
