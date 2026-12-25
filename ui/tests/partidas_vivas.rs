//! The UI shows «En juego» (and blocks Jugar and Copias, which depend on that phase) for
//! every live game session of the instance, also one that this session did not launch: one
//! from the app's previous session or the one from `shard launch --detach`. And it goes back
//! to idle when that session ends, without any event arriving (they live in another
//! process). And when it dies, the list picks up the time played and the last session,
//! which nobody else was going to add in this session. And Parar closes it.
//!
//! Unix only: it needs a process with the `game_dir` in its command line, and with `sh`
//! that is trivial. A single `#[test]` (Slint's test backend starts once per process).

#![cfg(unix)]

mod comun;
use comun::wait_hasta;

use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::{Core, Options};
use shard_ui::MainWindow;
use shard_ui::backend::{self, Backend, CoreActions};
use shard_ui::controller::Controller;
use shard_ui::friends::{CoreFriends, Friends, FriendsActions};
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::instances::Phase;
use shard_ui::{FriendsState, InstanceTab};
use slint::ComponentHandle;

/// Runs the event loop until `cond` holds (30 s at most).
fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    wait_hasta(what, 30, cond);
}

/// Process that acts as the instance's game; it is killed when dropped.
struct Juego(std::process::Child);

impl Drop for Juego {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Opens a game "from another process": alive, with the `game_dir` in its command line and
/// registered as open in `.last_launch.json`, since `hace` seconds ago.
///
/// The helper says "ready" and keeps reading its input, with no children or pending exec,
/// and the test waits for that notice instead of polling. On macOS, while a process starts or
/// forks, the kernel may deny its arguments (EIO) and `sysinfo` sees it without a command
/// line, that is, "dead"; a foreground `sleep` did that from time to time, even after having
/// been seen alive.
fn abrir_juego_ajeno(rt: &tokio::runtime::Runtime, core: &Core, id: &str, hace: u64) -> Juego {
    let game_dir = core.instance_game_dir(id).unwrap();
    let mut hijo = std::process::Command::new("sh")
        .args(["-c", "echo listo; read _"])
        .arg(&game_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let salida = hijo.stdout.take().unwrap();
    let juego = Juego(hijo);
    let (avisa, listo) = mpsc::channel();
    std::thread::spawn(move || {
        let mut linea = String::new();
        let _ = BufReader::new(salida).read_line(&mut linea);
        let _ = avisa.send(linea);
    });
    let linea = listo
        .recv_timeout(Duration::from_secs(30))
        .expect("el juego ajeno no arrancó");
    assert_eq!(linea.trim(), "listo");
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - hace;
    // The end of a session that nobody watched is estimated from the log's last write.
    std::fs::create_dir_all(game_dir.join("logs")).unwrap();
    std::fs::write(
        game_dir.join("logs/latest.log"),
        "[Render thread/INFO]: listo\n",
    )
    .unwrap();
    let record = format!(
        r#"{{"started_at":{started},"pid":{},"running":true}}"#,
        juego.0.id()
    );
    std::fs::write(
        core.instance_dir(id).unwrap().join(".last_launch.json"),
        record,
    )
    .unwrap();
    assert!(
        rt.block_on(core.is_instance_running(id)),
        "el juego ajeno está vivo y su registro lo dice"
    );
    juego
}

/// The Friends tab of a game of another process keeps the link while its world is open, also when
/// the line that brought it is too far back to be read, and loses it when the world closes.
fn the_link_survives_a_long_log(ui: &MainWindow, ctl: &Rc<Controller>, core: &Core, id: &str) {
    // A runtime of its own: without tasks, every read of the log has answered.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let b = Backend::new(core.clone(), rt.handle().clone());
    let detail = InstanceDetail::new(ui, ctl.clone(), Box::new(CoreInstance(b.clone())));
    let friends = Friends::new(ui, &detail, Box::new(CoreFriends(b.clone())));
    let log = core.instance_game_dir(id).unwrap().join("logs/latest.log");
    let domain_after = |lines: &str| {
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        f.write_all(lines.as_bytes()).unwrap();
        CoreFriends(b.clone()).read_link(id, friends.epoch(id));
        let m = rt.metrics();
        wait("the log read", move || m.num_alive_tasks() == 0);
        wait("its answer on screen", || true);
        ui.global::<FriendsState>().get_domain()
    };
    detail.open(id, Some(InstanceTab::Friends));
    let link = "[12:00:00] [Netty Server IO #3/INFO]: Domain assigned: brave-otter.eu.e4mc.link\n";
    assert_eq!(domain_after(link), "brave-otter.eu.e4mc.link");
    let noise = "[12:00:01] [Render thread/INFO]: an ordinary line of a noisy mod\n".repeat(80_000);
    assert_eq!(domain_after(&noise), "brave-otter.eu.e4mc.link");
    let end = "[12:00:02] [Server thread/INFO]: Stopping server\n";
    assert_eq!(domain_after(end), "");
    assert_eq!(domain_after(link), "brave-otter.eu.e4mc.link");
    // A short log that says nothing is a new one.
    std::fs::write(&log, "").unwrap();
    assert_eq!(domain_after("[12:00:03] [main/INFO]: ready\n"), "");
    detail.close();
}

#[test]
fn la_ui_refleja_las_partidas_de_otros_procesos() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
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
            game: GameVersion {
                mc: "1.21.5".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        }))
        .unwrap()
        .id
    };
    let (a, b) = (nueva("A"), nueva("B"));
    // A's session comes from a previous session: it is already alive when the app opens.
    let juego_a = abrir_juego_ajeno(&rt, &core, &a, 600);

    let ui = MainWindow::new().unwrap();
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    let backend = Backend::new(core.clone(), rt.handle().clone());
    let ctl = Controller::new(
        &ui,
        "es",
        Box::new(now),
        Box::new(CoreActions(backend.clone())),
    );
    backend::install(ctl.clone());
    backend.load();
    backend.pump_events();

    let fase = {
        let ctl = ctl.clone();
        move |id: &str| ctl.model.borrow().phase(id)
    };
    let (f, a2) = (fase.clone(), a.clone());
    wait("A en juego al abrir", move || f(&a2) == Phase::Running);
    assert_eq!(fase(&b), Phase::Idle, "B no tiene partida");

    // A's session ends: the UI notices without any event from the core.
    drop(juego_a);
    let (f, a2) = (fase.clone(), a.clone());
    wait("A inactiva al cerrarse", move || f(&a2) == Phase::Idle);
    // And the list already shows the ~10 minutes played and the last session.
    let (ctl2, a2) = (ctl.clone(), a.clone());
    wait("tiempo jugado de A", move || {
        let m = ctl2.model.borrow();
        m.by_id(&a2)
            .is_some_and(|r| r.playtime_seconds >= 590 && r.last_played.is_some())
    });

    // `shard launch B --detach` with the app open.
    let juego_b = abrir_juego_ajeno(&rt, &core, &b, 60);
    let (f, b2) = (fase.clone(), b.clone());
    wait("B en juego tras --detach", move || f(&b2) == Phase::Running);
    assert_eq!(fase(&a), Phase::Idle);
    the_link_survives_a_long_log(&ui, &ctl, &core, &b);
    drop(juego_b);
    let (f, b2) = (fase.clone(), b.clone());
    wait("B inactiva al cerrarse", move || f(&b2) == Phase::Idle);

    // It is the test game of a bisection (here it is its own owner): Parar does not close it,
    // and it says who has it.
    let mut juego_a = abrir_juego_ajeno(&rt, &core, &a, 60);
    let (f, a2) = (fase.clone(), a.clone());
    wait("A en juego otra vez", move || f(&a2) == Phase::Running);
    let foto = core.instance_dir(&a).unwrap().join(".doctor-bisect");
    std::fs::create_dir_all(&foto).unwrap();
    std::fs::write(
        foto.join("state.json"),
        format!(
            r#"{{"enabled":[],"created_at":{},"pid":{}}}"#,
            now() + 60,
            juego_a.0.id()
        ),
    )
    .unwrap();
    ctl.ask_stop(&a);
    ctl.accept_stop();
    let u = ui.as_weak();
    wait("el aviso de Doctor", move || u.unwrap().get_toast_shown());
    assert_eq!(
        ui.get_toast_message(),
        shard_ui::i18n::text("es", "stopBisect").replace("{name}", "A")
    );
    assert!(!ctl.model.borrow().launches.stopping(&a));
    assert!(
        juego_a.0.try_wait().unwrap().is_none(),
        "la de Doctor sigue"
    );
    std::fs::remove_dir_all(&foto).unwrap();
    ui.set_toast_shown(false);

    // Parar, from the question to the end of the process (`sh` ends with SIGTERM).
    ctl.ask_stop(&a);
    assert!(
        juego_a.0.try_wait().unwrap().is_none(),
        "preguntar no cierra nada"
    );
    ctl.accept_stop();
    assert!(ctl.model.borrow().launches.stopping(&a));
    let (f, a2) = (fase.clone(), a.clone());
    wait("A inactiva tras Parar", move || f(&a2) == Phase::Idle);
    assert!(
        juego_a.0.try_wait().unwrap().is_some(),
        "el proceso terminó"
    );
    assert!(!ctl.model.borrow().launches.stopping(&a));
    assert!(!ctl.launch_failure(&a).present, "no es un fallo");
    assert!(!ui.get_toast_shown(), "{}", ui.get_toast_message());
}
