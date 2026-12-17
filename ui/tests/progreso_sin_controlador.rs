//! Un `Progress` que llega antes de que haya controlador no se queda
//! esperando una entrega que nunca ocurrirá: el aviso a la UI se descarta y
//! los `Progress` siguientes, ya con controlador, se pintan.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;
use comun::NoActions;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lcore::events::{Event, EventBus, ProgressUnit};
use shard_ui::MainWindow;
use shard_ui::backend::{self, relay};
use shard_ui::controller::Controller;
use shard_ui::fixtures::sample_instances;
use shard_ui::instances::Phase;

/// Corre el bucle de eventos hasta que `cond` se cumpla (30 s como mucho).
fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    let start = Instant::now();
    let timer = slint::Timer::default();
    let ok = Rc::new(Cell::new(false));
    let ok2 = ok.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(5),
        move || {
            if cond() || start.elapsed() > Duration::from_secs(30) {
                ok2.set(cond());
                let _ = slint::quit_event_loop();
            }
        },
    );
    while !ok.get() && start.elapsed() <= Duration::from_secs(30) {
        slint::run_event_loop().unwrap();
    }
    assert!(ok.get(), "no llegó: {what}");
}

fn progreso(done: u64) -> Event {
    Event::Progress {
        task_id: 7,
        owner: None,
        stage: "assets".into(),
        done,
        total: 10,
        unit: ProgressUnit::Files,
    }
}

/// Deja que el relé procese lo emitido y que la UI atienda lo que le mandó.
fn asentar(rt: &tokio::runtime::Runtime) {
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(100)).await });
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::SingleShot,
        Duration::from_millis(50),
        || {
            let _ = slint::quit_event_loop();
        },
    );
    slint::run_event_loop().unwrap();
}

#[test]
fn un_progress_sin_controlador_no_traga_los_siguientes() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| 1_700_000_000), Box::new(NoActions));
    ctl.set_instances(sample_instances());
    let id = sample_instances().remove(0).id;
    ctl.play(&id);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let bus = EventBus::new();
    rt.spawn(relay(bus.subscribe(), || async { vec![] }, || {}));
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });

    // Sin controlador instalado: la UI atiende el aviso y no hay a quién dárselo.
    bus.emit(progreso(1));
    asentar(&rt);

    // Ya con controlador, sin ningún evento de otro tipo entre medias.
    backend::install(ctl.clone());
    bus.emit(progreso(2));
    bus.emit(progreso(3));
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(100)).await });
    let c = ctl.clone();
    wait("el progreso posterior al controlador", move || {
        c.model.borrow().phase(&id) == (Phase::Downloading { done: 3, total: 10 })
    });
}
