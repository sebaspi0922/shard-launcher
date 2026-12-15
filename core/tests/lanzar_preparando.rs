//! Si otro proceso abre la instancia mientras esta se prepara (descargas), el
//! lanzamiento se rinde justo antes de abrir el juego: no hay dos Minecraft sobre
//! la misma carpeta `game/` ni se pisa el registro de la primera partida.
//!
//! Solo en Unix: hace falta un proceso vivo con el `game_dir` en su línea de
//! comandos, y con `sh` es trivial.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use serde_json::json;
use sha1::Digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const CLIENTE: &[u8] = b"cliente";

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(data))
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

/// Contesta con el jar del cliente, pero solo cuando el test da paso: así la
/// instancia se queda «preparándose» el tiempo que haga falta.
struct JarTrasLaSenal {
    senal: Mutex<mpsc::Receiver<()>>,
    llegada: mpsc::Sender<()>,
}

impl Respond for JarTrasLaSenal {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let _ = self.llegada.send(());
        let _ = self.senal.lock().unwrap().recv_timeout(Duration::from_secs(60));
        ResponseTemplate::new(200).set_body_bytes(CLIENTE)
    }
}

/// Proceso que hace de juego de la instancia; se mata al soltarlo.
struct Juego(std::process::Child);

impl Juego {
    /// Lanza `sh` con el `game_dir` en su línea de comandos y vuelve cuando ya
    /// está quieto: dice «listo» y se queda leyendo su entrada, sin hijos ni exec
    /// pendientes. En macOS, mientras un proceso arranca o hace fork, el kernel
    /// puede negar sus argumentos (EIO) y `sysinfo` lo ve sin línea de comandos,
    /// es decir, «muerto»; un `sleep` en primer plano lo hacía a ratos.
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
        let linea = listo.recv_timeout(Duration::from_secs(30)).expect("el juego ajeno no arrancó");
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
    // Después del servidor: si el test falla antes de dar paso, `dar_paso` se suelta
    // primero (se destruye en orden inverso), el respondedor ve el canal cerrado y
    // el servidor no espera sus 60 s.
    let (dar_paso, senal) = mpsc::channel();
    let (llegada, descarga_empezada) = mpsc::channel();
    Mock::given(method("GET"))
        .and(path("/cliente.jar"))
        .respond_with(JarTrasLaSenal { senal: Mutex::new(senal), llegada })
        .mount(&server)
        .await;

    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap();
    // Versión sin instalar: el cliente se descarga al preparar el lanzamiento.
    let paths = core.paths();
    let index = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    write(&paths.assets_dir().join("indexes/vacio.json"), &index);
    let version = json!({
        "id": "falsa",
        "downloads": { "client": {
            "url": format!("{}/cliente.jar", server.uri()),
            "sha1": sha1_hex(CLIENTE),
            "size": CLIENTE.len()
        } },
        "assetIndex": { "id": "vacio", "url": format!("{}/vacio.json", server.uri()), "sha1": sha1_hex(&index), "size": index.len() },
        "libraries": []
    });
    write(&paths.versions_dir().join("falsa/falsa.json"), &serde_json::to_vec(&version).unwrap());
    core.add_offline_account("Alex").await.unwrap();
    let id = core
        .create_instance(NewInstance {
            name: "X".into(),
            game: GameVersion { mc: "falsa".into(), loader: LoaderKind::Vanilla, loader_version: None },
        })
        .await
        .unwrap()
        .id;
    // Con Java propia no hay que instalar ninguno: si llegara a abrirse, `sh` falla enseguida.
    core.update_instance(&id, |i| i.java.path = Some("/bin/sh".into())).await.unwrap();

    // `shard launch X` empieza y se queda descargando el cliente.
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
    assert!(!core.is_instance_running(&id).await, "todavía no hay partida: se está preparando");

    // Mientras, otro proceso abre la misma instancia (`--detach`, la app...).
    let game_dir = core.instance_game_dir(&id).unwrap();
    let ajeno = Juego::abrir(&game_dir);
    let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let registro = format!(r#"{{"started_at":{started},"pid":{},"running":true}}"#, ajeno.0.id());
    let archivo = core.instance_dir(&id).unwrap().join(".last_launch.json");
    std::fs::write(&archivo, &registro).unwrap();
    assert!(core.is_instance_running(&id).await, "el juego ajeno está vivo y su registro lo dice");

    // Termina la descarga: el lanzamiento se rinde en vez de abrir un segundo juego.
    dar_paso.send(()).unwrap();
    let resultado = tokio::time::timeout(Duration::from_secs(30), lanzamiento).await.unwrap().unwrap();
    match resultado {
        Err(e) => assert_eq!(e.kind(), "instance_running"),
        Ok(g) => panic!("abrió un segundo juego: {g:?}"),
    }
    assert!(core.running_games().await.is_empty(), "este proceso no vigila ningún juego");
    assert_eq!(std::fs::read_to_string(&archivo).unwrap(), registro, "el registro de la primera partida sigue intacto");
}
