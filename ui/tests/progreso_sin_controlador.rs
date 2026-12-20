//! A `Progress` that arrives before there is a controller does not wait for a delivery that
//! will never happen: the notice to the UI is discarded and the following `Progress`
//! events, already with a controller, are painted.
//!
//! A single `#[test]`: Slint's test backend starts once per process.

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

/// Lets the relay process what was emitted and the UI handle what it was sent.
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

    // No controller installed: the UI handles the notice and there is nobody to give it to.
    bus.emit(progreso(1));
    asentar(&rt);

    // Now with a controller, with no event of another kind in between.
    backend::install(ctl.clone());
    bus.emit(progreso(2));
    bus.emit(progreso(3));
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(100)).await });
    let c = ctl.clone();
    wait("el progreso posterior al controlador", move || {
        c.model.borrow().phase(&id) == (Phase::Downloading { done: 3, total: 10 })
    });
}
