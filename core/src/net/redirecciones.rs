//! Redirecciones con servidores simulados: solo se siguen a hosts conocidos y
//! las cabeceras de credenciales (`x-api-key`) no salen del origen original.

use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::content::{get_json_keyed, post_json};
use crate::download::{DownloadTask, download_one};

fn http(dir: &std::path::Path) -> Http {
    Http::new(dir.join("cache"), false).with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
    })
}

/// La misma URL con `localhost` en vez de `127.0.0.1`: otro host, mismo servidor.
fn con_localhost(uri: &str) -> String {
    uri.replace("127.0.0.1", "localhost")
}

async fn redirige(desde: &MockServer, ruta: &str, a: String) {
    Mock::given(method("GET"))
        .and(path(ruta))
        .respond_with(ResponseTemplate::new(302).insert_header("location", a))
        .mount(desde)
        .await;
}

async fn responde_json(en: &MockServer, ruta: &str) {
    Mock::given(method("GET"))
        .and(path(ruta))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(en)
        .await;
}

fn con_clave(r: &Request) -> bool {
    r.headers.contains_key("x-api-key")
}

#[tokio::test]
async fn una_redireccion_a_un_host_fuera_de_la_lista_no_se_sigue() {
    let (a, b) = (MockServer::start().await, MockServer::start().await);
    redirige(&a, "/x", format!("{}/y", con_localhost(&b.uri()))).await;
    responde_json(&b, "/y").await;
    let dir = tempfile::tempdir().unwrap();
    let err = http(dir.path())
        .get_json::<Value>(&format!("{}/x", a.uri()))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("no se siguió la redirección"),
        "{err}"
    );
    assert!(b.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn una_redireccion_sin_credenciales_a_otro_puerto_del_mismo_host_se_sigue() {
    let (a, b) = (MockServer::start().await, MockServer::start().await);
    redirige(&a, "/x", format!("{}/y", b.uri())).await;
    responde_json(&b, "/y").await;
    let dir = tempfile::tempdir().unwrap();
    let v: Value = http(dir.path())
        .get_json(&format!("{}/x", a.uri()))
        .await
        .unwrap();
    assert_eq!(v, json!({"ok": true}));
}

#[tokio::test]
async fn x_api_key_llega_al_primer_servidor_y_no_al_segundo() {
    let (a, b) = (MockServer::start().await, MockServer::start().await);
    redirige(&a, "/x", format!("{}/y", b.uri())).await;
    responde_json(&b, "/y").await;
    let dir = tempfile::tempdir().unwrap();
    let err = get_json_keyed::<Value>(&http(dir.path()), &format!("{}/x", a.uri()), "secreta")
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("no se siguió la redirección"),
        "{err}"
    );
    let del_primero = a.received_requests().await.unwrap();
    assert_eq!(del_primero.len(), 1);
    assert!(con_clave(&del_primero[0]));
    assert!(b.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn x_api_key_en_un_post_tampoco_llega_al_segundo_servidor() {
    let (a, b) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("POST"))
        .and(path("/x"))
        .respond_with(
            ResponseTemplate::new(307).insert_header("location", format!("{}/y", b.uri())),
        )
        .mount(&a)
        .await;
    Mock::given(method("POST"))
        .and(path("/y"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(&b)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let res = post_json::<Value>(
        &http(dir.path()),
        &format!("{}/x", a.uri()),
        &json!({"ids": [1]}),
        Some("secreta"),
    )
    .await;
    assert!(res.is_err(), "{res:?}");
    assert!(b.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn x_api_key_se_mantiene_en_una_redireccion_al_mismo_origen() {
    let a = MockServer::start().await;
    redirige(&a, "/x", format!("{}/y", a.uri())).await;
    Mock::given(method("GET"))
        .and(path("/y"))
        .and(header("x-api-key", "secreta"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(&a)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let v: Value = get_json_keyed(&http(dir.path()), &format!("{}/x", a.uri()), "secreta")
        .await
        .unwrap();
    assert_eq!(v, json!({"ok": true}));
}

async fn sirve_bytes(en: &MockServer, ruta: &str, bytes: &[u8]) {
    Mock::given(method("GET"))
        .and(path(ruta))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_vec()))
        .mount(en)
        .await;
}

#[tokio::test]
async fn una_descarga_redirigida_a_un_host_de_la_lista_baja_bien() {
    let (a, b) = (MockServer::start().await, MockServer::start().await);
    redirige(&a, "/x", format!("{}/y", con_localhost(&b.uri()))).await;
    sirve_bytes(&b, "/y", b"contenido").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("bajado.bin");
    let http = http(dir.path()).with_hosts_de_redireccion(vec!["localhost".into()]);
    let task = DownloadTask {
        url: format!("{}/x", a.uri()),
        dest: dest.clone(),
        sha1: None,
        size: None,
    };
    download_one(&http, &task).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"contenido");
}

#[tokio::test]
async fn una_descarga_redirigida_fuera_de_la_lista_falla_y_no_deja_archivo() {
    let (a, b) = (MockServer::start().await, MockServer::start().await);
    redirige(&a, "/x", format!("{}/y", con_localhost(&b.uri()))).await;
    sirve_bytes(&b, "/y", b"contenido").await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("bajado.bin");
    let task = DownloadTask {
        url: format!("{}/x", a.uri()),
        dest: dest.clone(),
        sha1: None,
        size: None,
    };
    let err = download_one(&http(dir.path()), &task).await.unwrap_err();
    assert!(
        err.to_string().contains("no se siguió la redirección"),
        "{err}"
    );
    assert!(!dest.exists());
    assert!(b.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn una_cadena_con_un_salto_fuera_de_la_lista_se_corta_ahi() {
    // A (origen) -> localhost (permitido) -> [::1], que no es el origen ni
    // está en la lista, aunque el salto anterior sí lo estuviera.
    let (a, b) = (MockServer::start().await, MockServer::start().await);
    redirige(&a, "/x", format!("{}/y", con_localhost(&b.uri()))).await;
    redirige(&b, "/y", "http://[::1]:9/z".into()).await;
    let dir = tempfile::tempdir().unwrap();
    let http = http(dir.path()).with_hosts_de_redireccion(vec!["localhost".into()]);
    let err = http
        .get_json::<Value>(&format!("{}/x", a.uri()))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("no se siguió la redirección"),
        "{err}"
    );
}
