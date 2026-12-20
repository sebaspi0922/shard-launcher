//! Redirects with the real client: they are followed across hosts and at most
//! 10 in a row. The downgrade from https to http is tested with the pure function
//! (`net::props`): setting up TLS here would be expensive.

use lcore::download::{DownloadTask, download_one};
use lcore::net::Http;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn redirige(a: String) -> ResponseTemplate {
    ResponseTemplate::new(302).insert_header("location", a)
}

fn tarea(url: String, dir: &std::path::Path) -> DownloadTask {
    DownloadTask {
        url,
        dest: dir.join("archivo"),
        sha1: None,
        size: None,
    }
}

/// `n` consecutive redirects on `srv`: /r/0 -> /r/1 -> ... -> /r/n, which answers.
async fn cadena(srv: &MockServer, n: usize) {
    for i in 0..n {
        Mock::given(method("GET"))
            .and(path(format!("/r/{i}")))
            .respond_with(redirige(format!("{}/r/{}", srv.uri(), i + 1)))
            .expect(1)
            .mount(srv)
            .await;
    }
    Mock::given(method("GET"))
        .and(path(format!("/r/{n}")))
        .respond_with(ResponseTemplate::new(200).set_body_string("fin"))
        .mount(srv)
        .await;
}

#[tokio::test]
async fn un_302_a_otro_host_por_http_se_sigue() {
    let a = MockServer::start().await;
    let b = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(redirige(format!("{}/y", b.uri())))
        .expect(1)
        .mount(&a)
        .await;
    Mock::given(method("GET"))
        .and(path("/y"))
        .respond_with(ResponseTemplate::new(200).set_body_string("hola"))
        .expect(1)
        .mount(&b)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let http = Http::new(dir.path().join("cache"), false);
    let t = tarea(format!("{}/x", a.uri()), dir.path());
    download_one(&http, &t).await.unwrap();
    assert_eq!(std::fs::read_to_string(&t.dest).unwrap(), "hola");
}

#[tokio::test]
async fn diez_redirecciones_se_siguen() {
    let srv = MockServer::start().await;
    cadena(&srv, 10).await;
    let dir = tempfile::tempdir().unwrap();
    let http = Http::new(dir.path().join("cache"), false);
    let t = tarea(format!("{}/r/0", srv.uri()), dir.path());
    download_one(&http, &t).await.unwrap();
    assert_eq!(std::fs::read_to_string(&t.dest).unwrap(), "fin");
}

#[tokio::test]
async fn once_redirecciones_dan_error_sin_reintentar() {
    let srv = MockServer::start().await;
    cadena(&srv, 11).await;
    let dir = tempfile::tempdir().unwrap();
    let http = Http::new(dir.path().join("cache"), false);
    let t = tarea(format!("{}/r/0", srv.uri()), dir.path());
    let err = download_one(&http, &t).await.unwrap_err();
    assert_eq!(err.kind(), "network");
    assert!(
        err.to_string()
            .contains("redirect not followed: more than 10 redirects"),
        "{err}"
    );
    assert!(!t.dest.exists());
    // Each /r/i was requested only once (`expect(1)`): a rejection is not
    // retried. And the final destination (/r/11) was never requested.
    let pedidas = srv.received_requests().await.unwrap();
    assert!(
        pedidas.iter().all(|p| p.url.path() != "/r/11"),
        "{pedidas:?}"
    );
}
