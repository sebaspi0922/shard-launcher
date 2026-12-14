//! Contenido: el trabajo de la UI al llegar los iconos de una página de
//! resultados (un `icon_loaded` por icono, cada uno en su propia vuelta del
//! bucle) y la memoria de la caché de iconos tras explorar 10 páginas. Sin
//! red: los iconos son píxeles sintéticos de 128×128 (Modrinth sirve de
//! 96 a 512 px).

use std::rc::Rc;

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::content::{Content, Filters, PAGE, Page, Project, Rgba};
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::{MainWindow, Route};
use slint::ComponentHandle;

const LADO: u32 = 128;
const PAGINAS: u32 = 10;

struct App {
    _ui: MainWindow,
    content: Rc<Content>,
}

fn app(escala: f32) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.window().dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: escala });
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    let content = Content::new(&ui, ctl, Box::new(rec));
    ui.show().unwrap();
    ui.set_route(Route::Content);
    content.shown();
    App { _ui: ui, content }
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
    Page { items, total: PAGE * PAGINAS }
}

/// Píxeles que no se comprimen ni se repiten entre iconos.
fn icono(semilla: u32) -> Rgba {
    let mut x = semilla.wrapping_mul(2_654_435_761) | 1;
    let pixels = (0..LADO * LADO * 4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    Rgba { width: LADO, height: LADO, pixels }
}

/// Responde la búsqueda en curso con la página `n`.
fn responder(c: &Content, n: u32) {
    c.page(c.search_state().generation(), Ok(pagina(n)));
}

/// Entrega los iconos de la página `n`, uno a uno.
fn iconos(c: &Content, n: u32) {
    for i in 0..PAGE {
        c.icon_loaded(&format!("https://cdn.modrinth.com/data/p{n}-{i}/icon.png"), Some(icono(n * PAGE + i)));
    }
}

/// Búsqueda nueva (texto distinto) respondida con la página `n`.
fn buscar(c: &Content, n: u32) {
    if n > 0 {
        c.set_filters(Filters { text: format!("q{n}"), ..c.filters() }, false);
    }
    responder(c, n);
}

fn contenido(c: &mut Criterion) {
    i_slint_backend_testing::init_no_event_loop();
    // Cifras que no son tiempo: refrescos de la UI por página y memoria.
    for escala in [1.0f32, 2.0] {
        let a = app(escala);
        buscar(&a.content, 0);
        let antes = a.content.refresh_count();
        iconos(&a.content, 0);
        eprintln!("contenido/escala {escala}: refrescos por página de iconos = {}", a.content.refresh_count() - antes);
        for n in 1..PAGINAS {
            buscar(&a.content, n);
            iconos(&a.content, n);
        }
        eprintln!("contenido/escala {escala}: caché de iconos tras {PAGINAS} páginas = {} KiB", a.content.icons_bytes() / 1024);
    }

    let mut group = c.benchmark_group("contenido/iconos_pagina");
    group.sample_size(20);
    for escala in [1.0f32, 2.0] {
        group.bench_with_input(BenchmarkId::from_parameter(escala), &escala, |b, &e| {
            b.iter_batched(
                || {
                    let a = app(e);
                    buscar(&a.content, 0);
                    a
                },
                |a| iconos(&a.content, 0),
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();

    let mut group = c.benchmark_group("contenido/paginas_10");
    group.sample_size(10);
    group.bench_function("1.0", |b| {
        b.iter_batched(
            || app(1.0),
            |a| {
                for n in 0..PAGINAS {
                    buscar(&a.content, n);
                    iconos(&a.content, n);
                }
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(benches, contenido);
criterion_main!(benches);
