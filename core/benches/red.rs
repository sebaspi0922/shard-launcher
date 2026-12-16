//! Cliente HTTP: lo que cuesta crear `Http` al abrir el núcleo. Sin red:
//! `new` solo prepara el estado; el cliente (`reqwest` con sus certificados)
//! se construye con `client()`, así que hay dos casos.

use criterion::{Criterion, criterion_group, criterion_main};
use lcore::net::Http;

fn http(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let mut g = c.benchmark_group("net");
    // Lo que paga cada orden al abrir el núcleo, use red o no.
    g.bench_function("http_new", |b| {
        b.iter(|| Http::new(dir.path().join("cache"), true));
    });
    // Lo que paga la primera petición de red.
    g.bench_function("http_new_y_client", |b| {
        b.iter(|| {
            let http = Http::new(dir.path().join("cache"), true);
            http.client().map(|_| ()).unwrap();
            http
        });
    });
    // Lo mismo con red (el caso real de la UI): carga los certificados.
    g.bench_function("http_new_y_client_con_red", |b| {
        b.iter(|| {
            let http = Http::new(dir.path().join("cache"), false);
            http.client().map(|_| ()).unwrap();
            http
        });
    });
    // Lo que paga la primera petición si el cliente ya se precalentó.
    g.bench_function("client_ya_construido", |b| {
        let http = Http::new(dir.path().join("cache"), false);
        http.client().map(|_| ()).unwrap();
        b.iter(|| http.client().map(|_| ()).unwrap());
    });
    g.finish();
}

criterion_group!(benches, http);
criterion_main!(benches);
