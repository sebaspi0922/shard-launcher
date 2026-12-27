//! A game that dies from a signal (SIGSEGV from the graphics driver, SIGABRT from the
//! JVM, the OOM killer) is a failure, not a normal exit, unless Shard asked for the
//! close. With or without an exit code, everything stays as before.
//!
//! Unix only: the "game" is an `sh` script that is killed with `kill`.
#![cfg(unix)]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use comun::{abrir_sin_red, escribir_version_falsa, sha1_hex, write};
use lcore::Core;
use lcore::events::Event;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::{GameInfo, LaunchOptions};

const CLIENTE: &[u8] = b"cliente";

/// Core with an instance whose "Java" is `script` (the body of an `sh` script).
async fn instancia_con(dir: &std::path::Path, script: &str) -> (Core, String) {
    let core = abrir_sin_red(dir).await;
    // Version already installed: nothing to download.
    escribir_version_falsa(core.paths(), "http://sin-red.invalid", CLIENTE, None);
    write(core.paths().versions_dir().join("falsa/falsa.jar"), CLIENTE);
    assert_eq!(sha1_hex(CLIENTE).len(), 40);
    core.add_offline_account("Alex").await.unwrap();
    let id = core
        .create_instance(NewInstance {
            name: "X".into(),
            game: GameVersion {
                mc: "falsa".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap()
        .id;
    let java = dir.join("java.sh");
    write(
        &java,
        format!("#!/bin/sh\nulimit -c 0\n{script}\n").as_bytes(),
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    core.update_instance(&id, |i| i.java.path = Some(java.clone()))
        .await
        .unwrap();
    (core, id)
}

/// Events of the session up to its `GameExited` (included).
async fn hasta_el_cierre(
    eventos: &mut tokio::sync::broadcast::Receiver<Event>,
    game_id: u64,
) -> Vec<Event> {
    let mut vistos = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(60), eventos.recv()).await {
            Ok(Ok(e)) => {
                let es_mia = match &e {
                    Event::GameCrashed { game_id: g, .. }
                    | Event::GameExited { game_id: g, .. } => *g == game_id,
                    _ => false,
                };
                let fin = es_mia && matches!(e, Event::GameExited { .. });
                if es_mia {
                    vistos.push(e);
                }
                if fin {
                    return vistos;
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            otro => panic!("el juego no terminó: {otro:?}"),
        }
    }
}

async fn lanzar_y_esperar(script: &str) -> Vec<Event> {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instancia_con(dir.path(), script).await;
    let mut eventos = core.subscribe();
    let info = core.launch(&id, LaunchOptions::default()).await.unwrap();
    hasta_el_cierre(&mut eventos, info.game_id).await
}

/// On Windows with Java 17 or older the output of the game is in the system's encoding (cp1252),
/// not in UTF-8: a line with an accent still reaches the console and `logs/latest.log`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_that_is_not_utf8_reaches_the_console_and_the_log() {
    let dir = tempfile::tempdir().unwrap();
    // \351 is "é" in cp1252.
    let (core, id) = instancia_con(
        dir.path(),
        "echo before\n\
         printf '#@!@# Game crashed! Crash report saved to: #@!@# C:/Users/Jos\\351/crash.txt\\n'\n\
         echo after\nexit 1",
    )
    .await;
    let mut events = core.subscribe();
    let info = core.launch(&id, LaunchOptions::default()).await.unwrap();
    let mut console = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(60), events.recv())
            .await
            .unwrap()
        {
            Ok(Event::GameLog { game_id, line, .. }) if game_id == info.game_id => {
                console.push(line)
            }
            Ok(Event::GameExited { game_id, .. }) if game_id == info.game_id => break,
            _ => {}
        }
    }
    let log = std::fs::read(core.instance_dir(&id).unwrap().join("logs/latest.log")).unwrap();
    let log = String::from_utf8_lossy(&log).into_owned();
    // The lines around it do arrive.
    assert!(console.iter().any(|l| l == "before") && console.iter().any(|l| l == "after"));
    assert!(
        console.iter().any(|l| l.contains("Crash report saved to")),
        "console: {console:?}"
    );
    assert!(log.contains("Crash report saved to"), "log: {log:?}");
}

/// Shard closes with the game open and the game goes on: `shard logs` reads what
/// the game wrote after that, not a log cut at the moment Shard closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_log_of_a_game_that_outlives_shard_reaches_its_end() {
    use std::process::{Command, Stdio};

    async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
        let limit = std::time::Instant::now() + Duration::from_secs(60);
        while !ready() {
            assert!(std::time::Instant::now() < limit, "never happened: {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (go_on, done) = (dir.path().join("go-on"), dir.path().join("done"));
    // Like Minecraft: each line goes to its output and to its own `logs/latest.log`, and a
    // closed output does not kill it (the JVM ignores SIGPIPE).
    let (core, id) = instancia_con(
        dir.path(),
        &format!(
            "trap '' PIPE\nmkdir -p logs\n: > logs/latest.log\n\
             say() {{ echo \"$1\" >> logs/latest.log; echo \"$1\" 2>/dev/null; }}\n\
             say '[12:00:00] [main/INFO]: start'\n\
             until [ -e '{}' ]; do sleep 0.05; done\n\
             say 'java.lang.OutOfMemoryError: Java heap space'\n: > '{}'\nexit 1",
            go_on.display(),
            done.display()
        ),
    )
    .await;
    let shard = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_shard"));
        c.arg("--data-dir")
            .arg(dir.path())
            .args(["--offline", "--json"])
            .env_remove("SHARD_DATA_DIR")
            .env("RUST_LOG", "off");
        c
    };
    let mut launcher = shard()
        .args(["launch", &id])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let copy = core.instance_dir(&id).unwrap().join("logs/latest.log");
    wait_for("the game starts", || {
        std::fs::read_to_string(&copy).is_ok_and(|t| t.contains("start"))
    })
    .await;
    launcher.kill().unwrap();
    launcher.wait().unwrap();
    // Shard closed a minute ago.
    std::fs::File::options()
        .write(true)
        .open(&copy)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
        .unwrap();
    write(&go_on, "");
    wait_for("the game ends", || done.exists()).await;

    let out = shard().args(["logs", &id]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("OutOfMemoryError"),
        "`shard logs` says: {text}"
    );
}

/// What other players write in the chat is not the game announcing a crash report. The world of
/// a player who hosts writes it a second time, from the server thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_message_about_a_crash_report_is_not_a_crash() {
    for chat in [
        "[12:00:00] [Render thread/INFO]: [CHAT] <Bob> my crash report saved to my desktop",
        "[12:00:00] [Render thread/INFO]: [System] [CHAT] <Bob> Crash report saved to: /tmp/x.txt",
        "[12:00:00] [Server thread/INFO]: <Bob> Crash report saved to: /tmp/x.txt",
    ] {
        let events = lanzar_y_esperar(&format!("echo '{chat}'\nexit 0")).await;
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::GameCrashed { .. })),
            "{chat}: {events:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_juego_muerto_por_sigsegv_es_un_fallo_con_la_senal() {
    let eventos = lanzar_y_esperar("kill -SEGV $$").await;
    assert!(
        eventos.iter().any(
            |e| matches!(e, Event::GameCrashed { signal: Some(s), .. } if *s == libc::SIGSEGV)
        ),
        "falta el aviso de fallo con la señal 11: {eventos:?}"
    );
    assert!(
        matches!(eventos.last(), Some(Event::GameExited { code: None, .. })),
        "{eventos:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_juego_muerto_por_sigkill_es_un_fallo_con_la_senal() {
    // This is what the OOM killer does.
    let eventos = lanzar_y_esperar("kill -KILL $$").await;
    assert!(
        eventos.iter().any(
            |e| matches!(e, Event::GameCrashed { signal: Some(s), .. } if *s == libc::SIGKILL)
        ),
        "falta el aviso de fallo con la señal 9: {eventos:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn salir_con_cero_es_un_cierre_normal() {
    let eventos = lanzar_y_esperar("exit 0").await;
    assert!(
        !eventos
            .iter()
            .any(|e| matches!(e, Event::GameCrashed { .. })),
        "{eventos:?}"
    );
    assert!(
        matches!(
            eventos.last(),
            Some(Event::GameExited { code: Some(0), .. })
        ),
        "{eventos:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn salir_con_codigo_distinto_de_cero_sigue_siendo_un_fallo_sin_senal() {
    let eventos = lanzar_y_esperar("exit 3").await;
    assert!(
        eventos
            .iter()
            .any(|e| matches!(e, Event::GameCrashed { signal: None, .. })),
        "falta el aviso de fallo, sin señal: {eventos:?}"
    );
    assert!(
        matches!(
            eventos.last(),
            Some(Event::GameExited { code: Some(3), .. })
        ),
        "{eventos:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_juego_cerrado_por_shard_es_un_cierre_normal() {
    // The "game" stays alive until Shard closes it.
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instancia_con(dir.path(), "while :; do sleep 0.05; done").await;
    let mut eventos = core.subscribe();
    let info: GameInfo = core.launch(&id, LaunchOptions::default()).await.unwrap();
    assert!(
        core.stop_game(info.game_id).await,
        "la partida estaba abierta"
    );
    let vistos = hasta_el_cierre(&mut eventos, info.game_id).await;
    assert!(
        !vistos
            .iter()
            .any(|e| matches!(e, Event::GameCrashed { .. })),
        "lo cerró Shard: {vistos:?}"
    );
    assert!(
        matches!(vistos.last(), Some(Event::GameExited { code: None, .. })),
        "{vistos:?}"
    );
}

/// Waits for the "game" to print `texto`.
async fn hasta_la_linea(
    eventos: &mut tokio::sync::broadcast::Receiver<Event>,
    game_id: u64,
    texto: &str,
) {
    loop {
        match tokio::time::timeout(Duration::from_secs(60), eventos.recv()).await {
            Ok(Ok(Event::GameLog {
                game_id: g, line, ..
            })) if g == game_id && line == texto => return,
            Ok(Ok(_)) | Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            otro => panic!("el juego no dijo {texto:?}: {otro:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parar_la_instancia_le_da_tiempo_a_guardar() {
    // Like a JVM: SIGTERM makes it save and exit with 143. The trap is set before "listo".
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instancia_con(
        dir.path(),
        "trap 'echo guardado > guardado; exit 143' TERM\necho listo\nwhile :; do sleep 0.05; done",
    )
    .await;
    let mut eventos = core.subscribe();
    let info: GameInfo = core.launch(&id, LaunchOptions::default()).await.unwrap();
    hasta_la_linea(&mut eventos, info.game_id, "listo").await;

    let r = core.stop_instance(&id).await.unwrap();
    assert!(r.stopped && r.pid == info.pid, "{r:?}");
    assert!(
        core.instance_game_dir(&id)
            .unwrap()
            .join("guardado")
            .is_file(),
        "murió sin poder guardar"
    );
    assert!(
        core.running_games().await.is_empty(),
        "al volver ya no está abierta"
    );
    let vistos = hasta_el_cierre(&mut eventos, info.game_id).await;
    assert!(
        !vistos
            .iter()
            .any(|e| matches!(e, Event::GameCrashed { .. })),
        "lo cerró Shard: {vistos:?}"
    );
    assert!(
        matches!(vistos.last(), Some(Event::GameExited { code: None, .. })),
        "{vistos:?}"
    );
}

/// Several `shard instance stop` at the same time send one SIGTERM (Horizon takes the second
/// one as "now" and does not save), also one that arrives after another was killed halfway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn varios_procesos_que_paran_la_misma_partida_mandan_un_solo_sigterm() {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    /// Whatever happens in the test, no process stays alive.
    struct Proceso(Child);
    impl Drop for Proceso {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instancia_con(dir.path(), "exit 0").await;
    let game_dir = core.instance_game_dir(&id).unwrap();
    let (cuenta, fin) = (dir.path().join("sigterm"), dir.path().join("fin"));
    // The "game" counts its SIGTERMs and saves until `fin` exists. Without children: on macOS
    // the arguments of a process that forks may not be readable.
    let script = format!(
        "trap 'echo x >> \"{}\"' TERM; echo listo; until [ -e \"{}\" ]; do :; done",
        cuenta.display(),
        fin.display()
    );
    let mut juego = Proceso(
        Command::new("sh")
            .args(["-c", &script])
            .arg(&game_dir)
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut listo = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(juego.0.stdout.take().unwrap()),
        &mut listo,
    )
    .unwrap();
    assert_eq!(listo.trim(), "listo");
    let registro = serde_json::json!({
        "started_at": lcore::fsutil::now_secs(), "pid": juego.0.id(), "running": true,
    });
    write(
        core.instance_dir(&id).unwrap().join(".last_launch.json"),
        registro.to_string(),
    );

    let parar = || {
        Proceso(
            Command::new(env!("CARGO_BIN_EXE_shard"))
                .arg("--data-dir")
                .arg(dir.path())
                .args(["--offline", "--json", "instance", "stop", &id])
                .env_remove("SHARD_DATA_DIR")
                .env("RUST_LOG", "off")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };
    let mut paradas: Vec<Proceso> = (0..6).map(|_| parar()).collect();
    let limite = std::time::Instant::now() + Duration::from_secs(60);
    while !cuenta.exists() {
        assert!(std::time::Instant::now() < limite, "nadie pidió el cierre");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    drop(paradas.remove(0));
    paradas.push(parar());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let recibidos = std::fs::read_to_string(&cuenta).unwrap().lines().count();
    write(&fin, "");
    for mut parada in paradas {
        let mut json = String::new();
        std::io::Read::read_to_string(&mut parada.0.stdout.take().unwrap(), &mut json).unwrap();
        assert!(parada.0.wait().unwrap().success(), "{json}");
        let r: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(r["stopped"], true, "{r}");
    }
    assert!(juego.0.wait().unwrap().success(), "terminó por sí mismo");
    assert_eq!(recibidos, 1, "SIGTERM recibidos");
}

/// Kinds that the doctor gives after a game that ends with `script`, and its health.
async fn lo_que_dice_el_doctor(script: &str) -> (bool, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instancia_con(dir.path(), script).await;
    let mut eventos = core.subscribe();
    let info = core.launch(&id, LaunchOptions::default()).await.unwrap();
    hasta_el_cierre(&mut eventos, info.game_id).await;
    let report = core.diagnose(&id).await.unwrap();
    let kinds = report.diagnoses.iter().map(|d| d.kind.clone()).collect();
    (report.healthy, kinds)
}

/// The banner says that the game closed by surprise: the doctor cannot answer that it sees
/// nothing wrong, even if the game left no report and nothing in the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_doctor_sabe_que_el_juego_se_cerro_mal_sin_informe() {
    for (script, esperado) in [
        ("echo cargando; exit 1", "unknown_crash"),
        ("echo cargando; kill -SEGV $$", "native_crash_no_report"),
        ("echo cargando; kill -KILL $$", "closed_by_system"),
    ] {
        let (healthy, kinds) = lo_que_dice_el_doctor(script).await;
        assert!(!healthy, "{script}: {kinds:?}");
        assert!(kinds.iter().any(|k| k == esperado), "{script}: {kinds:?}");
    }
    let (healthy, kinds) = lo_que_dice_el_doctor("echo adios; exit 0").await;
    assert!(healthy, "un cierre normal: {kinds:?}");
}

/// Like `instancia_con`, but the Java of the instance is a wrapper script that opens the real
/// one as a child (`prime-run java "$@"`, without `exec`). The real one takes 2 s to save.
async fn instance_with_a_wrapper(dir: &std::path::Path) -> (Core, String) {
    let (core, id) = instancia_con(dir, "\"$0.real\" \"$@\"").await;
    let real = dir.join("java.sh.real");
    write(
        &real,
        "#!/bin/sh\nexec 2>/dev/null\ntrap 'sleep 2; echo saved > saved; exit 143' TERM\necho $$ > ready\nwhile :; do sleep 0.05; done\n",
    );
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The fake version does not pass `--gameDir`, which is how another process knows the game.
    let game_dir = core.instance_game_dir(&id).unwrap();
    let args = vec!["--gameDir".into(), game_dir.display().to_string()];
    core.update_instance(&id, |i| i.java.jvm_args = Some(args))
        .await
        .unwrap();
    (core, id)
}

/// Waits for the real Java to be ready and returns its pid.
async fn real_java(game_dir: &std::path::Path) -> i32 {
    let limit = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(pid) = std::fs::read_to_string(game_dir.join("ready"))
            .ok()
            .and_then(|t| t.trim().parse().ok())
        {
            return pid;
        }
        assert!(std::time::Instant::now() < limit, "the game did not start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// What a finished stop promises: the game saved and none of it is still open.
fn assert_saved_and_gone(game_dir: &std::path::Path, java: i32) {
    let saved = game_dir.join("saved").is_file();
    let ps = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &java.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
    // A zombie has ended: only its parent has not looked at it yet.
    let alive = !state.is_empty() && !state.starts_with('Z');
    assert!(saved && !alive, "saved: {saved}, real Java alive: {alive}");
}

/// Control: with the game's output in this process, the stop already waits for the child.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_waits_for_the_java_that_a_wrapper_opened() {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instance_with_a_wrapper(dir.path()).await;
    let game_dir = core.instance_game_dir(&id).unwrap();
    core.launch(&id, LaunchOptions::default()).await.unwrap();
    let java = real_java(&game_dir).await;
    assert!(core.stop_instance(&id).await.unwrap().stopped);
    assert_saved_and_gone(&game_dir, java);
}

/// The same when the game was opened by another Shard: `launch --detach`, then `stop`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_from_another_process_waits_for_the_java_that_a_wrapper_opened() {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instance_with_a_wrapper(dir.path()).await;
    let game_dir = core.instance_game_dir(&id).unwrap();
    let shard = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(dir.path())
            .args(["--offline", "--json"])
            .args(args)
            .env_remove("SHARD_DATA_DIR")
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    shard(&["launch", &id, "--detach"]);
    let java = real_java(&game_dir).await;
    assert_eq!(shard(&["instance", "stop", &id])["stopped"], true);
    assert_saved_and_gone(&game_dir, java);
}

/// The same in the process that opened it detached, which is what the MCP does: nobody there
/// reads the game's output.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_of_an_own_detached_game_waits_for_the_java_that_a_wrapper_opened() {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instance_with_a_wrapper(dir.path()).await;
    let game_dir = core.instance_game_dir(&id).unwrap();
    let detached = LaunchOptions {
        detached: true,
        ..LaunchOptions::default()
    };
    core.launch(&id, detached).await.unwrap();
    let java = real_java(&game_dir).await;
    assert!(core.stop_instance(&id).await.unwrap().stopped);
    assert_saved_and_gone(&game_dir, java);
}

/// A stop cut after the wrapper ended, with the real Java still saving: the next one waits for that
/// Java instead of finding nothing to stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_stop_waits_for_the_java_of_a_stop_that_was_cut() {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instance_with_a_wrapper(dir.path()).await;
    let game_dir = core.instance_game_dir(&id).unwrap();
    let shard = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(dir.path())
            .args(["--offline", "--json"])
            .args(args)
            .env_remove("SHARD_DATA_DIR")
            .env("RUST_LOG", "off")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    assert!(
        shard(&["launch", &id, "--detach"])
            .wait()
            .unwrap()
            .success()
    );
    let java = real_java(&game_dir).await;
    let wrapper = core.last_launch(&id).await.unwrap().unwrap().pid.unwrap();
    let mut cut = shard(&["instance", "stop", &id]);
    let limit = std::time::Instant::now() + Duration::from_secs(60);
    // SAFETY: signal 0 only looks at whether the process is there.
    while unsafe { libc::kill(wrapper as i32, 0) } == 0 {
        assert!(std::time::Instant::now() < limit, "the wrapper did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    cut.kill().unwrap();
    cut.wait().unwrap();
    assert!(core.is_instance_running(&id).await);
    assert!(core.stop_instance(&id).await.unwrap().stopped);
    assert_saved_and_gone(&game_dir, java);
}

/// The e4mc link is valid while the world is published, however much the game writes after it.
/// The one of a world closed before does not count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lan_link_survives_a_long_log() {
    let dir = tempfile::tempdir().unwrap();
    // 5.6 MB of log after the link, more than `read_log` reads.
    let (core, id) = instancia_con(
        dir.path(),
        "echo '[09:01:10] [Netty Server IO #1/INFO]: Domain assigned: old-world.cl.e4mc.link'\n\
         echo '[09:05:02] [Server thread/INFO]: Stopping server'\n\
         echo '[09:06:44] [Netty Server IO #3/INFO]: Domain assigned: neurotic-slug.cl.e4mc.link'\n\
         yes '[12:00:00] [Server thread/INFO]: some mod says something' | head -n 100000\n\
         echo listo\nwhile :; do sleep 0.05; done",
    )
    .await;
    let mut events = core.subscribe();
    let info = core.launch(&id, LaunchOptions::default()).await.unwrap();
    hasta_la_linea(&mut events, info.game_id, "listo").await;
    let link = core.lan_link(&id).await.unwrap();
    assert!(core.stop_game(info.game_id).await);
    assert!(link.running);
    assert_eq!(link.domain.as_deref(), Some("neurotic-slug.cl.e4mc.link"));
}

/// The open game keeps e4mc and the link: `lan off` says that it only counts once it is closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lan_off_with_the_game_open_says_that_the_link_is_still_valid() {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instancia_con(dir.path(), "echo listo\nwhile :; do sleep 0.05; done").await;
    let mut jar = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    jar.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(
        &mut jar,
        br#"{"schemaVersion": 1, "id": "e4mc_minecraft", "version": "6.2.3"}"#,
    )
    .unwrap();
    let game_dir = core.instance_game_dir(&id).unwrap();
    write(
        game_dir.join("mods/e4mc.jar"),
        jar.finish().unwrap().into_inner(),
    );
    // The CLI is another process: it knows the game by its folder, which the real one has among
    // its arguments.
    let arg = game_dir.to_string_lossy().into_owned();
    core.update_instance(&id, |i| i.java.jvm_args = Some(vec![arg]))
        .await
        .unwrap();
    let off = || {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(dir.path())
            .args(["--offline", "lan", "off", &id])
            .env_remove("SHARD_DATA_DIR")
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let mut events = core.subscribe();
    let info = core.launch(&id, LaunchOptions::default()).await.unwrap();
    hasta_la_linea(&mut events, info.game_id, "listo").await;
    let open = off();
    assert!(core.stop_game(info.game_id).await);
    hasta_el_cierre(&mut events, info.game_id).await;
    let closed = off();
    assert!(open.contains("The game is open"), "{open}");
    assert!(!closed.contains("The game is open"), "{closed}");
}
