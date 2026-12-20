//! Backgrounds: the frame of the "sebaspi" style sphere (15 per second
//! while the window is active) and the static backgrounds that are redone on
//! resize. No window or network.

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::backdrop::{self, Pixels, SPHERE_FPS, Sphere};

const ACENTO: u32 = 0xFF6B4EFF;
/// Window of 1280×800 logical.
const W: f64 = 1280.0;
const H: f64 = 800.0;

fn fondo(c: &mut Criterion) {
    let mut group = c.benchmark_group("backdrop/esfera");
    for escala in [1.0, 2.0] {
        let mut esfera = Sphere::new();
        // The first frame paints the glyph atlas: it stays out of what is measured.
        esfera.frame(0.0, W, H, escala, ACENTO);
        let mut t = 0.0;
        group.bench_with_input(BenchmarkId::new("fotograma", escala), &escala, |b, &s| {
            b.iter(|| {
                t += 1.0 / f64::from(SPHERE_FPS);
                esfera.frame(t, W, H, s, ACENTO)
            });
        });
        // Frame and conversion to `slint::Image`, as `paint_sphere` does.
        group.bench_with_input(
            BenchmarkId::new("fotograma_con_imagen", escala),
            &escala,
            |b, &s| {
                b.iter(|| {
                    t += 1.0 / f64::from(SPHERE_FPS);
                    esfera.frame(t, W, H, s, ACENTO).image()
                });
            },
        );
    }
    // Resizing the window with the sphere running: each frame arrives
    // with another size (the geometry cannot be reused).
    let mut esfera = Sphere::new();
    esfera.frame(0.0, W, H, 1.0, ACENTO);
    let mut t = 0.0;
    let mut ancho = W;
    group.bench_function("fotograma_tamano_nuevo/1", |b| {
        b.iter(|| {
            t += 1.0 / f64::from(SPHERE_FPS);
            ancho = if ancho == W { W - 3.0 } else { W };
            esfera.frame(t, ancho, H, 1.0, ACENTO)
        });
    });
    group.finish();

    // Static ones: they are painted on open and when the window size changes.
    let mut group = c.benchmark_group("backdrop/estatico");
    group.sample_size(10);
    group.bench_function("paisaje_1.0", |b| {
        b.iter(|| backdrop::landscape(W, H, 1.0, 24.0));
    });
    // Only the blur (σ = 24 logical) over the unblurred landscape, at
    // scale 1 and 2: what is repainted 120 ms after each size change.
    for escala in [1.0, 2.0] {
        let base = backdrop::landscape(W, H, escala, 0.0);
        group.bench_function(format!("blur_{escala:.1}"), |b| {
            b.iter_batched_ref(
                || Pixels {
                    w: base.w,
                    h: base.h,
                    px: base.px.clone(),
                },
                |p| backdrop::blur(p, 24.0 * escala),
                BatchSize::PerIteration,
            );
        });
    }
    group.bench_function("aurora_1.0", |b| {
        b.iter(|| backdrop::aurora(ACENTO, 0xFF0B0B14, W, H, 1.0));
    });
    group.bench_function("sebaspi_base_1.0", |b| {
        b.iter(|| backdrop::sebaspi_base(ACENTO, W, H, 1.0));
    });
    group.finish();

    // Own photo of 4000×3000 (JPEG generated here): decode, crop,
    // resize to the window and blur.
    let dir = tempfile::tempdir().unwrap();
    let foto = dir.path().join("foto.jpg");
    foto_de_prueba(&foto, 4000, 3000);
    let mut group = c.benchmark_group("backdrop/estatico");
    group.sample_size(10);
    group.bench_function("foto_4000x3000", |b| {
        b.iter(|| backdrop::photo(&foto, W, H, 1.0, 24.0).unwrap());
    });
    group.finish();
}

/// Deterministic JPEG with gradients and some noise (no external randomness).
fn foto_de_prueba(path: &std::path::Path, w: u32, h: u32) {
    let mut estado = 0x2545_F491u32;
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        estado = estado.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let ruido = (estado >> 28) as u8;
        image::Rgb([
            (x * 255 / w) as u8 / 2 + ruido,
            (y * 255 / h) as u8 / 2 + ruido,
            ((x + y) % 256) as u8 / 2 + ruido,
        ])
    });
    img.save(path).unwrap();
}

criterion_group!(benches, fondo);
criterion_main!(benches);
