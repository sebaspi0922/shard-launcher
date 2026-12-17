//! Los `Progress` que se acumulan mientras la UI está ocupada llegan juntos:
//! un solo repintado por tanda y no uno por archivo. Lo que se ve no cambia
//! (la barra acaba en el último valor y el orden con otros eventos se
//! conserva): un `TaskFinished` entre dos tandas devuelve la instancia a
//! «Preparando» antes de que la tanda siguiente la ponga a descargar.
//!
//! Sin red ni Java: el bus es un `EventBus` propio y el runtime de un hilo
//! solo avanza cuando lo manda el test, así que todos los eventos están en el
//! relé antes de que el bucle de la UI atienda el primero. Un solo `#[test]`:
//! el backend de pruebas de Slint se inicia una vez por proceso.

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

    // Descarga de librerías (400 archivos y su fin) y luego la de assets, con
    // otro tamaño. Son 400 + 1 + 400 eventos: caben en el bus (1024), el relé
    // no pierde ninguno (sin `Lagged`) y el test prueba solo el camino de las
    // tandas.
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

    // Nada de esto lo ha atendido la UI todavía. Si la tanda de assets se
    // hubiera juntado con la de librerías, el `TaskFinished` la dejaría en
    // «Preparando»; así acaba en el último valor de la segunda tarea.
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

    // Lo que llega después, con la UI al día, también se pinta.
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
