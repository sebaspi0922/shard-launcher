//! Fondos: el fotograma de la esfera del estilo «sebaspi» (15 por segundo
//! mientras la ventana está activa) y los fondos estáticos que se rehacen al
//! cambiar de tamaño. Sin ventana ni red.

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::backdrop::{self, Pixels, SPHERE_FPS, Sphere};

const ACENTO: u32 = 0xFF6B4EFF;
/// Ventana de 1280×800 lógicos.
const W: f64 = 1280.0;
const H: f64 = 800.0;

fn fondo(c: &mut Criterion) {
    let mut group = c.benchmark_group("backdrop/esfera");
    for escala in [1.0, 2.0] {
        let mut esfera = Sphere::new();
        // El primer fotograma pinta el atlas de glifos: queda fuera de lo medido.
        esfera.frame(0.0, W, H, escala, ACENTO);
        let mut t = 0.0;
        group.bench_with_input(BenchmarkId::new("fotograma", escala), &escala, |b, &s| {
            b.iter(|| {
                t += 1.0 / f64::from(SPHERE_FPS);
                esfera.frame(t, W, H, s, ACENTO)
            });
        });
        // Fotograma y paso a `slint::Image`, como hace `paint_sphere`.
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
    // Redimensionar la ventana con la esfera en marcha: cada fotograma llega
    // con otro tamaño (la geometría no se puede reaprovechar).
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

    // Estáticos: se pintan al abrir y al cambiar el tamaño de la ventana.
    let mut group = c.benchmark_group("backdrop/estatico");
    group.sample_size(10);
    group.bench_function("paisaje_1.0", |b| {
        b.iter(|| backdrop::landscape(W, H, 1.0, 24.0));
    });
    // Solo el desenfoque (σ = 24 lógicos) sobre el paisaje sin desenfocar, a
    // escala 1 y 2: lo que se repinta a los 120 ms de cada cambio de tamaño.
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

    // Foto propia de 4000×3000 (JPEG generado aquí): decodificar, recortar,
    // redimensionar a la ventana y desenfocar.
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

/// JPEG determinista con degradados y algo de ruido (sin azar externo).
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
