//! Progress of a download: what lands on the UI thread depending on how the
//! core (`download_all`) emits its `Progress` events. The core emits on one thread, the
//! relay (`backend::relay`) passes them to the UI and it is measured until the UI
//! thread handles the last one: the close is an `AccountsChanged`, which the relay
//! delivers after everything before it and after which it calls the reload (there
//! the UI is told it finished).
//!
//! Emission patterns of `download_all`, as they are today in main:
//! - `stat_64`: normal launch (`Verify::Size`) with the 4000 assets already on
//!   disk. The `stat` pass notifies every 64 files (`AVISO_CADA`): about 63
//!   `Progress` in a row within a few ms, not 4000.
//! - `ritmo_250` and `ritmo_1000`: one `Progress` per downloaded file, or per
//!   128 KiB of a large download (the Java runtime, the client), at
//!   250 or 1000 per second (about 31 or 125 MB/s). This is what a cold
//!   download limited by the network leaves.
//! - `rafaga_4000`: 4000 `Progress` in ~7 ms, one per file, without network: what
//!   `Verify::Full` (repair with hash) does on good files. Only the CLI
//!   calls it (`shard launch --verify`); the app does not. It is the ceiling of what
//!   the improvement can gain, not a flow of the app.
//!
//! What is measured is the wall clock, the close latency (how long the UI takes to
//! handle it after it is emitted) and, on Linux, the CPU of the UI thread
//! (`/proc/thread-self/schedstat`), which does not include the wait for the producer: it is
//! the UI's work. A download in which the relay falls behind by more than 1024
//! events (`Lagged`) is repeated.
//!
//! The app has the `main.rs` controllers that listen for the refresh
//! (Inicio with `N` instances, Contenido, Servidores, Ajustes, Detalle) and one
//! instance in "Preparando". It also writes how many Inicio refreshes
//! there were per batch and the final state of the bar.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use lcore::events::{Event, EventBus, ProgressUnit};
use shard_ui::MainWindow;
use shard_ui::accounts::Accounts;
use shard_ui::backend::{self, relay};
use shard_ui::content::Content;
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::{Phase, Record};
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use slint::ComponentHandle;

/// Files of a download with the 4000 assets of a 1.21.
const ARCHIVOS: u64 = 4000;
/// How many the core thread emits before yielding in the burst (the bus keeps 1024).
const RAFAGA: u64 = 64;

/// How the core emits its `Progress` events (see above).
#[derive(Clone, Copy)]
enum Patron {
    /// `stat` pass: one notice every 64 files, with a short pause.
    Stat64,
    /// Un `Progress` por archivo, `n` archivos a `por_segundo`.
    Ritmo { n: u64, por_segundo: u64 },
    /// 4000 `Progress` seguidos.
    Rafaga,
}

impl Patron {
    fn nombre(self) -> String {
        match self {
            Patron::Stat64 => "stat_64".into(),
            Patron::Ritmo { por_segundo, .. } => format!("ritmo_{por_segundo}"),
            Patron::Rafaga => "rafaga_4000".into(),
        }
    }

    /// Emits the pattern on the bus.
    fn emitir(self, bus: &EventBus, task_id: u64) {
        let progreso = |done: u64, total: u64| {
            bus.emit(Event::Progress {
                task_id,
                owner: None,
                stage: "assets".into(),
                done,
                total,
                unit: ProgressUnit::Files,
            });
        };
        match self {
            Patron::Stat64 => {
                for done in (64..=ARCHIVOS).step_by(64).chain([ARCHIVOS]) {
                    progreso(done, ARCHIVOS);
                    std::thread::sleep(Duration::from_micros(200));
                }
            }
            Patron::Ritmo { n, por_segundo } => {
                let t0 = Instant::now();
                for done in 1..=n {
                    let toca = t0 + Duration::from_secs_f64(done as f64 / por_segundo as f64);
                    while let Some(falta) = toca.checked_duration_since(Instant::now()) {
                        std::thread::sleep(falta.min(Duration::from_micros(200)));
                    }
                    progreso(done, n);
                }
            }
            Patron::Rafaga => {
                for done in 1..=ARCHIVOS {
                    progreso(done, ARCHIVOS);
                    if done % RAFAGA == 0 {
                        std::thread::sleep(Duration::from_micros(50));
                    }
                }
            }
        }
    }
}

fn registros(n: usize) -> Vec<Record> {
    (0..n)
        .map(|i| Record {
            id: format!("inst-{i:03}"),
            name: format!("Instancia {i:03}"),
            mc: "1.21.4".into(),
            loader: "fabric".into(),
            edition: "java".into(),
            meta: "1.21.4 · Fabric".into(),
            created_at: fixtures::NOW - 1000 - i as i64,
            last_played: Some(fixtures::NOW - 60 * i as i64),
            playtime_seconds: 60 * i as u64,
        })
        .collect()
}

struct App {
    _ui: MainWindow,
    ctl: Rc<Controller>,
    bus: EventBus,
    _rt: tokio::runtime::Runtime,
    /// Times the relay asked to reload the list: one for the final `AccountsChanged`
    /// and one for each `Lagged` (the bus keeps 1024 and the relay did not keep up).
    recargas: Arc<AtomicUsize>,
    /// The producer already sent the close (an earlier reload comes from a `Lagged`).
    cierre: Arc<AtomicBool>,
    /// Descargas repetidas por un `Lagged`.
    lagged: Cell<u64>,
    /// Inicio repaints of the last measured download.
    repintados: Cell<u64>,
    /// UI thread CPU of each measured download (ns).
    cpu: std::cell::RefCell<Vec<u64>>,
    /// Close latency of each measured download (ns).
    latencia: std::cell::RefCell<Vec<u64>>,
    refrescos: Rc<Cell<u64>>,
    tarea: Cell<u64>,
    _resto: Vec<Box<dyn std::any::Any>>,
}

fn app(n: usize) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    backend::install(ctl.clone());
    ctl.set_instances(registros(n));
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    acc.set_accounts(Ok(fixtures::sample_accounts()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let servers = Servers::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    {
        let (c, s) = (content.clone(), servers.clone());
        ctl.on_refresh(move |_| {
            c.refresh();
            s.refresh();
        });
    }
    let refrescos = Rc::new(Cell::new(0));
    {
        let r = refrescos.clone();
        ctl.on_refresh(move |_| r.set(r.get() + 1));
    }
    ui.show().unwrap();
    ctl.play("inst-000");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let bus = EventBus::new();
    let recargas = Arc::new(AtomicUsize::new(0));
    let cierre = Arc::new(AtomicBool::new(false));
    let (cuenta, fin, rx) = (recargas.clone(), cierre.clone(), bus.subscribe());
    rt.spawn(relay(
        rx,
        || async { vec![] },
        move || {
            cuenta.fetch_add(1, Ordering::SeqCst);
            if fin.swap(false, Ordering::SeqCst) {
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
            }
        },
    ));
    std::thread::sleep(Duration::from_millis(50));
    App {
        _ui: ui,
        ctl,
        bus,
        _rt: rt,
        recargas,
        cierre,
        lagged: Cell::new(0),
        repintados: Cell::new(0),
        cpu: Default::default(),
        latencia: Default::default(),
        refrescos,
        tarea: Cell::new(1000),
        _resto: vec![
            Box::new(acc),
            Box::new(content),
            Box::new(servers),
            Box::new(settings),
            Box::new(detail),
        ],
    }
}

/// Nanoseconds the current thread has been running on CPU.
fn cpu_del_hilo() -> Option<u64> {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

impl App {
    /// A download with pattern `p`: its progress events, the end and the close.
    /// Returns how long the UI thread took to handle the close (repeated
    /// if the relay lost events) and records that thread's CPU and the latency.
    fn descarga(&self, p: Patron) -> Duration {
        loop {
            let task_id = self.tarea.get() + 1;
            self.tarea.set(task_id);
            let antes = self.recargas.load(Ordering::SeqCst);
            let (bus, cierre) = (self.bus.clone(), self.cierre.clone());
            let fin = Arc::new(std::sync::Mutex::new(None));
            let fin2 = fin.clone();
            let (cpu0, r0) = (cpu_del_hilo(), self.refrescos.get());
            let t0 = Instant::now();
            let hilo = std::thread::spawn(move || {
                p.emitir(&bus, task_id);
                bus.emit(Event::TaskFinished {
                    task_id,
                    ok: true,
                    message: None,
                });
                cierre.store(true, Ordering::SeqCst);
                *fin2.lock().unwrap() = Some(Instant::now());
                bus.emit(Event::AccountsChanged);
            });
            slint::run_event_loop().unwrap();
            let t = t0.elapsed();
            let cpu1 = cpu_del_hilo();
            hilo.join().unwrap();
            if self.recargas.load(Ordering::SeqCst) != antes + 1 {
                self.lagged.set(self.lagged.get() + 1);
                continue;
            }
            self.repintados.set(self.refrescos.get() - r0);
            if let (Some(a), Some(b)) = (cpu0, cpu1) {
                self.cpu.borrow_mut().push(b - a);
            }
            let fin = fin.lock().unwrap().expect("el productor terminó");
            self.latencia
                .borrow_mut()
                .push((t0 + t).saturating_duration_since(fin).as_nanos() as u64);
            return t;
        }
    }

    /// Median, minimum and maximum (ms) of the measurements in ns of `v`.
    fn resumen(v: &std::cell::RefCell<Vec<u64>>) -> Option<(f64, f64, f64)> {
        let mut v = v.borrow().clone();
        v.sort_unstable();
        let ms = |ns: u64| ns as f64 / 1e6;
        Some((ms(*v.get(v.len() / 2)?), ms(v[0]), ms(*v.last()?)))
    }

    fn vaciar(&self) {
        self.cpu.borrow_mut().clear();
        self.latencia.borrow_mut().clear();
        self.lagged.set(0);
    }
}

fn progreso(c: &mut Criterion) {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let patrones = [
        Patron::Stat64,
        Patron::Ritmo {
            n: 500,
            por_segundo: 250,
        },
        Patron::Ritmo {
            n: 1000,
            por_segundo: 1000,
        },
        Patron::Rafaga,
    ];
    let mut group = c.benchmark_group("progreso");
    group.sample_size(10);
    group.warm_up_time(Duration::from_millis(500));
    for n in [17usize, 200] {
        let a = app(n);
        for p in patrones {
            let nombre = format!("{} ({n} instancias)", p.nombre());
            a.descarga(p); // calienta
            a.vaciar();
            a.descarga(p);
            eprintln!(
                "progreso/{nombre}: refrescos de Inicio por descarga = {}",
                a.repintados.get()
            );
            assert_eq!(a.ctl.model.borrow().phase("inst-000"), Phase::Preparing);
            group.bench_function(
                BenchmarkId::new(p.nombre(), format!("{n}_instancias")),
                |b| {
                    b.iter_custom(|iters| (0..iters).map(|_| a.descarga(p)).sum());
                },
            );
            eprintln!(
                "progreso/{nombre}: descargas repetidas por Lagged = {}",
                a.lagged.get()
            );
            if let Some((m, lo, hi)) = App::resumen(&a.cpu) {
                eprintln!(
                    "progreso/{nombre}: CPU del hilo de la UI por descarga = {m:.2} ms (mín {lo:.2}, máx {hi:.2})"
                );
            }
            if let Some((m, lo, hi)) = App::resumen(&a.latencia) {
                eprintln!(
                    "progreso/{nombre}: latencia del cierre = {m:.2} ms (mín {lo:.2}, máx {hi:.2})"
                );
            }
            a.vaciar();
        }
    }
    group.finish();
}

criterion_group!(benches, progreso);
criterion_main!(benches);
