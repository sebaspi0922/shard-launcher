//! Si el bucle de eventos de la UI pierde eventos (el bus guarda 1024 y el
//! receptor recibe `Lagged`), la UI se resincroniza con el núcleo: toda
//! partida viva tiene su consola registrada y su instancia «Iniciando» o «En
//! juego», y la instancia cuya partida terminó sin que llegara el evento deja
//! de verse «En juego».
//!
//! Sin red ni Java: el bus es un `EventBus` propio y las «partidas vivas» las
//! da una lista que el test cambia. El tiempo de tokio lo mueve el test (un
//! runtime de un hilo que solo avanza cuando lo manda), así que el desborde
//! no depende del planificador. Un solo `#[test]`: el backend de pruebas de
//! Slint se inicia una vez por proceso.

use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lcore::events::{Event, EventBus, LogStream};
use lcore::launch::GameInfo;
use shard_ui::MainWindow;
use shard_ui::backend::{self, relay};
use shard_ui::console::Console;
use shard_ui::controller::{Actions, Controller};
use shard_ui::fixtures::Recorder;
use shard_ui::instance::InstanceDetail;
use shard_ui::instances::Phase;

struct NoActions;

impl Actions for NoActions {
    fn open_instance(&self, _: &str) {}
    fn play(&self, _: &str) {}
    fn new_instance(&self) {}
    fn show_trash(&self) {}
}

/// Corre el bucle de eventos hasta que `cond` se cumpla (30 s como mucho).
fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    let start = Instant::now();
    let timer = slint::Timer::default();
    let ok = Rc::new(std::cell::Cell::new(false));
    let ok2 = ok.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(10), move || {
        if cond() {
            ok2.set(true);
            let _ = slint::quit_event_loop();
        } else if start.elapsed() > Duration::from_secs(30) {
            let _ = slint::quit_event_loop();
        }
    });
    while !ok.get() && start.elapsed() <= Duration::from_secs(30) {
        slint::run_event_loop().unwrap();
    }
    assert!(ok.get(), "no llegó: {what}");
}

fn juego(game_id: u64, instance_id: &str) -> GameInfo {
    GameInfo { game_id, instance_id: instance_id.into(), pid: None, started_at: 0 }
}

fn linea(game_id: u64, i: usize) -> Event {
    Event::GameLog { game_id, stream: LogStream::Stdout, line: format!("[Render thread/INFO]: línea {i}") }
}

#[test]
fn tras_perder_eventos_la_ui_vuelve_a_coincidir_con_el_nucleo() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions { mock_time: false, threading: true, renderer_name: Some("software".into()) },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| 1_700_000_000), Box::new(NoActions));
    backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(Recorder::default()));
    let consola = Console::new(&ui, &detail);

    // Un runtime de un hilo que solo avanza dentro de `avanzar`.
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let avanzar = |ms: u64| rt.block_on(async { tokio::time::sleep(Duration::from_millis(ms)).await });

    let bus = EventBus::new();
    let vivas: Arc<Mutex<Vec<GameInfo>>> = Arc::default();
    let lee = vivas.clone();
    let running = move || {
        let v = lee.lock().unwrap().clone();
        async move { v }
    };
    rt.spawn(relay(bus.subscribe(), running, || {}));
    avanzar(50); // lee las partidas vivas (ninguna) y se queda esperando eventos

    let fase = {
        let ctl = ctl.clone();
        move |id: &str| ctl.model.borrow().phase(id)
    };
    let en_marcha = |p: Phase| matches!(p, Phase::Starting | Phase::Running);

    // B arranca con normalidad: el evento llega.
    *vivas.lock().unwrap() = vec![juego(2, "b")];
    bus.emit(Event::GameStarted { game_id: 2, instance_id: "b".into(), pid: None });
    avanzar(50);
    let f = fase.clone();
    wait("B arrancada", move || en_marcha(f("b")));

    // B termina y arranca A, y entre medias entran más líneas de las que caben
    // en el bus sin que el relé corra: se pierden `GameExited` de B,
    // `GameStarted` de A y las primeras líneas de A.
    *vivas.lock().unwrap() = vec![juego(1, "a")];
    bus.emit(Event::GameExited { game_id: 2, instance_id: "b".into(), code: Some(0), seconds_played: 3 });
    bus.emit(Event::GameStarted { game_id: 1, instance_id: "a".into(), pid: None });
    for i in 0..2500 {
        bus.emit(linea(1, i));
    }
    avanzar(400);

    let f = fase.clone();
    wait("la fase de A y de B vuelven a coincidir con el núcleo", move || en_marcha(f("a")) && f("b") == Phase::Idle);
    let c = consola.clone();
    wait("la consola de A recibe sus líneas", move || c.buffer("a").is_some_and(|b| b.game == Some(1) && !b.is_empty()));

    // Y lo que llega después del resync se ve en la consola de la instancia.
    bus.emit(linea(1, 9999));
    avanzar(400);
    let c = consola.clone();
    wait("línea posterior al resync", move || {
        c.buffer("a").is_some_and(|b| (0..b.len()).any(|i| b.get(i).is_some_and(|e| e.text.ends_with("línea 9999"))))
    });
}
