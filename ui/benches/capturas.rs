//! Pestaña Capturas: miniaturas (`screenshots::decode` a `THUMB_WIDTH`) de
//! N capturas PNG de 1920×1080 generadas en un tempdir. La app las decodifica
//! en hilos de fondo; aquí van una tras otra, o sea, el coste total de CPU.
//! `capturas/abrir` mide lo que se nota al abrir la pestaña: de pedir todas
//! las miniaturas a tenerlas todas, con el mismo pool que usa la app.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::screenshots::{THUMB_WIDTH, ThumbCache, decode, spawn_load};

/// Capturas de la pestaña en el grupo `abrir` (más que las que caben en
/// pantalla, como una instancia con historial).
const ABRIR: usize = 48;

const W: u32 = 1920;
const H: u32 = 1080;

/// PNG de una escena con degradado y ruido suave: pesa unos MB, como una
/// captura real, y no es trivial de descomprimir.
fn escribir_png(path: &Path) {
    let mut estado = 0x2545_F491_4F6C_DD1Du64;
    let mut datos = Vec::with_capacity((W * H * 3) as usize);
    for y in 0..H {
        for x in 0..W {
            estado ^= estado << 13;
            estado ^= estado >> 7;
            estado ^= estado << 17;
            let ruido = (estado & 0x0F) as u8;
            datos.push(((x * 255 / W) as u8).wrapping_add(ruido));
            datos.push(((y * 255 / H) as u8).wrapping_add(ruido));
            datos.push((((x + y) * 255 / (W + H)) as u8).wrapping_add(ruido));
        }
    }
    let mut enc = png::Encoder::new(BufWriter::new(File::create(path).unwrap()), W, H);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    enc.write_header()
        .unwrap()
        .write_image_data(&datos)
        .unwrap();
}

/// Pide todas las miniaturas a la vez, como `Screenshots::refresh`, y espera
/// a que lleguen todas.
fn abrir(rt: &tokio::runtime::Runtime, cache: &Arc<ThumbCache>, archivos: &[PathBuf]) {
    let (tx, rx) = mpsc::channel();
    for p in archivos {
        let tx = tx.clone();
        spawn_load(
            rt.handle(),
            Some(cache.clone()),
            p.clone(),
            THUMB_WIDTH,
            move |px| {
                assert_eq!(px.expect("decodificar").width(), THUMB_WIDTH);
                tx.send(()).unwrap();
            },
        );
    }
    for _ in archivos {
        rx.recv().unwrap();
    }
}

fn capturas(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.png");
    escribir_png(&base);
    let archivos: Vec<_> = (0..ABRIR)
        .map(|i| {
            let p = dir.path().join(format!("2026-10-11_13.30.{i:02}.png"));
            fs::copy(&base, &p).unwrap();
            p
        })
        .collect();

    let mut group = c.benchmark_group("capturas/miniaturas");
    group.sample_size(10);
    for n in [1usize, 24] {
        group.bench_with_input(BenchmarkId::from_parameter(n), &n, |b, &n| {
            b.iter(|| {
                for p in &archivos[..n] {
                    let px = decode(p, THUMB_WIDTH).expect("decodificar");
                    assert_eq!(px.width(), THUMB_WIDTH);
                }
            });
        });
    }
    group.finish();

    // Como la app: dos hilos de tokio y el pool bloqueante para decodificar.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cache_dir = dir.path().join("cache");
    let cache = Arc::new(ThumbCache::new(cache_dir.clone()));
    // Primera vez: sin miniaturas guardadas.
    let mut group = c.benchmark_group("capturas/abrir");
    group.sample_size(10);
    group.bench_function(BenchmarkId::from_parameter(ABRIR), |b| {
        b.iter_batched(
            || {
                let _ = fs::remove_dir_all(&cache_dir);
            },
            |()| abrir(&rt, &cache, &archivos),
            BatchSize::PerIteration,
        )
    });
    group.finish();
    // Reabrir: ya están guardadas.
    abrir(&rt, &cache, &archivos);
    let mut group = c.benchmark_group("capturas/reabrir");
    group.sample_size(10);
    group.bench_function(BenchmarkId::from_parameter(ABRIR), |b| {
        b.iter(|| abrir(&rt, &cache, &archivos))
    });
    group.finish();
}

criterion_group!(benches, capturas);
criterion_main!(benches);
