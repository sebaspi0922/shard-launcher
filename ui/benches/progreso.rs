//! Progreso de una descarga: lo que cae en el hilo de la UI según cómo emite
//! el núcleo (`download_all`) sus `Progress`. El núcleo emite en un hilo, el
//! relé (`backend::relay`) los pasa a la UI y se mide hasta que el hilo de la
//! UI atiende el último: el cierre es un `AccountsChanged`, que el relé
//! entrega después de todo lo anterior y tras el cual llama a la recarga (ahí
//! se avisa a la UI de que acabó).
//!
//! Patrones de emisión de `download_all`, tal como están hoy en main:
//! - `stat_64`: lanzamiento normal (`Verify::Size`) con los 4000 assets ya en
//!   disco. La pasada de `stat` avisa cada 64 archivos (`AVISO_CADA`): unos 63
//!   `Progress` seguidos en pocos ms, no 4000.
//! - `ritmo_250` y `ritmo_1000`: un `Progress` por archivo descargado, o por
//!   cada 128 KiB de una descarga grande (el runtime de Java, el cliente), a
//!   250 o 1000 por segundo (unos 31 o 125 MB/s). Es lo que deja una descarga
//!   en frío limitada por la red.
//! - `rafaga_4000`: 4000 `Progress` en ~7 ms, uno por archivo, sin red: lo que
//!   hace `Verify::Full` (reparar con hash) sobre archivos buenos. Solo lo
//!   llama la CLI (`shard launch --verify`); la app no. Es el techo de lo que
//!   puede ganar la mejora, no un flujo de la app.
//!
//! Se mide el reloj de pared, la latencia del cierre (cuánto tarda la UI en
//! atenderlo tras emitirse) y, en Linux, la CPU del hilo de la UI
//! (`/proc/thread-self/schedstat`), que no incluye la espera al productor: es
//! el trabajo de la UI. Una descarga en la que el relé se retrasa más de 1024
//! eventos (`Lagged`) se repite.
//!
//! La app tiene los controladores de `main.rs` que escuchan el refresco
//! (Inicio con `N` instancias, Contenido, Servidores, Ajustes, Detalle) y una
//! instancia en «Preparando». Se escribe también cuántos refrescos de Inicio
//! hubo por tanda y el estado final de la barra.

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

/// Archivos de una descarga con los 4000 assets de un 1.21.
const ARCHIVOS: u64 = 4000;
/// Cuántos emite el hilo del núcleo antes de ceder en la ráfaga (el bus guarda 1024).
const RAFAGA: u64 = 64;

/// Cómo emite el núcleo sus `Progress` (ver arriba).
#[derive(Clone, Copy)]
enum Patron {
    /// Pasada de `stat`: un aviso cada 64 archivos, con un respiro corto.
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

    /// Emite el patrón en el bus.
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
    /// Veces que el relé pidió recargar la lista: una por el `AccountsChanged`
    /// final y otra por cada `Lagged` (el bus guarda 1024 y el relé no llegó).
    recargas: Arc<AtomicUsize>,
    /// El productor ya mandó el cierre (una recarga anterior es de un `Lagged`).
    cierre: Arc<AtomicBool>,
    /// Descargas repetidas por un `Lagged`.
    lagged: Cell<u64>,
    /// Repintados de Inicio de la última descarga medida.
    repintados: Cell<u64>,
    /// CPU del hilo de la UI de cada descarga medida (ns).
    cpu: std::cell::RefCell<Vec<u64>>,
    /// Latencia del cierre de cada descarga medida (ns).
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

/// Nanosegundos que lleva corriendo en CPU el hilo actual.
fn cpu_del_hilo() -> Option<u64> {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

impl App {
    /// Una descarga con el patrón `p`: sus progresos, el fin y el cierre.
    /// Devuelve lo que tardó el hilo de la UI en atender el cierre (se repite
    /// si el relé perdió eventos) y apunta la CPU de ese hilo y la latencia.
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

    /// Mediana, mínimo y máximo (ms) de las medidas en ns de `v`.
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
