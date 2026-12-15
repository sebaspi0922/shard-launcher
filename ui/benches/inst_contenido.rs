//! Pestaña Contenido de la instancia, 150 archivos con icono. Dos cosas:
//!
//! - `inst_contenido/iconos_150`: lo que cae en el hilo de la UI al llegar
//!   150 iconos (un `icon_loaded` por icono). También se escribe cuántas
//!   veces se rehizo toda la vista.
//! - `inst_contenido/decodificar_150`: con el mismo runtime que la app (2
//!   workers), cuánto tarda en contestar una tarea async cualquiera mientras
//!   se decodifican 150 iconos de 256 px, decodificando dentro de la tarea
//!   async (antes) o en el pool de bloqueo (ahora).

use std::rc::Rc;
use std::time::{Duration, Instant};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::inst_content::{ICON_PX, InstContent, Item, decode_icon, decode_icon_blocking};
use shard_ui::instance::InstanceDetail;
use shard_ui::{InstanceTab, MainWindow};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer};

const ID: &str = "survival-amigos";
const N: usize = 150;

struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
}

struct App {
    _ui: MainWindow,
    _detail: Rc<InstanceDetail>,
    content: Rc<InstContent>,
}

fn url(i: usize) -> String {
    format!("https://cdn.modrinth.com/data/p{i}/icon.png")
}

/// Pestaña abierta con `N` mods, todos con icono (`N` URL distintas).
fn app() -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl, Box::new(rec.clone()));
    let content = InstContent::new(&ui, &detail, Box::new(rec));
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Content));
    detail.loaded(ID, Ok(fixtures::detail::sample_detail(ID).unwrap()));
    let items: Vec<Item> = (0..N)
        .map(|i| Item {
            kind: "mod".into(),
            file: format!("mod-{i:03}-1.0.jar"),
            enabled: i % 7 != 0,
            source: "modrinth".into(),
            project_name: Some(format!("Mod {i:03}")),
            version_number: Some("1.0".into()),
            size: 1024 * (i as u64 + 1),
            is_dir: false,
        })
        .collect();
    let icons = items
        .iter()
        .enumerate()
        .map(|(i, c)| (c.key(), url(i)))
        .collect();
    content.listed(ID, Ok(items));
    content.icons_loaded(ID, icons);
    App {
        _ui: ui,
        _detail: detail,
        content,
    }
}

/// Píxeles que no se comprimen y no se repiten entre iconos.
fn ruido(semilla: u32, lado: u32) -> Vec<u8> {
    let mut x = semilla.wrapping_mul(2_654_435_761) | 1;
    (0..lado * lado * 4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn iconos_ya_decodificados() -> Vec<SharedPixelBuffer<Rgba8Pixel>> {
    (0..N as u32)
        .map(|i| SharedPixelBuffer::clone_from_slice(&ruido(i, ICON_PX), ICON_PX, ICON_PX))
        .collect()
}

fn png(semilla: u32, lado: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, lado, lado);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    enc.write_header()
        .unwrap()
        .write_image_data(&ruido(semilla, lado))
        .unwrap();
    out
}

/// Lanza `N` decodificaciones y devuelve lo que tarda en contestar una tarea
/// trivial lanzada justo después y lo que tardan todas.
fn latencia(rt: &tokio::runtime::Runtime, pngs: &[Vec<u8>], fuera: bool) -> (Duration, Duration) {
    let t0 = Instant::now();
    let tareas: Vec<_> = pngs
        .iter()
        .cloned()
        .map(|b| {
            rt.spawn(async move {
                if fuera {
                    decode_icon_blocking(b, ICON_PX).await
                } else {
                    decode_icon(&b, ICON_PX)
                }
            })
        })
        .collect();
    let (tx, rx) = std::sync::mpsc::channel();
    let t1 = Instant::now();
    rt.spawn(async move {
        let _ = tx.send(());
    });
    rx.recv().unwrap();
    let sonda = t1.elapsed();
    for t in tareas {
        assert!(rt.block_on(t).unwrap().is_some());
    }
    (sonda, t0.elapsed())
}

fn contenido(c: &mut Criterion) {
    i_slint_backend_testing::init_no_event_loop();
    let px = iconos_ya_decodificados();

    {
        let a = app();
        let antes = a.content.refresh_count();
        for (i, p) in px.iter().enumerate() {
            a.content.icon_loaded(&url(i), Some(p.clone()));
        }
        eprintln!(
            "inst_contenido: refrescos completos por {N} iconos = {}",
            a.content.refresh_count() - antes
        );
    }

    let mut group = c.benchmark_group("inst_contenido/iconos_150");
    group.sample_size(20);
    group.bench_function("hilo_ui", |b| {
        b.iter_batched(
            app,
            |a| {
                for (i, p) in px.iter().enumerate() {
                    a.content.icon_loaded(&url(i), Some(p.clone()));
                }
                a
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();

    if std::env::var_os("SOLO_CIFRAS").is_some() {
        return;
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let pngs: Vec<Vec<u8>> = (0..N as u32).map(|i| png(i, 256)).collect();
    for (nombre, fuera) in [("dentro_de_la_tarea", false), ("spawn_blocking", true)] {
        let (mut sondas, mut totales) = (Vec::new(), Vec::new());
        for _ in 0..10 {
            let (s, t) = latencia(&rt, &pngs, fuera);
            sondas.push(s);
            totales.push(t);
        }
        sondas.sort();
        totales.sort();
        eprintln!(
            "inst_contenido/decodificar_150/{nombre}: tarea async cualquiera contesta en {:?} (mediana de 10); las {N} decodificaciones en {:?}",
            sondas[5], totales[5]
        );
    }
}

criterion_group!(benches, contenido);
criterion_main!(benches);
