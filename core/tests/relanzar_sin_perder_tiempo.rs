//! If the game dies but its watcher keeps draining the logs (the Java child left the
//! inherited output open) and another process relaunches the instance, the time of the
//! first session is not lost, even if another instance has an unreadable
//! `.last_launch.json` and `reconcile_sessions` fails entirely.
//!
//! Unix only: the "game" is an `sh` script.
#![cfg(unix)]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use comun::{abrir, escribir_version_falsa, write};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLIENTE: &[u8] = b"cliente";

async fn esperar<F: AsyncFn() -> bool>(que: &str, listo: F) {
    let limite = Instant::now() + Duration::from_secs(30);
    while !listo().await {
        assert!(Instant::now() < limite, "no llegó a ocurrir: {que}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relanzar_con_el_vigilante_aun_vaciando_logs_suma_la_partida_anterior() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/cliente.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(CLIENTE))
        .mount(&server)
        .await;
    let a = abrir(dir.path()).await;
    let b = abrir(dir.path()).await;

    // Version not installed: the client is downloaded when preparing the first launch.
    let paths = a.paths();
    // As in a real game: without `--gameDir` the live "Java" is not recognized
    // by its arguments and its death is not really awaited.
    escribir_version_falsa(
        paths,
        &server.uri(),
        CLIENTE,
        Some("--gameDir ${game_directory}"),
    );
    a.add_offline_account("Alex").await.unwrap();

    // The "Java": it dies right away but leaves a child with the output open until
    // the test creates `puerta`; meanwhile, the watcher does not finish.
    let puerta = dir.path().join("puerta");
    let java = dir.path().join("java.sh");
    write(
        &java,
        format!(
            "#!/bin/sh\n(while [ ! -e '{}' ]; do sleep 0.05; done) &\nexit 0\n",
            puerta.display()
        )
        .as_bytes(),
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut ids = Vec::new();
    // `list_instances` sorts by name: the unreadable one ("A") goes before X.
    for name in ["X", "A"] {
        let id = a
            .create_instance(NewInstance {
                name: name.into(),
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
        a.update_instance(&id, |i| i.java.path = Some(java.clone()))
            .await
            .unwrap();
        ids.push(id);
    }
    let (x, y) = (&ids[0], &ids[1]);

    // `a` abre X y vigila su partida.
    let primera = a.launch(x, LaunchOptions::default()).await.unwrap();
    // The Doctor compares it with what the instance has later.
    assert_eq!(
        a.last_launch(x).await.unwrap().unwrap().game,
        Some(a.get_instance(x).await.unwrap().game)
    );
    // A real game writes its log; the end of the session is estimated from it.
    let logs = a.instance_game_dir(x).unwrap().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let log = std::fs::File::create(logs.join("latest.log")).unwrap();
    log.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(primera.started_at as u64 + 100))
        .unwrap();
    // The game process already died, but `a` keeps watching it.
    esperar("el juego muera", async || !b.is_instance_running(x).await).await;
    assert_eq!(a.running_games().await.len(), 1);

    // Another instance with an unreadable registry: `b` cannot reconcile all of them at once.
    write(
        a.instance_dir(y).unwrap().join(".last_launch.json"),
        b"{ no es json",
    );
    assert!(b.reconcile_sessions().await.is_err());

    // `b` ve X libre y la relanza.
    b.launch(x, LaunchOptions::default()).await.unwrap();

    // The outputs are closed: both watchers finish.
    std::fs::write(&puerta, b"").unwrap();
    esperar("acaben los dos vigilantes", async || {
        a.running_games().await.is_empty() && b.running_games().await.is_empty()
    })
    .await;
    let jugado = a.get_instance(x).await.unwrap().playtime_seconds;
    assert!(
        jugado >= 100,
        "el tiempo de la primera partida se perdió: {jugado} s"
    );
}
