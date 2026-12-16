//! Contenido: el trabajo de la UI al llegar los iconos de una página de
//! resultados (un `icon_loaded` por icono, cada uno en su propia vuelta del
//! bucle) y la memoria de la caché de iconos tras explorar 10 páginas. Sin
//! red: los iconos son píxeles sintéticos de 128×128 (Modrinth sirve de
//! 96 a 512 px). La lista de versiones de Minecraft está cargada (unas 120),
//! como en uso real, porque cada refresco completo la vuelve a copiar.
//!
//! Se mide lo que cae en el hilo de la UI. Escalar el icono (`scale_icon_px`)
//! lo hace el hilo de `content_backend` y se mide aparte.

use std::rc::Rc;

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::content::{Content, Filters, IconPx, PAGE, Page, Project, Rgba, scale_icon_px};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::{MainWindow, Route};
use slint::ComponentHandle;

const LADO: u32 = 128;
const PAGINAS: u32 = 10;

struct App {
    _ui: MainWindow,
    content: Rc<Content>,
    escala: f32,
}

fn app(escala: f32) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
            scale_factor: escala,
        });
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    let content = Content::new(&ui, ctl, Box::new(rec));
    ui.show().unwrap();
    ui.set_route(Route::Content);
    content.shown();
    content.releases_loaded(
        (0..120)
            .map(|i| format!("1.{}.{}", 8 + i / 6, i % 6))
            .collect(),
    );
    App {
        _ui: ui,
        content,
        escala,
    }
}

/// Una página de `PAGE` proyectos con iconos distintos (`n` = búsqueda).
fn pagina(n: u32) -> Page {
    let base = fixtures::sample_projects().remove(0);
    let items = (0..PAGE)
        .map(|i| Project {
            id: format!("p{n}-{i}"),
            title: format!("Proyecto {n}-{i}"),
            icon_url: Some(format!("https://cdn.modrinth.com/data/p{n}-{i}/icon.png")),
            ..base.clone()
        })
        .collect();
    Page {
        items,
        total: PAGE * PAGINAS,
    }
}

/// Píxeles que no se comprimen ni se repiten entre iconos.
fn icono(semilla: u32) -> Rgba {
    icono_de(semilla, LADO)
}

fn icono_de(semilla: u32, lado: u32) -> Rgba {
    let mut x = semilla.wrapping_mul(2_654_435_761) | 1;
    let pixels = (0..lado * lado * 4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    Rgba {
        width: lado,
        height: lado,
        pixels,
    }
}

/// Responde la búsqueda en curso con la página `n`.
fn responder(c: &Content, n: u32) {
    c.page(c.search_state().generation(), Ok(pagina(n)));
}

fn url(n: u32, i: u32) -> String {
    format!("https://cdn.modrinth.com/data/p{n}-{i}/icon.png")
}

/// Los iconos de la página `n` ya escalados, como los entrega el hilo de
/// `content_backend`.
fn preparar_de(a: &App, n: u32, lado: u32) -> Vec<(String, Option<IconPx>)> {
    (0..PAGE)
        .map(|i| {
            (
                url(n, i),
                scale_icon_px(icono_de(n * PAGE + i, lado), a.escala),
            )
        })
        .collect()
}

/// Entrega los iconos, uno a uno (cada uno llega en su propia vuelta del bucle).
fn entregar(c: &Content, iconos: Vec<(String, Option<IconPx>)>) {
    for (url, px) in iconos {
        c.icon_scaled(&url, px);
    }
}

fn preparar(a: &App, n: u32) -> Vec<(String, Option<IconPx>)> {
    preparar_de(a, n, LADO)
}

/// Entrega los iconos de la página `n`, de `lado` px.
fn iconos(a: &App, n: u32, lado: u32) {
    entregar(&a.content, preparar_de(a, n, lado));
}

/// Búsqueda nueva (texto distinto) respondida con la página `n`.
fn buscar(c: &Content, n: u32) {
    if n > 0 {
        c.set_filters(
            Filters {
                text: format!("q{n}"),
                ..c.filters()
            },
            false,
        );
    }
    responder(c, n);
}

fn contenido(c: &mut Criterion) {
    i_slint_backend_testing::init_no_event_loop();
    // Cifras que no son tiempo: refrescos de la UI por página y memoria, con
    // iconos de 128 px y de 512 px (el tamaño más grande que sirve Modrinth).
    for lado in [32, LADO, 512] {
        for escala in [1.0f32, 2.0, 3.0] {
            let a = app(escala);
            buscar(&a.content, 0);
            let antes = a.content.refresh_count();
            iconos(&a, 0, lado);
            eprintln!(
                "contenido/iconos {lado}px escala {escala}: refrescos por página de iconos = {}",
                a.content.refresh_count() - antes
            );
            for n in 1..PAGINAS {
                buscar(&a.content, n);
                iconos(&a, n, lado);
            }
            eprintln!(
                "contenido/iconos {lado}px escala {escala}: caché de iconos tras {PAGINAS} páginas = {} KiB",
                a.content.icons_bytes() / 1024
            );
        }
    }
    if std::env::var_os("SOLO_CIFRAS").is_some() {
        return;
    }

    let mut group = c.benchmark_group("contenido/iconos_pagina");
    group.sample_size(20);
    for escala in [1.0f32, 2.0] {
        group.bench_with_input(BenchmarkId::from_parameter(escala), &escala, |b, &e| {
            b.iter_batched(
                || {
                    let a = app(e);
                    buscar(&a.content, 0);
                    let iconos = preparar(&a, 0);
                    (a, iconos)
                },
                |(a, iconos)| entregar(&a.content, iconos),
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();

    let mut group = c.benchmark_group("contenido/paginas_10");
    group.sample_size(10);
    group.bench_function("1.0", |b| {
        b.iter_batched(
            || {
                let a = app(1.0);
                let paginas = (0..PAGINAS).map(|n| preparar(&a, n)).collect::<Vec<_>>();
                (a, paginas)
            },
            |(a, paginas)| {
                for (n, iconos) in paginas.into_iter().enumerate() {
                    buscar(&a.content, n as u32);
                    entregar(&a.content, iconos);
                }
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();

    // Fuera del hilo de la UI: lo que hace `content_backend` por cada icono.
    let mut group = c.benchmark_group("contenido/escalado_worker");
    group.sample_size(20);
    for escala in [1.0f32, 2.0] {
        group.bench_with_input(BenchmarkId::from_parameter(escala), &escala, |b, &e| {
            b.iter_batched(
                || (0..PAGE).map(icono).collect::<Vec<_>>(),
                |src| {
                    src.into_iter()
                        .map(|i| scale_icon_px(i, e))
                        .collect::<Vec<_>>()
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}

criterion_group!(benches, contenido);
criterion_main!(benches);
