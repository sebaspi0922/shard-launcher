//! La UI muestra «En juego» (y bloquea Jugar y Copias, que dependen de esa
//! fase) para toda partida viva de la instancia, también la que no lanzó esta
//! sesión: una de la sesión anterior de la app o la de `shard launch --detach`.
//! Y vuelve a inactivo cuando esa partida termina, sin que llegue ningún
//! evento (viven en otro proceso). Y al morir, la lista recoge el tiempo jugado
//! y la última partida, que nadie más iba a sumar en esta sesión.
//!
//! Solo en Unix: hace falta un proceso con el `game_dir` en la línea de
//! comandos, y con `sh` es trivial. Un solo `#[test]` (el backend de pruebas de
//! Slint se inicia una vez por proceso).

#![cfg(unix)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::{Core, Options};
use shard_ui::MainWindow;
use shard_ui::backend::{self, Backend};
use shard_ui::controller::{Actions, Controller};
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
    let ok = std::rc::Rc::new(std::cell::Cell::new(false));
    let ok2 = ok.clone();
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(10), move || {
        if done.get() {
            return;
        }
        if cond() {
            done.set(true);
            ok2.set(true);
            let _ = slint::quit_event_loop();
        } else if start.elapsed() > Duration::from_secs(30) {
            done.set(true);
            let _ = slint::quit_event_loop();
        }
    });
    while !ok.get() && start.elapsed() <= Duration::from_secs(30) {
        slint::run_event_loop().unwrap();
    }
    assert!(ok.get(), "no llegó: {what}");
}

/// Proceso que hace de juego de la instancia; se mata al soltarlo.
struct Juego(std::process::Child);

impl Drop for Juego {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Abre un juego «de otro proceso»: vivo, con el `game_dir` en su línea de
/// comandos y registrado como abierto en `.last_launch.json`, desde hace `hace` segundos.
fn abrir_juego_ajeno(rt: &tokio::runtime::Runtime, core: &Core, id: &str, hace: u64) -> Juego {
    let game_dir = core.instance_game_dir(id).unwrap();
    // `; :` evita que el shell haga exec de sleep y pierda el argumento.
    let juego = Juego(std::process::Command::new("sh").args(["-c", "sleep 60; :"]).arg(&game_dir).spawn().unwrap());
    let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - hace;
    // El final de una partida que nadie vigiló se estima con la última escritura del log.
    std::fs::create_dir_all(game_dir.join("logs")).unwrap();
    std::fs::write(game_dir.join("logs/latest.log"), "[Render thread/INFO]: listo\n").unwrap();
    let record = format!(r#"{{"started_at":{started},"pid":{},"running":true}}"#, juego.0.id());
    std::fs::write(core.instance_dir(id).unwrap().join(".last_launch.json"), record).unwrap();
    // `spawn` vuelve antes de que el kernel publique los argumentos del exec.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !rt.block_on(core.is_instance_running(id)) {
        assert!(Instant::now() < deadline, "el juego de prueba no llegó a verse vivo");
        std::thread::sleep(Duration::from_millis(10));
    }
    juego
}

#[test]
fn la_ui_refleja_las_partidas_de_otros_procesos() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions { mock_time: false, threading: true, renderer_name: Some("software".into()) },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    let nueva = |name: &str| {
        rt.block_on(core.create_instance(NewInstance {
            name: name.into(),
            game: GameVersion { mc: "1.21.5".into(), loader: LoaderKind::Vanilla, loader_version: None },
        }))
        .unwrap()
        .id
    };
    let (a, b) = (nueva("A"), nueva("B"));
    // La partida de A viene de una sesión anterior: ya está viva al abrir la app.
    let juego_a = abrir_juego_ajeno(&rt, &core, &a, 600);

    let ui = MainWindow::new().unwrap();
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let ctl = Controller::new(&ui, "es", Box::new(now), Box::new(NoActions));
    backend::install(ctl.clone());
    let backend = Backend::new(core.clone(), rt.handle().clone());
    backend.load();
    backend.pump_events();

    let fase = {
        let ctl = ctl.clone();
        move |id: &str| ctl.model.borrow().phase(id)
    };
    let (f, a2) = (fase.clone(), a.clone());
    wait("A en juego al abrir", move || f(&a2) == Phase::Running);
    assert_eq!(fase(&b), Phase::Idle, "B no tiene partida");

    // Termina la de A: la UI lo nota sin ningún evento del núcleo.
    drop(juego_a);
    let (f, a2) = (fase.clone(), a.clone());
    wait("A inactiva al cerrarse", move || f(&a2) == Phase::Idle);
    // Y la lista ya muestra los ~10 minutos jugados y la última partida.
    let (ctl2, a2) = (ctl.clone(), a.clone());
    wait("tiempo jugado de A", move || {
        let m = ctl2.model.borrow();
        m.by_id(&a2).is_some_and(|r| r.playtime_seconds >= 590 && r.last_played.is_some())
    });

    // `shard launch B --detach` con la app abierta.
    let juego_b = abrir_juego_ajeno(&rt, &core, &b, 60);
    let (f, b2) = (fase.clone(), b.clone());
    wait("B en juego tras --detach", move || f(&b2) == Phase::Running);
    assert_eq!(fase(&a), Phase::Idle);
    drop(juego_b);
    let (f, b2) = (fase.clone(), b.clone());
    wait("B inactiva al cerrarse", move || f(&b2) == Phase::Idle);
}
