//! Si el juego muere pero su vigilante sigue vaciando los logs (el hijo de Java
//! dejó la salida heredada abierta) y otro proceso relanza la instancia, el
//! tiempo de la primera partida no se pierde, aunque otra instancia tenga el
//! `.last_launch.json` ilegible y `reconcile_sessions` falle entera.
//!
//! Solo en Unix: el «juego» es un script de `sh`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use serde_json::json;
use sha1::Digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLIENTE: &[u8] = b"cliente";

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(data))
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

async fn abrir(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap()
}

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

    // Versión sin instalar: el cliente se descarga al preparar el primer lanzamiento.
    let paths = a.paths();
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
        // Como en un juego real: sin `--gameDir` el «Java» vivo no se reconoce
        // por sus argumentos y no se espera de verdad a que muera.
        "minecraftArguments": "--gameDir ${game_directory}",
        "libraries": []
    });
    write(&paths.versions_dir().join("falsa/falsa.json"), &serde_json::to_vec(&version).unwrap());
    a.add_offline_account("Alex").await.unwrap();

    // El «Java»: muere enseguida pero deja un hijo con la salida abierta hasta
    // que el test cree `puerta`; mientras, el vigilante no termina.
    let puerta = dir.path().join("puerta");
    let java = dir.path().join("java.sh");
    write(
        &java,
        format!("#!/bin/sh\n(while [ ! -e '{}' ]; do sleep 0.05; done) &\nexit 0\n", puerta.display()).as_bytes(),
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut ids = Vec::new();
    // `list_instances` ordena por nombre: la ilegible («A») va antes que X.
    for name in ["X", "A"] {
        let id = a
            .create_instance(NewInstance {
                name: name.into(),
                game: GameVersion { mc: "falsa".into(), loader: LoaderKind::Vanilla, loader_version: None },
            })
            .await
            .unwrap()
            .id;
        a.update_instance(&id, |i| i.java.path = Some(java.clone())).await.unwrap();
        ids.push(id);
    }
    let (x, y) = (&ids[0], &ids[1]);

    // `a` abre X y vigila su partida.
    let primera = a.launch(x, LaunchOptions::default()).await.unwrap();
    // Un juego real escribe su log; el final de la partida se estima con él.
    let logs = a.instance_game_dir(x).unwrap().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let log = std::fs::File::create(logs.join("latest.log")).unwrap();
    log.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(primera.started_at as u64 + 100)).unwrap();
    // El proceso del juego ya murió, pero `a` sigue vigilándolo.
    esperar("el juego muera", async || !b.is_instance_running(x).await).await;
    assert_eq!(a.running_games().await.len(), 1);

    // Otra instancia con el registro ilegible: `b` no puede reconciliar a la vez todas.
    write(&a.instance_dir(y).unwrap().join(".last_launch.json"), b"{ no es json");
    assert!(b.reconcile_sessions().await.is_err());

    // `b` ve X libre y la relanza.
    b.launch(x, LaunchOptions::default()).await.unwrap();

    // Se cierran las salidas: acaban los dos vigilantes.
    std::fs::write(&puerta, b"").unwrap();
    esperar("acaben los dos vigilantes", async || {
        a.running_games().await.is_empty() && b.running_games().await.is_empty()
    })
    .await;
    let jugado = a.get_instance(x).await.unwrap().playtime_seconds;
    assert!(jugado >= 100, "el tiempo de la primera partida se perdió: {jugado} s");
}
