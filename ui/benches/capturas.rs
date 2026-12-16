//! Pestaña Capturas: miniaturas (`screenshots::decode` a `THUMB_WIDTH`) de
//! N capturas PNG de 1920×1080 generadas en un tempdir. La app las decodifica
//! en hilos de fondo; aquí van una tras otra, o sea, el coste total de CPU.
//! `capturas/abrir` mide lo que se nota al abrir la pestaña: de pedir todas
//! las miniaturas a tenerlas todas, con el mismo pool que usa la app.
//! `capturas/primeras` mide lo que se ve antes: hasta tener las primeras
//! `PRIMERAS` (las que caben en pantalla). Los grupos `*_main` hacen lo mismo
//! con lo que hacía `load_image` antes de la caché y el turno (cada miniatura
//! en `spawn_blocking(decode)`, todas a la vez), para comparar en el mismo
//! binario y la misma carga de la máquina.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use shard_ui::screenshots::{Pixels, THUMB_WIDTH, ThumbCache, decode, spawn_load};

/// Capturas de la pestaña en el grupo `abrir` (más que las que caben en
/// pantalla, como una instancia con historial).
const ABRIR: usize = 48;

/// Miniaturas que se ven sin desplazarse.
const PRIMERAS: usize = 12;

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

/// Qué hace una miniatura al llegar.
type Llegada = Box<dyn FnOnce(Option<Pixels>) + Send>;

/// Cómo se pide una miniatura: con la caché y el turno (la rama) o como antes.
type Lanzar = dyn Fn(&tokio::runtime::Runtime, PathBuf, Llegada);

fn lanzar_rama(cache: Arc<ThumbCache>) -> Box<Lanzar> {
    Box::new(move |rt, p, done| spawn_load(rt.handle(), Some(cache.clone()), p, THUMB_WIDTH, done))
}

/// Solo el turno, sin caché.
fn lanzar_turno(rt: &tokio::runtime::Runtime, p: PathBuf, done: Llegada) {
    spawn_load(rt.handle(), None, p, THUMB_WIDTH, done)
}

/// `load_image` de antes: cada miniatura decodificada entera en el pool
/// bloqueante, sin turno ni caché.
fn lanzar_main(
    rt: &tokio::runtime::Runtime,
    p: PathBuf,
    done: Box<dyn FnOnce(Option<Pixels>) + Send>,
) {
    rt.spawn_blocking(move || done(decode(&p, THUMB_WIDTH)));
}

/// Pide todas las miniaturas a la vez, como `Screenshots::refresh`, y espera
/// a que lleguen; devuelve lo que tardó en llegar la `n`-ésima.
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

/// Cuántas miniaturas hay guardadas (sin escrituras a medias).
fn guardadas(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, |rd| {
        rd.flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with(".tmp-"))
            .count()
    })
}

/// La rama guarda las miniaturas después de avisar de todas: antes de vaciar la caché
/// para la vuelta siguiente hay que esperar a que acaben, o se mezclarían.
fn esperar_guardadas(dir: &Path, n: usize) {
    let limite = Instant::now() + Duration::from_secs(60);
    while guardadas(dir) < n {
        assert!(Instant::now() < limite, "la caché no se llena");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// CPU gastada por todo el proceso hasta ahora, en ms (solo en Linux; 0 si no
/// se puede leer). A diferencia del tiempo, no depende de lo cargada que esté
/// la máquina.
fn cpu_ms() -> f64 {
    let Ok(stat) = fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    // Tras el nombre (entre paréntesis): utime y stime son los campos 14 y 15,
    // en ticks de 10 ms.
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

/// Primera vez (cada vuelta empieza sin miniaturas guardadas): tiempo hasta
/// tener la `n`-ésima miniatura. Con `guarda`, la vuelta no acaba hasta que la
/// caché está llena, pero eso queda fuera de la medida.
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

    // Como la app: dos hilos de tokio y el pool bloqueante para decodificar.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cache_dir = dir.path().join("cache");
    let cache = Arc::new(ThumbCache::new(cache_dir.clone()));
    let rama = lanzar_rama(cache);
    let todas = archivos.len();
    // Primera vez, sin miniaturas guardadas: todas, y las primeras.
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
    // Reabrir: ya están guardadas.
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
