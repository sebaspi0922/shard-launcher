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
