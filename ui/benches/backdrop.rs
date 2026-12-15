//! Fondos: el fotograma de la esfera del estilo «sebaspi» (15 por segundo
//! mientras la ventana está activa) y los fondos estáticos que se rehacen al
//! cambiar de tamaño. Sin ventana ni red.

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::backdrop::{self, SPHERE_FPS, Sphere};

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
                    esfera.frame(t, W, H, s, ACENTO).pixels.image()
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
    group.bench_function("aurora_1.0", |b| {
        b.iter(|| backdrop::aurora(ACENTO, 0xFF0B0B14, W, H, 1.0));
    });
    group.bench_function("sebaspi_base_1.0", |b| {
        b.iter(|| backdrop::sebaspi_base(ACENTO, W, H, 1.0));
    });
    group.finish();
}

criterion_group!(benches, fondo);
criterion_main!(benches);
