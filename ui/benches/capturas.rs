//! Pestaña Capturas: miniaturas (`screenshots::decode` a `THUMB_WIDTH`) de
//! N capturas PNG de 1920×1080 generadas en un tempdir. La app las decodifica
//! en hilos de fondo; aquí van una tras otra, o sea, el coste total de CPU.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::screenshots::{THUMB_WIDTH, decode};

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

fn capturas(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.png");
    escribir_png(&base);
    let archivos: Vec<_> = (0..24)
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
}

criterion_group!(benches, capturas);
criterion_main!(benches);
