//! Visor de skins: raster en CPU del jugador (`skin_mesh::render`), que se
//! repite en cada fotograma mientras se arrastra. Sin ventana ni red.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::skin::{sample_cape, sample_skin};
use shard_ui::skin_mesh::{Camera, DEFAULT_CAMERA, DRAG_YAW, build_mesh, render, render_buffer};
use slint::Image;

/// Tamaño lógico del visor principal de Skins.
const W: f64 = 300.0;
const H: f64 = 420.0;

fn skin(c: &mut Criterion) {
    let textura = sample_skin();
    let capa = sample_cape(0xFFB02E26, 0xFFFFFFFF);

    // Un fotograma, con las dos texturas de brazo y con y sin capa.
    let mut group = c.benchmark_group("skin/fotograma");
    for escala in [1.0, 1.5, 2.0] {
        for (nombre, slim, con_capa) in [
            ("clasica", false, false),
            ("slim", true, false),
            ("clasica_con_capa", false, true),
        ] {
            let capa = con_capa.then_some(&capa);
            group.bench_with_input(BenchmarkId::new(nombre, escala), &escala, |b, &s| {
                b.iter(|| render(&textura, capa, slim, DEFAULT_CAMERA, W, H, s, true));
            });
        }
    }
    group.finish();

    // Lo que hace el visor en cada fotograma: pintar y pasar a imagen.
    let mut group = c.benchmark_group("skin/fotograma_imagen");
    for escala in [1.0, 1.5, 2.0] {
        group.bench_with_input(BenchmarkId::new("clasica", escala), &escala, |b, &s| {
            b.iter(|| {
                Image::from_rgba8(render_buffer(
                    &textura,
                    None,
                    false,
                    DEFAULT_CAMERA,
                    W,
                    H,
                    s,
                    true,
                ))
            });
        });
    }
    group.finish();

    // Un segundo de arrastre: 60 fotogramas con el giro que da un píxel
    // de ratón cada vez (la caché del visor falla en todos).
    let mut group = c.benchmark_group("skin/arrastre_60");
    group.sample_size(10);
    group.bench_function("clasica_1.5", |b| {
        b.iter(|| {
            for paso in 0..60 {
                let cam = Camera {
                    yaw: DEFAULT_CAMERA.yaw + paso as f64 * 4.0 * DRAG_YAW,
                    ..DEFAULT_CAMERA
                };
                Image::from_rgba8(render_buffer(&textura, None, false, cam, W, H, 1.5, true));
            }
        });
    });
    group.finish();

    // Solo la geometría (sin pintar).
    c.bench_function("skin/build_mesh", |b| {
        b.iter(|| build_mesh(&textura, Some(&capa), false, DEFAULT_CAMERA, W, H));
    });
}

criterion_group!(benches, skin);
criterion_main!(benches);
