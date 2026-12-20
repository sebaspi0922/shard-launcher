//! The `Progress` events that pile up while the UI is busy arrive together: a single
//! repaint per batch and not one per file. What is seen does not change (the bar ends at
//! the last value and the order with other events is kept): a `TaskFinished` between two
//! batches returns the instance to «Preparando» before the next batch sets it to
//! downloading.
//!
//! No network or Java: the bus is its own `EventBus` and the single-thread runtime only
//! advances when the test says so, so all the events are in the relay before the UI loop
//! handles the first one. A single `#[test]`: Slint's test backend starts once per process.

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

/// Runs the event loop until `cond` holds (30 s at most).
fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    let start = Instant::now();
    let timer = slint::Timer::default();
    let ok = Rc::new(Cell::new(false));
    let ok2 = ok.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(5),
        move || {
            if cond() {
                ok2.set(true);
                let _ = slint::quit_event_loop();
            } else if start.elapsed() > Duration::from_secs(30) {
                let _ = slint::quit_event_loop();
            }
        },
    );
    while !ok.get() && start.elapsed() <= Duration::from_secs(30) {
        slint::run_event_loop().unwrap();
    }
    assert!(ok.get(), "no llegó: {what}");
}

fn progreso(task_id: u64, stage: &str, done: u64, total: u64) -> Event {
    Event::Progress {
        task_id,
        owner: None,
        stage: stage.into(),
        done,
        total,
        unit: ProgressUnit::Files,
    }
}

#[test]
fn los_progress_acumulados_se_pintan_una_vez_por_tanda() {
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
    backend::install(ctl.clone());
    let id = sample_instances().remove(0).id;
    ctl.play(&id);
    assert_eq!(ctl.model.borrow().phase(&id), Phase::Preparing);

    let refrescos = Rc::new(Cell::new(0u32));
    let r = refrescos.clone();
    ctl.on_refresh(move |_| r.set(r.get() + 1));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let bus = EventBus::new();
    rt.spawn(relay(bus.subscribe(), || async { vec![] }, || {}));
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });

    // Download of libraries (400 files and their end) and then that of assets, with another
    // size. That is 400 + 1 + 400 events: they fit in the bus (1024), the relay loses none
    // (no `Lagged`) and the test exercises only the batch path.
    const N: u64 = 400;
    for done in 1..=N {
        bus.emit(progreso(7, "libraries", done, N));
    }
    bus.emit(Event::TaskFinished {
        task_id: 7,
        ok: true,
        message: None,
    });
    for done in 1..=N {
        bus.emit(progreso(8, "assets", done, N + 1));
    }
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(100)).await });

    // The UI has not handled any of this yet. If the assets batch had merged with the
    // libraries one, the `TaskFinished` would leave it in «Preparando»; this way it ends at
    // the last value of the second task.
    let c = ctl.clone();
    let id2 = id.clone();
    wait(
        "la barra acaba en el último valor de la segunda tarea",
        move || {
            c.model.borrow().phase(&id2)
                == (Phase::Downloading {
                    done: N,
                    total: N + 1,
                })
        },
    );
    assert!(
        refrescos.get() <= 4,
        "{} repintados para {} eventos de progreso: debería ser uno por tanda",
        refrescos.get(),
        2 * N
    );

    // What arrives later, with the UI up to date, is painted too.
    bus.emit(progreso(8, "assets", N + 1, N + 1));
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });
    let c = ctl.clone();
    wait("un progreso posterior", move || {
        c.model.borrow().phase(&id)
            == (Phase::Downloading {
                done: N + 1,
                total: N + 1,
            })
    });
}
