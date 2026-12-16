//! Búsqueda de contenido en Modrinth contra un servidor local (wiremock):
//! sin red. `fallo` = consulta nueva (HTTP local + parseo + escritura de la
//! caché); `acierto` = misma consulta dentro del TTL (lectura de la caché y
//! parseo, sin HTTP).

mod comun;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use criterion::{Criterion, criterion_group, criterion_main};
use lcore::content::{ContentEndpoints, ContentKind, ContentQuery, SortOrder, Source};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Respuesta de `GET /search` con la forma de la real: 20 resultados con
/// su lista de versiones de Minecraft, categorías y galería.
fn respuesta(hits: usize) -> Value {
    let versiones: Vec<String> = (0..60)
        .map(|v| format!("1.{}.{}", 16 + v / 4, v % 4))
        .collect();
    let resultados: Vec<Value> = (0..hits)
        .map(|i| {
            json!({
                "project_id": format!("P{i:07}"),
                "project_type": "mod",
                "slug": format!("mod-de-prueba-{i}"),
                "author": format!("autor{}", i % 7),
                "title": format!("Mod de prueba {i}"),
                "description": "Descripción de un mod de ejemplo con el largo de una real, \
                                para que el parseo tenga texto que recorrer.",
                "categories": ["optimization", "fabric", "utility"],
                "display_categories": ["optimization", "utility"],
                "versions": versiones,
                "downloads": 1_000_000 + i as u64 * 977,
                "follows": 40_000 + i as u64,
                "icon_url": format!("https://cdn.modrinth.com/data/P{i:07}/icon.png"),
                "date_created": "2023-01-02T03:04:05.000000Z",
                "date_modified": "2026-10-11T12:13:14.000000Z",
                "latest_version": "1.21.4",
                "license": "LGPL-3.0-only",
                "client_side": "required",
                "server_side": "optional",
                "gallery": [format!("https://cdn.modrinth.com/data/P{i:07}/images/a.png")],
                "featured_gallery": null,
                "color": 8_421_504,
            })
        })
        .collect();
    json!({ "hits": resultados, "offset": 0, "limit": hits, "total_hits": 5000 })
}

fn consulta(texto: String) -> ContentQuery {
    ContentQuery {
        source: Source::Modrinth,
        kind: ContentKind::Mod,
        text: texto,
        mc: Some("1.20.1".into()),
        loader: None,
        offset: 0,
        limit: 20,
        sort: SortOrder::Relevance,
    }
}

fn busqueda(c: &mut Criterion) {
    let rt = comun::runtime();
    let dir = tempfile::tempdir().unwrap();
    // En línea (hacia el servidor local): fuera de línea no pediría nada.
    let core = rt.block_on(comun::core_en(dir.path(), false));
    let http = core.http().clone();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(respuesta(20)))
            .mount(&server)
            .await;
        server
    });
    let content = lcore::content::Content::new(
        core,
        ContentEndpoints {
            modrinth: server.uri(),
            curseforge: "http://sin-red.invalid".into(),
        },
    );

    let mut group = c.benchmark_group("busqueda");
    let n = AtomicU64::new(0);
    // Se mide lo que espera quien busca: hasta tener la página. La caché se
    // guarda en segundo plano, así que entre muestras (sin cronometrar) se
    // espera a que el disco la alcance: no se acumulan escrituras de una
    // muestra a la siguiente.
    group.bench_function("fallo", |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                // Texto distinto cada vez: nunca está en la caché.
                let q = consulta(format!("sodium {}", n.fetch_add(1, Ordering::Relaxed)));
                let inicio = Instant::now();
                let page = rt.block_on(content.search(&q)).unwrap();
                total += inicio.elapsed();
                assert_eq!(page.items.len(), 20);
            }
            rt.block_on(http.esperar_escrituras());
            total
        });
    });
    let fija = consulta("sodium".into());
    rt.block_on(content.search(&fija)).unwrap(); // deja la caché caliente
    rt.block_on(http.esperar_escrituras());
    group.bench_function("acierto", |b| {
        b.iter(|| {
            let page = rt.block_on(content.search(&fija)).unwrap();
            assert_eq!(page.items.len(), 20);
            page
        });
    });
    group.finish();

    // Los «fallos» llegaron de verdad al servidor local y los «aciertos» no.
    let pedidas = rt.block_on(server.received_requests()).unwrap().len() as u64;
    assert_eq!(
        pedidas,
        n.load(Ordering::Relaxed) + 1,
        "peticiones al servidor"
    );
}

criterion_group!(benches, busqueda);
criterion_main!(benches);
