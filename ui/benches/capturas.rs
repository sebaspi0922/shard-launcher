//! Capturas tab: thumbnails (`screenshots::decode` at `THUMB_WIDTH`) of
//! N 1920×1080 PNG screenshots generated in a tempdir. The app decodes them
//! on background threads; here they go one after another, that is, the total CPU cost.
//! `capturas/abrir` measures what is noticed when opening the tab: from requesting all
//! the thumbnails to having them all, with the same pool the app uses.
//! `capturas/primeras` measures what is seen first: until having the first
//! `PRIMERAS` (the ones that fit on screen). The `*_main` groups do the same
//! with what `load_image` did before the cache and the queue (each thumbnail
//! in `spawn_blocking(decode)`, all at once), to compare in the same
//! binary and under the same machine load.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::screenshots::{Pixels, THUMB_WIDTH, ThumbCache, decode, spawn_load};

/// Screenshots of the tab in the `abrir` group (more than fit on
/// screen, like an instance with history).
const ABRIR: usize = 48;

/// Thumbnails that are seen without scrolling.
const PRIMERAS: usize = 12;

const W: u32 = 1920;
const H: u32 = 1080;

/// PNG of a scene with a gradient and soft noise: it weighs a few MB, like a real
/// screenshot, and is not trivial to decompress.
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

/// What a thumbnail does when it arrives.
type Llegada = Box<dyn FnOnce(Option<Pixels>) + Send>;

/// How a thumbnail is requested: with the cache and the queue (the branch) or as before.
type Lanzar = dyn Fn(&tokio::runtime::Runtime, PathBuf, Llegada);

fn lanzar_rama(cache: Arc<ThumbCache>) -> Box<Lanzar> {
    Box::new(move |rt, p, done| spawn_load(rt.handle(), Some(cache.clone()), p, THUMB_WIDTH, done))
}

/// Only the queue, without the cache.
fn lanzar_turno(rt: &tokio::runtime::Runtime, p: PathBuf, done: Llegada) {
    spawn_load(rt.handle(), None, p, THUMB_WIDTH, done)
}

/// The old `load_image`: each thumbnail fully decoded in the blocking pool,
/// with no queue or cache.
fn lanzar_main(
    rt: &tokio::runtime::Runtime,
    p: PathBuf,
    done: Box<dyn FnOnce(Option<Pixels>) + Send>,
) {
    rt.spawn_blocking(move || done(decode(&p, THUMB_WIDTH)));
}

/// Requests all the thumbnails at once, like `Screenshots::refresh`, and waits
/// for them to arrive; returns how long the `n`-th one took to arrive.
fn abrir(
    rt: &tokio::runtime::Runtime,
    lanzar: &Lanzar,
    archivos: &[PathBuf],
    n: usize,
) -> Duration {
    let (tx, rx) = mpsc::channel();
    let t = Instant::now();
    for p in archivos {
        let tx = tx.clone();
        lanzar(
            rt,
            p.clone(),
            Box::new(move |px| {
                assert_eq!(px.expect("decodificar").width(), THUMB_WIDTH);
                tx.send(()).unwrap();
            }),
        );
    }
    let mut hasta_n = Duration::ZERO;
    for i in 1..=archivos.len() {
        rx.recv().unwrap();
        if i == n {
            hasta_n = t.elapsed();
        }
    }
    hasta_n
}

/// How many thumbnails are stored (without half-written ones).
fn guardadas(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, |rd| {
        rd.flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with(".tmp-"))
            .count()
    })
}

/// The branch stores the thumbnails after notifying all of them: before emptying the cache
/// for the next round you have to wait for them to finish, or they would get mixed.
fn esperar_guardadas(dir: &Path, n: usize) {
    let limite = Instant::now() + Duration::from_secs(60);
    while guardadas(dir) < n {
        assert!(Instant::now() < limite, "la caché no se llena");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// CPU spent by the whole process so far, in ms (Linux only; 0 if it
/// cannot be read). Unlike time, it does not depend on how loaded the machine is.
fn cpu_ms() -> f64 {
    let Ok(stat) = fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    // After the name (in parentheses): utime and stime are fields 14 and 15,
    // in ticks of 10 ms.
    let resto = stat.rsplit_once(')').map_or("", |(_, r)| r);
    let mut campos = resto.split_whitespace().skip(11);
    let mut tick = || {
        campos
            .next()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    (tick() + tick()) * 10.0
}

/// First time (each round starts without stored thumbnails): time until
/// having the `n`-th thumbnail. With `guarda`, the round does not end until the
/// cache is full, but that stays out of the measurement.
fn primera_vez(
    c: &mut Criterion,
    grupo: &str,
    rt: &tokio::runtime::Runtime,
    lanzar: &Lanzar,
    guarda: Option<&Path>,
    archivos: &[PathBuf],
    n: usize,
) {
    let mut group = c.benchmark_group(grupo);
    group.sample_size(10);
    group.bench_function(BenchmarkId::from_parameter(ABRIR), |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            let mut cpu = 0.0;
            for _ in 0..iters {
                if let Some(dir) = guarda {
                    let _ = fs::remove_dir_all(dir);
                }
                let antes = cpu_ms();
                total += abrir(rt, lanzar, archivos, n);
                if let Some(dir) = guarda {
                    esperar_guardadas(dir, archivos.len());
                }
                cpu += cpu_ms() - antes;
            }
            eprintln!("cpu {grupo}: {:.0} ms por vuelta", cpu / iters as f64);
            total
        })
    });
    group.finish();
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

    // Like the app: two tokio threads and the blocking pool for decoding.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cache_dir = dir.path().join("cache");
    let cache = Arc::new(ThumbCache::new(cache_dir.clone()));
    let rama = lanzar_rama(cache);
    let todas = archivos.len();
    // First time, without stored thumbnails: all of them, and the first ones.
    primera_vez(
        c,
        "capturas/abrir",
        &rt,
        &rama,
        Some(&cache_dir),
        &archivos,
        todas,
    );
    primera_vez(
        c,
        "capturas/abrir_main",
        &rt,
        &lanzar_main,
        None,
        &archivos,
        todas,
    );
    primera_vez(
        c,
        "capturas/abrir_turno",
        &rt,
        &lanzar_turno,
        None,
        &archivos,
        todas,
    );
    primera_vez(
        c,
        "capturas/primeras",
        &rt,
        &rama,
        Some(&cache_dir),
        &archivos,
        PRIMERAS,
    );
    primera_vez(
        c,
        "capturas/primeras_main",
        &rt,
        &lanzar_main,
        None,
        &archivos,
        PRIMERAS,
    );
    // Reopen: they are already stored.
    let _ = fs::remove_dir_all(&cache_dir);
    abrir(&rt, &*rama, &archivos, todas);
    esperar_guardadas(&cache_dir, todas);
    let mut group = c.benchmark_group("capturas/reabrir");
    group.sample_size(10);
    group.bench_function(BenchmarkId::from_parameter(ABRIR), |b| {
        b.iter_custom(|iters| {
            (0..iters)
                .map(|_| abrir(&rt, &*rama, &archivos, todas))
                .sum()
        })
    });
    group.finish();
}

criterion_group!(benches, capturas);
criterion_main!(benches);
