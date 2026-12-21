//! The account does not get in the way of launching: preparing the command
//! (`launch --print`) does not write `accounts.json` or the keyring if nothing changed,
//! `last_used` is set when the game opens and, as in main, without an account or
//! without a valid session nothing is downloaded.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lcore::auth::{Account, AccountKind};
use lcore::events::Event;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::secrets::{MemoryStore, SecretStore};
use lcore::{Core, Options};
use minecraft_auth::java::JavaAuthManager;
use minecraft_auth::msa::MsaToken;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use serde_json::json;
use sha1::Digest;
use wiremock::matchers::{any, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const UUID: &str = "11111111222233334444555555555555";
const CLIENTE: &[u8] = b"cliente";

/// In-memory keyring that counts writes.
#[derive(Debug, Default)]
struct Llavero {
    dentro: MemoryStore,
    escrituras: AtomicUsize,
}

impl SecretStore for Llavero {
    fn get(&self, service: &str, user: &str) -> lcore::Result<Option<String>> {
        self.dentro.get(service, user)
    }
    fn set(&self, service: &str, user: &str, secret: &str) -> lcore::Result<()> {
        self.escrituras.fetch_add(1, Ordering::SeqCst);
        self.dentro.set(service, user, secret)
    }
    fn delete(&self, service: &str, user: &str) -> lcore::Result<()> {
        self.dentro.delete(service, user)
    }
}

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(data))
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn ahora_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// SISU session with a valid token and profile: it needs no network.
async fn sesion_guardada() -> serde_json::Value {
    let manager = JavaAuthManager::builder(reqwest::Client::new()).login_msa_token(MsaToken {
        expire_time_ms: ahora_ms() + 3_600_000,
        access_token: "MSA_ACCESS_DE_PRUEBA".into(),
        refresh_token: Some("MSA_REFRESH_DE_PRUEBA".into()),
    });
    let mut json = manager.to_json().await.unwrap();
    json["minecraft_token"] = json!({
        "expire_time_ms": ahora_ms() + 3_600_000,
        "token_type": "Bearer",
        "access_token": "MC_TOKEN_1",
    });
    json["minecraft_profile"] = json!({
        "id": uuid::Uuid::parse_str(UUID).unwrap(),
        "name": "Jugador",
    });
    json
}

/// What the app stores: the session as the core serializes it.
async fn sesion_canonica() -> String {
    let json = sesion_guardada().await;
    let manager =
        lcore::auth::msa::from_saved_json(reqwest::Client::new(), &json.to_string()).unwrap();
    lcore::auth::msa::to_saved_json(&manager).await.unwrap()
}

struct Env {
    core: Core,
    llavero: Arc<Llavero>,
    instancia: String,
    _dir: tempfile::TempDir,
}

impl Env {
    /// Vanilla instance `falsa`. `cliente_url` is where the jar would be downloaded from;
    /// `instalada` leaves it already on disk. No accounts.
    async fn nuevo(cliente_url: &str, instalada: bool, offline: bool) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let llavero = Arc::new(Llavero::default());
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(llavero.clone()),
            offline,
            ..Options::default()
        })
        .await
        .unwrap();
        let paths = core.paths();
        let indice = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
        write(&paths.assets_dir().join("indexes/vacio.json"), &indice);
        let version = json!({
            "id": "falsa",
            "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name}",
            "downloads": { "client": {
                "url": cliente_url, "sha1": sha1_hex(CLIENTE), "size": CLIENTE.len(),
            } },
            "assetIndex": {
                "id": "vacio", "url": "http://sin-red.invalid/vacio.json",
                "sha1": sha1_hex(&indice), "size": indice.len(),
            },
            "libraries": []
        });
        write(
            &paths.versions_dir().join("falsa/falsa.json"),
            &serde_json::to_vec(&version).unwrap(),
        );
        if instalada {
            write(&paths.versions_dir().join("falsa/falsa.jar"), CLIENTE);
        }
        let instancia = core
            .create_instance(NewInstance {
                name: "Falsa".into(),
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
        Env {
            core,
            llavero,
            instancia,
            _dir: dir,
        }
    }

    async fn con_java(self, java: &Path) -> Env {
        let java = java.to_path_buf();
        self.core
            .update_instance(&self.instancia, |i| i.java.path = Some(java))
            .await
            .unwrap();
        self
    }

    /// Microsoft account with its session in the keyring (`sesion` as is).
    async fn con_cuenta_msa(&self, nombre: &str, sesion: &str) {
        self.llavero.dentro.set("shard.sisu", UUID, sesion).unwrap();
        let mut cuentas = self.core.accounts().await.unwrap();
        cuentas.schema = 1;
        cuentas.active = Some(UUID.into());
        cuentas.accounts.push(Account {
            id: UUID.into(),
            name: nombre.into(),
            kind: AccountKind::Msa,
            skin_url: Some("http://textures/s1".into()),
            added_at: 1,
            last_used: None,
            extra: Default::default(),
        });
        write(
            &self.core.paths().accounts_file(),
            &serde_json::to_vec_pretty(&cuentas).unwrap(),
        );
    }

    fn cuentas_en_disco(&self) -> String {
        std::fs::read_to_string(self.core.paths().accounts_file()).unwrap()
    }

    async fn cuenta(&self, id: &str) -> Account {
        let file = self.core.accounts().await.unwrap();
        file.accounts.into_iter().find(|a| a.id == id).unwrap()
    }
}

/// Pending account events in the subscription.
fn cambios_de_cuentas(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> usize {
    let mut n = 0;
    while let Ok(e) = rx.try_recv() {
        n += usize::from(matches!(e, Event::AccountsChanged));
    }
    n
}

#[tokio::test]
async fn preparar_el_comando_no_escribe_cuentas_ni_llavero() {
    for msa in [false, true] {
        let env = Env::nuevo("http://sin-red.invalid/c.jar", true, true)
            .await
            .con_java(Path::new("java-de-prueba"))
            .await;
        let cuenta = if msa {
            env.con_cuenta_msa("Jugador", &sesion_canonica().await)
                .await;
            UUID.to_owned()
        } else {
            env.core.add_offline_account("Steve").await.unwrap().id
        };
        let antes = env.cuentas_en_disco();
        let mut eventos = env.core.subscribe();
        let sets = env.llavero.escrituras.load(Ordering::SeqCst);

        let opts = LaunchOptions {
            account: Some(cuenta.clone()),
            ..LaunchOptions::default()
        };
        for _ in 0..2 {
            let (_, cmd) = env
                .core
                .prepare_launch(&env.instancia, &opts)
                .await
                .unwrap();
            assert!(
                cmd.args.iter().any(|a| a == "--username"),
                "armó la línea de órdenes"
            );
        }

        assert_eq!(
            env.cuentas_en_disco(),
            antes,
            "accounts.json igual (msa: {msa})"
        );
        assert_eq!(
            cambios_de_cuentas(&mut eventos),
            0,
            "ningún aviso de cuentas (msa: {msa})"
        );
        assert_eq!(
            env.llavero.escrituras.load(Ordering::SeqCst),
            sets,
            "sin escrituras al llavero (msa: {msa})"
        );
    }
}

#[tokio::test]
async fn sesion_distinta_a_la_guardada_se_reescribe_una_sola_vez() {
    let env = Env::nuevo("http://sin-red.invalid/c.jar", true, true)
        .await
        .con_java(Path::new("java-de-prueba"))
        .await;
    // Same session, other format: what is stored does not match what the core serializes.
    let valor = sesion_guardada().await;
    let pretty = serde_json::to_string_pretty(&valor).unwrap();
    env.con_cuenta_msa("Jugador", &pretty).await;
    let opts = LaunchOptions::default();

    env.core
        .prepare_launch(&env.instancia, &opts)
        .await
        .unwrap();
    assert_eq!(
        env.llavero.escrituras.load(Ordering::SeqCst),
        1,
        "reescrita"
    );
    let guardada = env.llavero.dentro.get("shard.sisu", UUID).unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&guardada).unwrap(),
        valor,
        "misma sesión"
    );
    assert!(
        !guardada.contains('\n'),
        "queda en el formato del núcleo: {guardada}"
    );

    env.core
        .prepare_launch(&env.instancia, &opts)
        .await
        .unwrap();
    assert_eq!(
        env.llavero.escrituras.load(Ordering::SeqCst),
        1,
        "ya igual: no se vuelve a escribir"
    );
}

#[tokio::test]
async fn el_nombre_nuevo_de_la_cuenta_se_guarda_al_preparar() {
    let env = Env::nuevo("http://sin-red.invalid/c.jar", true, true)
        .await
        .con_java(Path::new("java-de-prueba"))
        .await;
    env.con_cuenta_msa("NombreAnterior", &sesion_canonica().await)
        .await;
    let mut eventos = env.core.subscribe();

    env.core
        .prepare_launch(&env.instancia, &LaunchOptions::default())
        .await
        .unwrap();

    let cuenta = env.cuenta(UUID).await;
    assert_eq!(cuenta.name, "Jugador");
    assert_eq!(
        cambios_de_cuentas(&mut eventos),
        1,
        "la UI se entera del cambio de nombre"
    );
}

/// The "game" exits instantly and cleanly; `sh` is enough (Unix only).
#[cfg(unix)]
fn java_que_sale(dir: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let java = dir.join("java-que-sale");
    std::fs::write(&java, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    java
}

#[cfg(unix)]
async fn esperar_fin(rx: &mut tokio::sync::broadcast::Receiver<Event>, game_id: u64) {
    loop {
        match tokio::time::timeout(Duration::from_secs(60), rx.recv()).await {
            Ok(Ok(Event::GameExited { game_id: g, .. })) if g == game_id => return,
            Ok(Ok(_)) => {}
            otro => panic!("el juego no terminó: {otro:?}"),
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn lanzar_marca_last_used_y_deja_el_resto_igual() {
    let fuera = tempfile::tempdir().unwrap();
    let env = Env::nuevo("http://sin-red.invalid/c.jar", true, true)
        .await
        .con_java(&java_que_sale(fuera.path()))
        .await;
    env.con_cuenta_msa("Jugador", &sesion_canonica().await)
        .await;
    let antes = env.cuenta(UUID).await;
    let inicio = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut eventos = env.core.subscribe();

    let info = env
        .core
        .launch(&env.instancia, LaunchOptions::default())
        .await
        .unwrap();
    esperar_fin(&mut eventos, info.game_id).await;

    let despues = env.cuenta(UUID).await;
    assert!(
        despues.last_used.is_some_and(|t| t >= inicio),
        "last_used = {:?}",
        despues.last_used
    );
    let sin_marca = |a: &Account| Account {
        last_used: None,
        ..a.clone()
    };
    assert_eq!(
        sin_marca(&despues),
        sin_marca(&antes),
        "el resto de la cuenta no cambia"
    );
    let archivo = env.core.accounts().await.unwrap();
    assert_eq!(archivo.active.as_deref(), Some(UUID));
}

#[cfg(unix)]
#[tokio::test]
async fn lanzar_una_cuenta_offline_tambien_marca_last_used() {
    let fuera = tempfile::tempdir().unwrap();
    let env = Env::nuevo("http://sin-red.invalid/c.jar", true, true)
        .await
        .con_java(&java_que_sale(fuera.path()))
        .await;
    let steve = env.core.add_offline_account("Steve").await.unwrap();
    assert_eq!(steve.last_used, None);
    let inicio = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut eventos = env.core.subscribe();

    let info = env
        .core
        .launch(&env.instancia, LaunchOptions::default())
        .await
        .unwrap();
    esperar_fin(&mut eventos, info.game_id).await;

    assert!(
        env.cuenta(&steve.id)
            .await
            .last_used
            .is_some_and(|t| t >= inicio)
    );
}

#[tokio::test]
async fn si_el_juego_no_abre_no_se_marca_la_cuenta() {
    let env = Env::nuevo("http://sin-red.invalid/c.jar", true, true)
        .await
        .con_java(Path::new("/no/existe/java"))
        .await;
    let steve = env.core.add_offline_account("Steve").await.unwrap();

    let err = env
        .core
        .launch(&env.instancia, LaunchOptions::default())
        .await
        .unwrap_err();

    assert_eq!(err.kind(), "io", "falla al abrir el proceso: {err}");
    assert_eq!(env.cuenta(&steve.id).await.last_used, None);
}

/// Server that records every request and answers 404.
async fn servidor_mudo() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn sin_cuenta_no_se_descarga_nada() {
    let server = servidor_mudo().await;
    let env = Env::nuevo(&format!("{}/cliente.jar", server.uri()), false, false)
        .await
        .con_java(Path::new("java-de-prueba"))
        .await;

    let err = env
        .core
        .prepare_launch(&env.instancia, &LaunchOptions::default())
        .await
        .unwrap_err();

    assert_eq!(err.kind(), "account_not_found", "{err}");
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "no pidió nada a la red"
    );
}

#[tokio::test]
async fn sin_sesion_guardada_no_se_descarga_nada() {
    let server = servidor_mudo().await;
    let env = Env::nuevo(&format!("{}/cliente.jar", server.uri()), false, false)
        .await
        .con_java(Path::new("java-de-prueba"))
        .await;
    env.con_cuenta_msa("Jugador", "").await;
    env.llavero.dentro.delete("shard.sisu", UUID).unwrap();

    let err = env
        .core
        .prepare_launch(&env.instancia, &LaunchOptions::default())
        .await
        .unwrap_err();

    assert_eq!(err.kind(), "auth_refresh_token_missing", "{err}");
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "no pidió nada a la red"
    );
    assert!(
        !env.core
            .paths()
            .versions_dir()
            .join("falsa/falsa.jar")
            .exists()
    );
}

/// With the session expired the error is the session one (sign in again) and nothing is
/// downloaded beforehand: the account goes before the download.
#[tokio::test]
async fn con_la_sesion_caducada_no_se_descarga_nada() {
    let server = MockServer::start().await;
    let uuid = uuid::Uuid::parse_str(UUID).unwrap();
    Mock::given(method("POST"))
        .and(path("/authserver/authenticate"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "accessToken": "T0",
            "clientToken": "SHARD_CLIENT",
            "selectedProfile": {"id": uuid, "name": "JugadorShard"},
        })))
        .mount(&server)
        .await;
    // Checking the session takes time: if the download ran at the same time, in that
    // interval it would request the client (with 0.5 s it did not get to request it in
    // debug).
    Mock::given(method("POST"))
        .and(path("/authserver/validate"))
        .respond_with(ResponseTemplate::new(403).set_delay(Duration::from_secs(4)))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/authserver/refresh"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cliente.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(CLIENTE))
        .mount(&server)
        .await;
    let env = Env::nuevo(&format!("{}/cliente.jar", server.uri()), false, false)
        .await
        .con_java(Path::new("java-de-prueba"))
        .await;
    env.core
        .update_settings(|s| s.yggdrasil_base_url = Some(server.uri()))
        .await
        .unwrap();
    env.core.add_shard_account("Steve", "clave").await.unwrap();

    let err = env
        .core
        .prepare_launch(&env.instancia, &LaunchOptions::default())
        .await
        .unwrap_err();

    assert_eq!(err.kind(), "auth_session_expired", "{err}");
    let pedidas = server.received_requests().await.unwrap();
    assert!(
        pedidas.iter().all(|r| r.url.path() != "/cliente.jar"),
        "bajó el cliente antes de comprobar la sesión"
    );
    assert!(
        !env.core
            .paths()
            .versions_dir()
            .join("falsa/falsa.jar")
            .exists()
    );
}

#[tokio::test]
async fn sin_sesion_shard_guardada_no_se_descarga_nada() {
    let server = servidor_mudo().await;
    let env = Env::nuevo(&format!("{}/cliente.jar", server.uri()), false, false)
        .await
        .con_java(Path::new("java-de-prueba"))
        .await;
    let mut cuentas = env.core.accounts().await.unwrap();
    cuentas.active = Some("shard-sin-sesion".into());
    cuentas.accounts.push(Account {
        id: "shard-sin-sesion".into(),
        name: "Steve".into(),
        kind: AccountKind::Shard,
        skin_url: None,
        added_at: 1,
        last_used: None,
        extra: Default::default(),
    });
    write(
        &env.core.paths().accounts_file(),
        &serde_json::to_vec(&cuentas).unwrap(),
    );

    let err = env
        .core
        .prepare_launch(&env.instancia, &LaunchOptions::default())
        .await
        .unwrap_err();

    assert_eq!(err.kind(), "auth_refresh_token_missing", "{err}");
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "no pidió nada a la red"
    );
}

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

proptest! {
    #![proptest_config(config(12))]

    /// Preparing the command as many times as needed, with any account, leaves
    /// `accounts.json` byte for byte the same, with no warnings and without writing the
    /// keyring.
    #[test]
    fn preparar_nunca_toca_las_cuentas(
        msa in prop::bool::ANY,
        nombre in "[A-Za-z0-9_]{3,16}",
        veces in 1usize..4,
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let env = Env::nuevo("http://sin-red.invalid/c.jar", true, true)
                .await
                .con_java(Path::new("java-de-prueba"))
                .await;
            let cuenta = if msa {
                env.con_cuenta_msa("Jugador", &sesion_canonica().await).await;
                UUID.to_owned()
            } else {
                env.core.add_offline_account(&nombre).await.unwrap().id
            };
            let antes = env.cuentas_en_disco();
            let mut eventos = env.core.subscribe();
            let sets = env.llavero.escrituras.load(Ordering::SeqCst);
            let opts = LaunchOptions { account: Some(cuenta), ..LaunchOptions::default() };

            for _ in 0..veces {
                env.core.prepare_launch(&env.instancia, &opts).await.unwrap();
            }

            prop_assert_eq!(env.cuentas_en_disco(), antes);
            prop_assert_eq!(cambios_de_cuentas(&mut eventos), 0);
            prop_assert_eq!(env.llavero.escrituras.load(Ordering::SeqCst), sets);
            Ok::<(), TestCaseError>(())
        })?;
    }
}
