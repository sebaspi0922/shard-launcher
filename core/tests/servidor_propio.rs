//! Servidores propios con procesos de verdad, sin red ni cuentas: el supervisor
//! (`__host-run`), la parada ordenada con plazo, el registro entre procesos y el pid
//! reciclado.
//!
//! Va con `harness = false` porque `start_hosted_server` relanza el ejecutable actual
//! (`current_exe`) como supervisor: aquí ese ejecutable es este mismo binario, que en
//! su `main` hace de supervisor, de servidor falso o corre las pruebas según sus
//! argumentos.

mod comun;

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use lcore::Core;
use lcore::hosting::{
    ConsentVia, HOST_RUN_ARG, HostState, HostStatus, NewHostedServer, RunRecord, RunState,
    ServerKind, ServerLaunch, run_host_supervisor,
};

/// Argumento que convierte este binario en un servidor falso: `obediente` sale con
/// `stop`; `terco` lo ignora.
const SERVIDOR_FALSO: &str = "--shard-servidor-falso";
/// Un proceso cualquiera que se queda abierto (el «pid reciclado»).
const DORMIR: &str = "--shard-dormir";
/// As the server program: the supervisor never starts it. It writes its pid to
/// `slow.pid` in the server folder and sleeps.
const SLOW_SUPERVISOR: &str = "--shard-slow-supervisor";
/// Nadie queda vivo para siempre si una prueba falla a medias.
const VIDA_MAXIMA: Duration = Duration::from_secs(120);

const PRUEBAS: [&str; 6] = [
    "prende_contesta_list_y_se_apaga_con_stop",
    "el_que_ignora_stop_se_cierra_al_vencer_el_plazo",
    "tras_reiniciar_el_launcher_lo_encuentra_y_lo_apaga",
    "un_pid_reciclado_no_es_el_servidor",
    "starts_with_a_long_data_folder",
    "a_start_that_times_out_leaves_nothing_running",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some(HOST_RUN_ARG) if args.get(4).map(String::as_str) == Some(SLOW_SUPERVISOR) => {
            let pid = std::process::id().to_string();
            std::fs::write(Path::new(&args[2]).join("slow.pid"), pid).unwrap();
            return std::thread::sleep(VIDA_MAXIMA);
        }
        Some(HOST_RUN_ARG) => {
            let rt = runtime();
            let rest = std::env::args_os().skip(2);
            std::process::exit(rt.block_on(run_host_supervisor(rest)));
        }
        Some(SERVIDOR_FALSO) => return servidor_falso(&args[2]),
        Some(DORMIR) => return std::thread::sleep(VIDA_MAXIMA),
        _ => {}
    }
    for prueba in comun::pruebas_pedidas(&args[1..], &PRUEBAS) {
        let ini = Instant::now();
        let rt = runtime();
        match prueba {
            "prende_contesta_list_y_se_apaga_con_stop" => rt.block_on(prende_y_se_apaga()),
            "el_que_ignora_stop_se_cierra_al_vencer_el_plazo" => rt.block_on(el_terco()),
            "tras_reiniciar_el_launcher_lo_encuentra_y_lo_apaga" => rt.block_on(tras_reiniciar()),
            "un_pid_reciclado_no_es_el_servidor" => rt.block_on(pid_reciclado()),
            "starts_with_a_long_data_folder" => rt.block_on(long_data_folder()),
            "a_start_that_times_out_leaves_nothing_running" => rt.block_on(start_times_out()),
            otra => unreachable!("{otra}"),
        }
        println!("test {prueba} ... ok ({:?})", ini.elapsed());
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Lo que hace un servidor de Minecraft por la consola, en pequeño.
fn servidor_falso(modo: &str) {
    let terco = modo == "terco";
    let mut out = std::io::stdout();
    writeln!(
        out,
        "[Server thread/INFO]: Starting minecraft server version falsa"
    )
    .unwrap();
    eprintln!("[Server thread/WARN]: una línea por stderr");
    // Lo que el supervisor tiene que dejar escrito antes de arrancar.
    let eula = std::fs::read_to_string("eula.txt").unwrap_or_default();
    writeln!(
        out,
        "[Server thread/INFO]: eula.txt: {}",
        eula.lines().last().unwrap_or("")
    )
    .unwrap();
    writeln!(
        out,
        "[Server thread/INFO]: Done (0.042s)! For help, type \"help\""
    )
    .unwrap();
    out.flush().unwrap();
    let mut invitados = std::collections::HashSet::new();
    for linea in std::io::stdin().lock().lines() {
        let Ok(linea) = linea else { break };
        match linea.trim() {
            "list" => {
                // Un jugador que se hace pasar por la respuesta, y la de verdad.
                writeln!(
                    out,
                    "[Server thread/INFO]: <Beto> There are 9 of a max of 9 players online: Mallory"
                )
                .unwrap();
                writeln!(
                    out,
                    "[Server thread/INFO]: There are 1 of a max of 20 players online: Ana"
                )
                .unwrap();
            }
            orden if orden.starts_with("whitelist add ") => {
                let nombre = &orden["whitelist add ".len()..];
                // A player faking the answer in the chat comes first.
                writeln!(
                    out,
                    "[Server thread/INFO]: <Beto> Added {nombre} to the whitelist"
                )
                .unwrap();
                let respuesta = if nombre == "Nadie" {
                    "That player does not exist".to_owned()
                } else if invitados.insert(nombre.to_lowercase()) {
                    format!("Added {nombre} to the whitelist")
                } else {
                    "Player is already whitelisted".to_owned()
                };
                writeln!(out, "[Server thread/INFO]: {respuesta}").unwrap();
            }
            "stop" if !terco => {
                writeln!(out, "[Server thread/INFO]: Stopping the server").unwrap();
                out.flush().unwrap();
                std::process::exit(0);
            }
            otra => writeln!(out, "[Server thread/INFO]: Unknown command: {otra}").unwrap(),
        }
        out.flush().unwrap();
    }
    if terco {
        std::thread::sleep(VIDA_MAXIMA);
    }
}

fn lanzamiento(modo: &str) -> ServerLaunch {
    ServerLaunch {
        program: std::env::current_exe().unwrap(),
        args: vec![SERVIDOR_FALSO.into(), modo.into()],
    }
}

/// Un servidor Vanilla con el EULA aceptado.
async fn servidor_aceptado(core: &Core) -> String {
    accepted_server_named(core, "Con amigos").await
}

async fn accepted_server_named(core: &Core, name: &str) -> String {
    let s = core
        .create_hosted_server(NewHostedServer {
            name: name.into(),
            instance_id: None,
            kind: ServerKind::Vanilla,
            mc: "1.21.4".into(),
            loader_version: None,
        })
        .await
        .unwrap();
    core.accept_server_eula(&s.id, ConsentVia::Cli)
        .await
        .unwrap();
    s.id
}

async fn esperar_listo(core: &Core, id: &str) -> HostStatus {
    let limite = Instant::now() + Duration::from_secs(30);
    loop {
        let estado = core.hosted_server_status(id).await.unwrap();
        if estado.ready {
            return estado;
        }
        assert!(Instant::now() < limite, "no quedó listo: {estado:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn vivo(pid: u32) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    sys.process(pid)
        .is_some_and(|p| p.status() != ProcessStatus::Zombie)
}

fn registro(dir: &Path) -> RunRecord {
    serde_json::from_slice(&std::fs::read(dir.join(".run.json")).unwrap()).unwrap()
}

async fn prende_y_se_apaga() {
    let datos = tempfile::tempdir().unwrap();
    let core = comun::abrir_sin_red(datos.path()).await;
    let s = core
        .create_hosted_server(NewHostedServer {
            name: "Survival".into(),
            instance_id: None,
            kind: ServerKind::Vanilla,
            mc: "1.21.4".into(),
            loader_version: None,
        })
        .await
        .unwrap();
    let carpeta = core.hosted_server_dir(&s.id).unwrap();

    // Sin el EULA aceptado no arranca ni deja `eula.txt`.
    let e = core
        .start_hosted_server(&s.id, lanzamiento("obediente"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "consent_required");
    assert!(!carpeta.join("server/eula.txt").exists());

    core.accept_server_eula(&s.id, ConsentVia::Cli)
        .await
        .unwrap();
    // Un programa que no existe: el error del sistema llega a quien lo prende.
    let roto = ServerLaunch {
        program: carpeta.join("no-existe"),
        args: Vec::new(),
    };
    let e = core.start_hosted_server(&s.id, roto).await.unwrap_err();
    assert_eq!((e.kind(), e.cause()), ("io", Some("not_found")), "{e}");
    assert_eq!(
        core.hosted_server_status(&s.id).await.unwrap().state,
        HostState::Stopped
    );

    let estado = core
        .start_hosted_server(&s.id, lanzamiento("obediente"))
        .await
        .unwrap();
    assert_eq!(estado.state, HostState::Running);
    assert!(estado.supervised);
    let pid = estado.pid.expect("pid del servidor");
    assert!(vivo(pid));

    let listo = esperar_listo(&core, &s.id).await;
    assert_eq!(listo.pid, Some(pid));
    let eula = std::fs::read_to_string(carpeta.join("server/eula.txt")).unwrap();
    assert!(eula.ends_with("eula=true\n"), "{eula}");

    let jugadores = core.hosted_server_players(&s.id).await.unwrap();
    assert_eq!((jugadores.online, jugadores.max), (1, 20));
    assert_eq!(jugadores.names, ["Ana"]);

    // Invite: the server's own answer counts, not the one a player fakes in the chat.
    let invitado = core.invite_to_server(&s.id, "Juan").await.unwrap();
    assert!(invitado.added && invitado.address.is_none(), "{invitado:?}");
    let otra_vez = core.invite_to_server(&s.id, "juan").await.unwrap();
    assert!(!otra_vez.added, "{otra_vez:?}");
    let e = core.invite_to_server(&s.id, "Nadie").await.unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");

    let e = core
        .start_hosted_server(&s.id, lanzamiento("obediente"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "server_running");

    let fin = core
        .stop_hosted_server(&s.id, Duration::from_secs(20))
        .await
        .unwrap();
    assert!(!fin.forced, "{fin:?}");
    assert_eq!(fin.exit_code, Some(0));
    assert!(!vivo(pid));
    let estado = core.hosted_server_status(&s.id).await.unwrap();
    assert_eq!(estado.state, HostState::Stopped);
    let r = registro(&carpeta);
    assert_eq!(r.state, RunState::Stopped);
    assert_eq!(r.server_pid, Some(pid));
    assert!(r.ready && !r.forced && r.ended_at.is_some(), "{r:?}");

    let consola = std::fs::read_to_string(carpeta.join("server/logs/shard-console.log")).unwrap();
    for esperado in [
        "eula.txt: eula=true",
        "Done (0.042s)",
        "una línea por stderr",
        "Stopping the server",
    ] {
        assert!(consola.contains(esperado), "falta «{esperado}»:\n{consola}");
    }
    let e = core.invite_to_server(&s.id, "Juan").await.unwrap_err();
    assert_eq!(e.kind(), "server_not_running", "{e}");
    let e = core
        .stop_hosted_server(&s.id, Duration::from_secs(1))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "server_not_running");
}

async fn el_terco() {
    let datos = tempfile::tempdir().unwrap();
    let core = comun::abrir_sin_red(datos.path()).await;
    let id = servidor_aceptado(&core).await;
    core.start_hosted_server(&id, lanzamiento("terco"))
        .await
        .unwrap();
    let pid = esperar_listo(&core, &id).await.pid.unwrap();

    let ini = Instant::now();
    let fin = core
        .stop_hosted_server(&id, Duration::from_millis(800))
        .await
        .unwrap();
    assert!(fin.forced, "{fin:?}");
    assert!(
        ini.elapsed() >= Duration::from_millis(800),
        "{:?}",
        ini.elapsed()
    );
    assert!(!vivo(pid));
    assert_eq!(
        core.hosted_server_status(&id).await.unwrap().state,
        HostState::Stopped
    );
    let r = registro(&core.hosted_server_dir(&id).unwrap());
    assert!(r.forced && r.state == RunState::Stopped, "{r:?}");
    let consola = std::fs::read_to_string(
        core.hosted_server_dir(&id)
            .unwrap()
            .join("server/logs/shard-console.log"),
    )
    .unwrap();
    assert!(consola.contains("Unknown command: stop"), "{consola}");
}

async fn tras_reiniciar() {
    let datos = tempfile::tempdir().unwrap();
    let primero = comun::abrir_sin_red(datos.path()).await;
    let id = servidor_aceptado(&primero).await;
    primero
        .start_hosted_server(&id, lanzamiento("obediente"))
        .await
        .unwrap();
    let pid = esperar_listo(&primero, &id).await.pid.unwrap();
    // El launcher se cierra; el servidor no depende de él.
    drop(primero);

    let segundo = comun::abrir_sin_red(datos.path()).await;
    let estado = segundo.hosted_server_status(&id).await.unwrap();
    assert_eq!(estado.state, HostState::Running);
    assert_eq!(estado.pid, Some(pid));
    assert!(estado.ready && estado.supervised, "{estado:?}");
    let fin = segundo
        .stop_hosted_server(&id, Duration::from_secs(20))
        .await
        .unwrap();
    assert!(!fin.forced, "{fin:?}");
    assert!(!vivo(pid));
}

/// Un `.run.json` de un servidor cuyo supervisor ya no está y cuyo pid lo usa ahora
/// otro proceso: no cuenta como prendido y no se cierra. Con la hora de arranque y el
/// ejecutable correctos sí es el servidor (huérfano) y `stop` lo cierra.
async fn pid_reciclado() {
    let datos = tempfile::tempdir().unwrap();
    let core = comun::abrir_sin_red(datos.path()).await;
    let id = servidor_aceptado(&core).await;
    let carpeta = core.hosted_server_dir(&id).unwrap();

    let mut otro = std::process::Command::new(std::env::current_exe().unwrap());
    otro.arg(DORMIR);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut otro, 0);
    let mut otro = otro.spawn().unwrap();
    let pid = otro.id();
    let (inicio, exe) = {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
        );
        let p = sys.process(Pid::from_u32(pid)).unwrap();
        (p.start_time() as i64, p.exe().map(Path::to_path_buf))
    };
    let escribir = |server_started_at: i64| {
        let r = RunRecord {
            supervisor_pid: 1,
            started_at: inicio,
            server_pid: Some(pid),
            server_started_at: Some(server_started_at),
            server_exe: exe.clone(),
            control: carpeta.join("control.sock"),
            state: RunState::Running,
            ready: true,
            ended_at: None,
            exit_code: None,
            forced: false,
            error: None,
            os_error: None,
        };
        std::fs::write(carpeta.join(".run.json"), serde_json::to_vec(&r).unwrap()).unwrap();
    };

    // El servidor arrancó hace una hora: este proceso, con su pid, es otro.
    escribir(inicio - 3600);
    let estado = core.hosted_server_status(&id).await.unwrap();
    assert_eq!(estado.state, HostState::Stopped, "{estado:?}");
    let e = core
        .stop_hosted_server(&id, Duration::from_secs(1))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "server_not_running");
    let e = core.hosted_server_players(&id).await.unwrap_err();
    assert_eq!(e.kind(), "server_not_running");
    assert!(
        otro.try_wait().unwrap().is_none(),
        "se cerró un proceso ajeno"
    );

    // Con su hora de arranque y su ejecutable es el servidor, sin supervisor.
    escribir(inicio);
    let estado = core.hosted_server_status(&id).await.unwrap();
    assert_eq!(estado.state, HostState::Running, "{estado:?}");
    assert_eq!(estado.pid, Some(pid));
    assert!(!estado.supervised);
    let e = core
        .start_hosted_server(&id, lanzamiento("obediente"))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "server_running");
    let fin = core
        .stop_hosted_server(&id, Duration::from_secs(1))
        .await
        .unwrap();
    assert!(fin.forced, "{fin:?}");
    let limite = Instant::now() + Duration::from_secs(10);
    while otro.try_wait().unwrap().is_none() {
        assert!(Instant::now() < limite, "el huérfano sigue vivo");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The server folder can be longer than a Unix socket path allows (`sun_path` is 104
/// bytes on macOS, 108 on Linux): a 32-character id under
/// `/Users/<name>/Library/Application Support/shard` already passes it. The server still
/// starts and stops.
async fn long_data_folder() {
    if cfg!(windows) {
        return;
    }
    let base = tempfile::tempdir().unwrap();
    // 66 bytes: `<data>/hosting/<32-char id>/control.sock` would be 120.
    let pad = 66usize
        .saturating_sub(base.path().as_os_str().len() + 1)
        .max(1);
    let datos = base.path().join("d".repeat(pad));
    let core = comun::abrir_sin_red(&datos).await;
    let id = accepted_server_named(&core, &"x".repeat(40)).await;
    assert_eq!(id.len(), 32);
    let carpeta = core.hosted_server_dir(&id).unwrap();
    assert!(carpeta.join("control.sock").as_os_str().len() > 107);

    core.start_hosted_server(&id, lanzamiento("obediente"))
        .await
        .unwrap();
    let estado = esperar_listo(&core, &id).await;
    assert_eq!(estado.state, HostState::Running, "{estado:?}");
    assert!(estado.supervised, "{estado:?}");
    let fin = core
        .stop_hosted_server(&id, Duration::from_secs(10))
        .await
        .unwrap();
    assert!(!fin.forced, "{fin:?}");
}

/// If the supervisor does not start the server in time, start fails and does not leave
/// the supervisor behind to start it later.
async fn start_times_out() {
    let datos = tempfile::tempdir().unwrap();
    let core = comun::abrir_sin_red(datos.path()).await;
    let id = servidor_aceptado(&core).await;
    let carpeta = core.hosted_server_dir(&id).unwrap();
    let launch = ServerLaunch {
        program: SLOW_SUPERVISOR.into(),
        args: Vec::new(),
    };
    let e = core.start_hosted_server(&id, launch).await.unwrap_err();
    assert_eq!(e.kind(), "io", "{e}");
    let pid: u32 = std::fs::read_to_string(carpeta.join("slow.pid"))
        .unwrap()
        .parse()
        .unwrap();
    let limite = Instant::now() + Duration::from_secs(10);
    while vivo(pid) {
        assert!(Instant::now() < limite, "the supervisor is still running");
        std::thread::sleep(Duration::from_millis(50));
    }
}
