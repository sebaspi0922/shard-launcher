//! Skin viewer: CPU raster of the player (`skin_mesh::render`), which is
//! repeated on every frame while dragging. No window or network.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::skin::{sample_cape, sample_skin};
use shard_ui::skin_mesh::{Camera, DEFAULT_CAMERA, DRAG_YAW, build_mesh, render, render_buffer};
use slint::Image;

/// Logical size of the main Skins viewer.
const W: f64 = 300.0;
const H: f64 = 420.0;

fn skin(c: &mut Criterion) {
    let textura = sample_skin();
    let capa = sample_cape(0xFFB02E26, 0xFFFFFFFF);

    // One frame, with the two arm textures and with and without the layer.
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

    // What the viewer does on each frame: paint and convert to an image.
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

    // One second of dragging: 60 frames with the rotation one mouse pixel
    // gives each time (the viewer cache misses on all of them).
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

    // Only the geometry (no painting).
    c.bench_function("skin/build_mesh", |b| {
        b.iter(|| build_mesh(&textura, Some(&capa), false, DEFAULT_CAMERA, W, H));
    });
}

criterion_group!(benches, skin);
criterion_main!(benches);
