//! Propiedades de la red: lo que no se reintenta y cómo se clasifica un
//! cuerpo que no llega bien.

use std::time::Duration;

use proptest::prelude::*;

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
                        let file = Sha256File { url: &url, sha256: "00", size: None };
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
}
