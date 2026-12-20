//! Preloading the HTTP client: it leaves the client ready without network or connections
//! and does nothing with `--offline`.

use lcore::net::Http;
use shard_ui::backend::precalentar_http;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap()
}

#[test]
fn con_red_deja_el_cliente_listo() {
    let dir = tempfile::tempdir().unwrap();
    let http = Http::new(dir.path().join("cache"), false);
    assert!(!http.client_listo());
    let rt = rt();
    assert!(rt.block_on(precalentar_http(&http, rt.handle())).unwrap());
    assert!(http.client_listo());
}

#[test]
fn la_copia_comparte_el_cliente_precalentado() {
    let dir = tempfile::tempdir().unwrap();
    let http = Http::new(dir.path().join("cache"), false);
    let copia = http.clone();
    let rt = rt();
    rt.block_on(precalentar_http(&copia, rt.handle())).unwrap();
    assert!(http.client_listo());
}

#[test]
fn sin_red_no_construye_nada() {
    let dir = tempfile::tempdir().unwrap();
    let http = Http::new(dir.path().join("cache"), true);
    let rt = rt();
    assert!(!rt.block_on(precalentar_http(&http, rt.handle())).unwrap());
    assert!(!http.client_listo());
}
