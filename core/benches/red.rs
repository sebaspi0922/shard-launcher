//! HTTP client: what creating `Http` costs when opening the core. No network: `new` only
//! prepares the state; the client (`reqwest` with its certificates) is built with
//! `client()`, so there are two cases.

use criterion::{Criterion, criterion_group, criterion_main};
use lcore::net::Http;

fn http(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let mut g = c.benchmark_group("net");
    // What every command pays when opening the core, whether it uses the network or not.
    g.bench_function("http_new", |b| {
        b.iter(|| Http::new(dir.path().join("cache"), true));
    });
    // What the first network request pays.
    g.bench_function("http_new_y_client", |b| {
        b.iter(|| {
            let http = Http::new(dir.path().join("cache"), true);
            http.client().map(|_| ()).unwrap();
            http
        });
    });
    // The same with network (the real UI case): it loads the certificates.
    g.bench_function("http_new_y_client_con_red", |b| {
        b.iter(|| {
            let http = Http::new(dir.path().join("cache"), false);
            http.client().map(|_| ()).unwrap();
            http
        });
    });
    // What the first request pays if the client was already warmed up.
    g.bench_function("client_ya_construido", |b| {
        let http = Http::new(dir.path().join("cache"), false);
        http.client().map(|_| ()).unwrap();
        b.iter(|| http.client().map(|_| ()).unwrap());
    });
    g.finish();
}

criterion_group!(benches, http);
criterion_main!(benches);
