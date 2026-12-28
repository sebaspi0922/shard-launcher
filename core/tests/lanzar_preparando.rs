//! If another process opens the instance while this one is being prepared (downloads), the
//! launch gives up right before opening the game: there are not two Minecrafts on
//! the same `game/` folder and the registry of the first session is not overwritten.
//!
//! Unix only: it needs a live process with the `game_dir` in its command line,
//! and with `sh` it is trivial.
#![cfg(unix)]

mod comun;

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use comun::escribir_version_falsa;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const CLIENTE: &[u8] = b"cliente";

/// Answers with the client jar, but only when the test gives the go-ahead: that way the
/// instance stays "preparing" ("preparándose") for as long as needed.
struct JarTrasLaSenal {
    senal: Mutex<mpsc::Receiver<()>>,
    llegada: mpsc::Sender<()>,
}

impl Respond for JarTrasLaSenal {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let _ = self.llegada.send(());
        let _ = self
            .senal
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(60));
        ResponseTemplate::new(200).set_body_bytes(CLIENTE)
    }
}

/// Process that acts as the instance's game; it is killed when dropped.
struct Juego(std::process::Child);

impl Juego {
    /// Launches `sh` with the `game_dir` in its command line and returns once it is
    /// still: it says "listo" and stays reading its input, with no children or pending exec.
    /// On macOS, while a process starts or forks, the kernel may deny its arguments (EIO)
    /// and `sysinfo` sees it without a command line, that is, "dead"; a foreground
    /// `sleep` did that at times.
    fn abrir(game_dir: &Path) -> Self {
        let mut hijo = std::process::Command::new("sh")
            .args(["-c", "echo listo; read _"])
            .arg(game_dir)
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
        juego
    }
}

impl Drop for Juego {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn otro_proceso_abre_la_instancia_mientras_se_prepara() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    // After the server: if the test fails before giving the go-ahead, `dar_paso` is dropped
    // first (it is destroyed in reverse order), the responder sees the channel closed and
    // the server does not wait its 60 s.
    let (dar_paso, senal) = mpsc::channel();
    let (llegada, descarga_empezada) = mpsc::channel();
    Mock::given(method("GET"))
        .and(path("/cliente.jar"))
        .respond_with(JarTrasLaSenal {
            senal: Mutex::new(senal),
            llegada,
        })
        .mount(&server)
        .await;

    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap();
    // Version not installed: the client is downloaded when preparing the launch.
    let paths = core.paths();
    escribir_version_falsa(paths, &server.uri(), CLIENTE, None);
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
    // With its own Java nothing needs installing: if it were ever opened, `sh` fails at once.
    core.update_instance(&id, |i| i.java.path = Some("/bin/sh".into()))
        .await
        .unwrap();

    // `shard launch X` starts and stays downloading the client.
    let lanzamiento = {
        let core = core.clone();
        let id = id.clone();
        tokio::spawn(async move { core.launch(&id, LaunchOptions::default()).await })
    };
    let esperar = Instant::now() + Duration::from_secs(30);
    while descarga_empezada.try_recv().is_err() {
        assert!(Instant::now() < esperar, "la descarga no empezó");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !core.is_instance_running(&id).await,
        "todavía no hay partida: se está preparando"
    );

    // Meanwhile, another process opens the same instance (`--detach`, the app...).
    let game_dir = core.instance_game_dir(&id).unwrap();
    let ajeno = Juego::abrir(&game_dir);
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let registro = format!(
        r#"{{"started_at":{started},"pid":{},"running":true}}"#,
        ajeno.0.id()
    );
    let archivo = core.instance_dir(&id).unwrap().join(".last_launch.json");
    std::fs::write(&archivo, &registro).unwrap();
    assert!(
        core.is_instance_running(&id).await,
        "el juego ajeno está vivo y su registro lo dice"
    );

    // The download finishes: the launch gives up instead of opening a second game.
    dar_paso.send(()).unwrap();
    let resultado = tokio::time::timeout(Duration::from_secs(30), lanzamiento)
        .await
        .unwrap()
        .unwrap();
    match resultado {
        Err(e) => assert_eq!(e.kind(), "instance_running"),
        Ok(g) => panic!("abrió un segundo juego: {g:?}"),
    }
    assert!(
        core.running_games().await.is_empty(),
        "este proceso no vigila ningún juego"
    );
    assert_eq!(
        std::fs::read_to_string(&archivo).unwrap(),
        registro,
        "el registro de la primera partida sigue intacto"
    );
}

/// An instance ready to launch whose client is downloaded from `base` and whose game would save a
/// world as soon as it opens.
async fn instance_that_saves_a_world(core: &Core, dir: &Path, base: &str) -> String {
    escribir_version_falsa(core.paths(), base, CLIENTE, None);
    core.add_offline_account("Alex").await.unwrap();
    let java = dir.join("java.sh");
    comun::write(&java, "#!/bin/sh\nmkdir -p saves/New\n");
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&java, mode).unwrap();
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
    core.update_instance(&id, |i| i.java.path = Some(java))
        .await
        .unwrap();
    id
}

/// The launch of a deleted instance fails and leaves nothing in its place: a game there would save
/// its worlds in a folder that is no longer an instance.
async fn assert_not_opened(
    core: &Core,
    id: &str,
    launch: tokio::task::JoinHandle<lcore::Result<lcore::launch::GameInfo>>,
) {
    let launched = tokio::time::timeout(Duration::from_secs(30), launch)
        .await
        .unwrap()
        .unwrap();
    while !core.running_games().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let folder = core.instance_dir(id).unwrap();
    let left: Option<Vec<_>> = std::fs::read_dir(&folder)
        .ok()
        .map(|d| d.map(|e| e.unwrap().file_name()).collect());
    let error = launched.map(|g| g.pid).map_err(|e| e.kind());
    assert_eq!((error, left), (Err("instance_not_found"), None));
}

/// The instance goes to the trash while its client is being downloaded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instance_deleted_while_it_is_prepared_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let (go_on, senal) = mpsc::channel();
    let (llegada, download_started) = mpsc::channel();
    Mock::given(method("GET"))
        .and(path("/cliente.jar"))
        .respond_with(JarTrasLaSenal {
            senal: Mutex::new(senal),
            llegada,
        })
        .mount(&server)
        .await;
    let core = comun::abrir(dir.path()).await;
    let id = instance_that_saves_a_world(&core, dir.path(), &server.uri()).await;

    let launch = tokio::spawn({
        let (core, id) = (core.clone(), id.clone());
        async move { core.launch(&id, LaunchOptions::default()).await }
    });
    let limit = Instant::now() + Duration::from_secs(30);
    while download_started.try_recv().is_err() {
        assert!(Instant::now() < limit, "the download did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    core.delete_instance(&id).await.unwrap();
    go_on.send(()).unwrap();
    assert_not_opened(&core, &id, launch).await;
}

/// The instance changes version while the client of the previous one is being downloaded, as when a
/// backup is restored: its worlds are not opened with the other version.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instance_that_changes_version_while_it_is_prepared_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let (go_on, senal) = mpsc::channel();
    let (llegada, download_started) = mpsc::channel();
    Mock::given(method("GET"))
        .and(path("/cliente.jar"))
        .respond_with(JarTrasLaSenal {
            senal: Mutex::new(senal),
            llegada,
        })
        .mount(&server)
        .await;
    let core = comun::abrir(dir.path()).await;
    let id = instance_that_saves_a_world(&core, dir.path(), &server.uri()).await;

    let launch = tokio::spawn({
        let (core, id) = (core.clone(), id.clone());
        async move { core.launch(&id, LaunchOptions::default()).await }
    });
    let limit = Instant::now() + Duration::from_secs(30);
    while download_started.try_recv().is_err() {
        assert!(Instant::now() < limit, "the download did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    core.update_instance(&id, |i| i.game.mc = "1.20.1".into())
        .await
        .unwrap();
    go_on.send(()).unwrap();
    let launched = tokio::time::timeout(Duration::from_secs(30), launch)
        .await
        .unwrap()
        .unwrap();
    while !core.running_games().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let world = core.instance_game_dir(&id).unwrap().join("saves/New");
    let error = launched.map(|g| g.pid).map_err(|e| e.kind());
    assert_eq!((error, world.exists()), (Err("invalid_input"), false));
}

/// The instance goes to the trash once everything is ready, while the launch waits for another
/// Shard to finish opening a game.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instance_deleted_right_before_opening_it_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let core = comun::abrir_sin_red(dir.path()).await;
    let id = instance_that_saves_a_world(&core, dir.path(), "http://invalid.test").await;
    // Already installed: nothing to download.
    comun::write(core.paths().versions_dir().join("falsa/falsa.jar"), CLIENTE);
    let locks = core.paths().root().join("locks");
    std::fs::create_dir_all(&locks).unwrap();
    let turn = std::fs::File::create(locks.join("sessions.lock")).unwrap();
    turn.lock().unwrap();
    // Preparing the launch creates it again.
    let game_dir = core.instance_game_dir(&id).unwrap();
    let _ = std::fs::remove_dir_all(&game_dir);

    let launch = tokio::spawn({
        let (core, id) = (core.clone(), id.clone());
        async move { core.launch(&id, LaunchOptions::default()).await }
    });
    let limit = Instant::now() + Duration::from_secs(30);
    while !game_dir.exists() {
        assert!(Instant::now() < limit, "the launch was not prepared");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // From here on it only has to build the arguments.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!launch.is_finished());
    core.delete_instance(&id).await.unwrap();
    drop(turn);
    assert_not_opened(&core, &id, launch).await;
}

/// The instance is deleted while its client is being downloaded, and another one takes its id: the
/// game that opens at the end would be of an instance in which nobody pressed Play.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instance_created_again_while_the_deleted_one_is_prepared_is_not_opened() {
    deleted_while_it_downloads(false).await;
}

/// The same when it is the one that comes back from the trash: deleting it ended its launch, and
/// nobody has pressed Play since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instance_recovered_while_it_is_prepared_is_not_opened() {
    deleted_while_it_downloads(true).await;
}

async fn deleted_while_it_downloads(recovered: bool) {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let (go_on, senal) = mpsc::channel();
    let (llegada, download_started) = mpsc::channel();
    Mock::given(method("GET"))
        .and(path("/cliente.jar"))
        .respond_with(JarTrasLaSenal {
            senal: Mutex::new(senal),
            llegada,
        })
        .mount(&server)
        .await;
    let core = comun::abrir(dir.path()).await;
    let id = instance_that_saves_a_world(&core, dir.path(), &server.uri()).await;
    // Created some time ago.
    core.update_instance(&id, |i| i.created_at -= 60)
        .await
        .unwrap();

    let launch = tokio::spawn({
        let (core, id) = (core.clone(), id.clone());
        async move { core.launch(&id, LaunchOptions::default()).await }
    });
    let limit = Instant::now() + Duration::from_secs(30);
    while download_started.try_recv().is_err() {
        assert!(Instant::now() < limit, "the download did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let trashed = core.delete_instance(&id).await.unwrap();
    let again = if recovered {
        core.restore_instance(&trashed.trash_id).await.unwrap()
    } else {
        core.create_instance(NewInstance {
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
    };
    assert_eq!(again.id, id, "a deleted id is free");
    go_on.send(()).unwrap();
    let launched = tokio::time::timeout(Duration::from_secs(30), launch)
        .await
        .unwrap()
        .unwrap();
    while !core.running_games().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let world = core.instance_game_dir(&id).unwrap().join("saves/New");
    let opened = launched.map(|g| g.pid).ok();
    assert_eq!((opened, world.exists()), (None, false));
}
