//! If the UI's event loop loses events (the bus holds 1024 and the receiver gets `Lagged`),
//! the UI resynchronizes with the core: every live session has its console registered and
//! its instance "Iniciando" or "En juego", the instance whose session ended without the
//! event arriving stops being shown as "En juego" and the instance list is read again (time
//! played and last session that event would have brought). Each live session's console
//! says that some of its lines may be missing.
//!
//! No network or Java: the bus is an `EventBus` of its own and the "live sessions" are given
//! by a list that the test changes. Tokio's time is moved by the test (a single-thread
//! runtime that only advances when told to), so the overflow does not depend on the
//! scheduler. A single `#[test]`: Slint's test backend starts once per process.

mod comun;
use comun::NoActions;

use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lcore::events::{Event, EventBus, LogStream};
use lcore::launch::GameInfo;
use shard_ui::MainWindow;
use shard_ui::backend::{self, relay};
use shard_ui::console::Console;
use shard_ui::controller::Controller;
use shard_ui::fixtures::Recorder;
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;

/// Runs the event loop until `cond` holds (30 s at most). On each turn it also lets the
/// relay's runtime advance, so the condition does not depend on how long a loaded machine
/// takes to drain the batches.
fn wait(rt: &Rc<tokio::runtime::Runtime>, what: &str, cond: impl Fn() -> bool + 'static) {
    let start = Instant::now();
    let timer = slint::Timer::default();
    let ok = Rc::new(std::cell::Cell::new(false));
    let ok2 = ok.clone();
    let rt = rt.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(10),
        move || {
            rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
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

fn juego(game_id: u64, instance_id: &str) -> GameInfo {
    GameInfo {
        game_id,
        instance_id: instance_id.into(),
        pid: None,
        started_at: 0,
    }
}

fn linea(game_id: u64, i: usize) -> Event {
    Event::GameLog {
        game_id,
        stream: LogStream::Stdout,
        line: format!("[Render thread/INFO]: línea {i}"),
    }
}

#[test]
fn tras_perder_eventos_la_ui_vuelve_a_coincidir_con_el_nucleo() {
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
    backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(Recorder::default()));
    let consola = Console::new(&ui, &detail);

    // A single-thread runtime that only advances inside `avanzar` and `wait`.
    let rt = Rc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let avanzar =
        |ms: u64| rt.block_on(async { tokio::time::sleep(Duration::from_millis(ms)).await });

    let bus = EventBus::new();
    let vivas: Arc<Mutex<Vec<GameInfo>>> = Arc::default();
    let lee = vivas.clone();
    let running = move || {
        let v = lee.lock().unwrap().clone();
        async move { v }
    };
    let recargas = Arc::new(AtomicUsize::new(0));
    let cuenta = recargas.clone();
    rt.spawn(relay(bus.subscribe(), running, move || {
        cuenta.fetch_add(1, Ordering::SeqCst);
    }));
    avanzar(50); // reads the live sessions (none) and keeps waiting for events

    let fase = {
        let ctl = ctl.clone();
        move |id: &str| ctl.model.borrow().phase(id)
    };
    let en_marcha = |p: Phase| matches!(p, Phase::Starting | Phase::Running);

    // B starts normally: the event arrives.
    *vivas.lock().unwrap() = vec![juego(2, "b")];
    bus.emit(Event::GameStarted {
        game_id: 2,
        instance_id: "b".into(),
        pid: None,
    });
    avanzar(50);
    let f = fase.clone();
    wait(&rt, "B arrancada", move || en_marcha(f("b")));

    // B ends and A starts, and in between more lines enter than fit in the bus without the
    // relay running: B's `GameExited`, A's `GameStarted` and A's first lines are lost.
    *vivas.lock().unwrap() = vec![juego(1, "a")];
    bus.emit(Event::GameExited {
        game_id: 2,
        instance_id: "b".into(),
        code: Some(0),
        seconds_played: 3,
    });
    bus.emit(Event::GameStarted {
        game_id: 1,
        instance_id: "a".into(),
        pid: None,
    });
    for i in 0..2500 {
        bus.emit(linea(1, i));
    }

    let f = fase.clone();
    wait(
        &rt,
        "la fase de A y de B vuelven a coincidir con el núcleo",
        move || en_marcha(f("a")) && f("b") == Phase::Idle,
    );
    // The overflow took a `GameExited` with it: the list is read again.
    let n = recargas.clone();
    wait(&rt, "recarga de la lista tras el desborde", move || {
        n.load(Ordering::SeqCst) >= 1
    });
    let c = consola.clone();
    wait(&rt, "la consola de A recibe sus líneas", move || {
        c.buffer("a")
            .is_some_and(|b| b.game == Some(1) && !b.is_empty())
    });

    // The console says that lines may be missing: they were lost without a trace before.
    let aviso = shard_ui::i18n::text("es", "consoleLinesSkipped");
    let c = consola.clone();
    wait(
        &rt,
        "aviso de líneas perdidas en la consola de A",
        move || {
            c.buffer("a")
                .is_some_and(|b| (0..b.len()).any(|i| b.get(i).is_some_and(|e| e.text == aviso)))
        },
    );

    // And what arrives after the resync is seen in the instance's console.
    bus.emit(linea(1, 9999));
    let c = consola.clone();
    wait(&rt, "línea posterior al resync", move || {
        c.buffer("a").is_some_and(|b| {
            (0..b.len()).any(|i| b.get(i).is_some_and(|e| e.text.ends_with("línea 9999")))
        })
    });

    // A pending batch of a session whose `GameStarted` was lost is not discarded: its
    // instance's console is registered before receiving it.
    let antes = recargas.load(Ordering::SeqCst);
    *vivas.lock().unwrap() = vec![juego(1, "a"), juego(3, "c")];
    for i in 0..10 {
        bus.emit(Event::GameLog {
            game_id: 3,
            stream: LogStream::Stdout,
            line: format!("[Render thread/INFO]: previa {i}"),
        });
    }
    avanzar(1); // the relay receives them and leaves them in the batch, without draining it yet
    for i in 0..2500 {
        bus.emit(linea(1, 20_000 + i));
    }
    let f = fase.clone();
    wait(&rt, "C en marcha tras el segundo desborde", move || {
        en_marcha(f("c"))
    });
    let c = consola.clone();
    wait(
        &rt,
        "las líneas previas de C llegan a su consola",
        move || {
            c.buffer("c").is_some_and(|b| {
                (0..b.len()).any(|i| b.get(i).is_some_and(|e| e.text.ends_with("previa 0")))
            })
        },
    );
    assert!(
        recargas.load(Ordering::SeqCst) > antes,
        "el segundo desborde también recarga la lista"
    );
}
