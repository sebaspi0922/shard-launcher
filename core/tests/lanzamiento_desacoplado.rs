//! `launch --detach` end to end, with no network or Java: the game's output
//! (stdout and stderr) reaches `logs/latest.log` and the session token does not.
//!
//! It uses `harness = false` because the log relay relaunches the current executable
//! (`current_exe`) with `LOG_RELAY_ARG`: here that executable is this very
//! binary, which in its `main` acts as the relay, acts as the fake game (Java) or runs
//! the test depending on its arguments.

mod comun;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use comun::write;
use lcore::auth::{Account, AccountKind};
use lcore::events::Event;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::{LOG_RELAY_ARG, LaunchOptions, run_log_relay};
use lcore::secrets::{MemoryStore, SecretStore};
use lcore::{Core, Options};
use minecraft_auth::java::JavaAuthManager;
use minecraft_auth::msa::MsaToken;
use serde_json::json;

const UUID: &str = "11111111222233334444555555555555";
/// JVM argument that turns this binary into the fake game.
const JUEGO_FALSO: &str = "--shard-juego-falso";
const SIN_SALTO: &str = "sin-salto:";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some(LOG_RELAY_ARG) {
        let log = args.get(2).expect("falta el log");
        std::process::exit(i32::from(run_log_relay(Path::new(log)).is_err()));
    }
    if args.iter().any(|a| a == JUEGO_FALSO) {
        juego_falso(&args);
        return;
    }
    if comun::pruebas_pedidas(&args[1..], &[PRUEBA]).is_empty() {
        return;
    }
    if std::env::var_os(REPLACED).is_some() {
        std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert!(!exe.exists(), "the file was not replaced: {exe:?}");
    }
    for token in [
        "MC_TOKEN_1",
        "aab123aab12",
        "0123456789abcdef0123456789abcdef",
    ] {
        let ini = Instant::now();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(la_salida_del_juego_llega_al_log_sin_el_token(token));
        println!("test {PRUEBA} ({token}) ... ok ({:?})", ini.elapsed());
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os(REPLACED).is_none() {
        with_its_file_replaced();
    }
}

/// Set in the copy that [`with_its_file_replaced`] runs.
const REPLACED: &str = "SHARD_TEST_REPLACED";

/// The same test in a program whose file was replaced after it started, as `apt` does when it
/// updates the package with Shard open.
#[cfg(target_os = "linux")]
fn with_its_file_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let (exe, new) = (dir.path().join("shard"), dir.path().join("shard.dpkg-new"));
    let own = std::env::current_exe().unwrap();
    std::fs::copy(&own, &exe).unwrap();
    std::fs::copy(&own, &new).unwrap();
    let mut child = std::process::Command::new(&exe)
        .env(REPLACED, "1")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::fs::rename(&new, &exe).unwrap();
    // It waits for this before starting.
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success(), "with its file replaced");
}

const PRUEBA: &str = "la_salida_del_juego_llega_al_log_sin_el_token";

/// What the game would do: each argument to stdout and to stderr, and the token
/// (what follows `--accessToken`, see `minecraftArguments`) again on
/// stdout without a trailing newline. If there are more arguments after it, it does not matter.
fn juego_falso(args: &[String]) {
    use std::io::Write;
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    for a in &args[1..] {
        out.write_all(format!("out: {a}\n").as_bytes()).unwrap();
        err.write_all(format!("err: {a}\n").as_bytes()).unwrap();
    }
    let token = args
        .iter()
        .position(|a| a == "--accessToken")
        .and_then(|i| args.get(i + 1))
        .expect("el lanzamiento no pasó --accessToken <token>");
    write!(out, "{SIN_SALTO}{token}").unwrap();
    out.flush().unwrap();
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// Microsoft session already in the keyring with a given Minecraft token: the
/// launch needs no network.
async fn sesion_guardada(token: &str) -> String {
    let manager = JavaAuthManager::builder(reqwest::Client::new()).login_msa_token(MsaToken {
        expire_time_ms: now_ms() + 3_600_000,
        access_token: "MSA_ACCESS_DE_PRUEBA".into(),
        refresh_token: Some("MSA_REFRESH_DE_PRUEBA".into()),
    });
    let mut json = manager.to_json().await.unwrap();
    json["minecraft_token"] = json!({
        "expire_time_ms": now_ms() + 3_600_000,
        "token_type": "Bearer",
        "access_token": token,
    });
    json["minecraft_profile"] = json!({
        "id": uuid::Uuid::parse_str(UUID).unwrap(),
        "name": "Jugador",
    });
    json.to_string()
}

async fn la_salida_del_juego_llega_al_log_sin_el_token(token: &str) {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemoryStore::default());
    secrets
        .set("shard.sisu", UUID, &sesion_guardada(token).await)
        .unwrap();
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        offline: true,
        secrets: Some(secrets),
        ..Options::default()
    })
    .await
    .unwrap();

    // Microsoft account with its stored session.
    let mut cuentas = core.accounts().await.unwrap();
    cuentas.schema = 1;
    cuentas.active = Some(UUID.into());
    cuentas.accounts.push(Account {
        id: UUID.into(),
        name: "Jugador".into(),
        kind: AccountKind::Msa,
        skin_url: None,
        added_at: 1,
        last_used: None,
        extra: Default::default(),
    });
    write(
        core.paths().accounts_file(),
        serde_json::to_vec_pretty(&cuentas).unwrap(),
    );

    // Vanilla version already installed, with no libraries or assets to download.
    let cliente: &[u8] = b"jar del cliente";
    let sha1 = hex::encode(<sha1::Sha1 as sha1::Digest>::digest(cliente));
    let indice = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    let sha1_indice = hex::encode(<sha1::Sha1 as sha1::Digest>::digest(&indice));
    let url = "http://sin-red.invalid/x";
    write(
        core.paths().assets_dir().join("indexes/falso.json"),
        &indice,
    );
    write(core.paths().versions_dir().join("falso/falso.jar"), cliente);
    write(
        core.paths().versions_dir().join("falso/falso.json"),
        serde_json::to_vec(&json!({
            "id": "falso",
            "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name} --accessToken ${auth_access_token}",
            "downloads": { "client": { "url": url, "sha1": sha1, "size": cliente.len() } },
            "assetIndex": { "id": "falso", "url": url, "sha1": sha1_indice, "size": indice.len() },
            "libraries": []
        }))
        .unwrap(),
    );

    let instancia = core
        .create_instance(NewInstance {
            name: "Falsa".into(),
            game: GameVersion {
                mc: "falso".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let java = std::path::PathBuf::from(std::env::args_os().next().unwrap());
    core.update_instance(&instancia.id, |i| {
        i.java.path = Some(java);
        i.java.jvm_args = Some(vec![JUEGO_FALSO.into()]);
    })
    .await
    .unwrap();

    let mut eventos = core.subscribe();
    let info = core
        .launch(
            &instancia.id,
            LaunchOptions {
                detached: true,
                ..LaunchOptions::default()
            },
        )
        .await
        .unwrap();
    // The fake game exits on its own.
    loop {
        match tokio::time::timeout(Duration::from_secs(60), eventos.recv()).await {
            Ok(Ok(Event::GameExited { game_id, .. })) if game_id == info.game_id => break,
            Ok(Ok(_)) => {}
            otro => panic!("el juego no terminó: {otro:?}"),
        }
    }

    // The relay is another process: wait for it to write the last line (with the
    // token masked, or unmasked if the relay does not know it) and for nothing else.
    let log = core
        .instance_dir(&instancia.id)
        .unwrap()
        .join("logs/latest.log");
    let esperado = format!("{SIN_SALTO}***");
    let sin_enmascarar = format!("{SIN_SALTO}{token}");
    let limite = Instant::now() + Duration::from_secs(60);
    let texto = loop {
        let bytes = std::fs::read(&log).unwrap_or_default();
        let texto = String::from_utf8_lossy(&bytes).into_owned();
        if texto.ends_with(&esperado) || texto.ends_with(&sin_enmascarar) || Instant::now() > limite
        {
            break texto;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    assert!(
        !texto.contains(token),
        "el token está en latest.log:\n{texto}"
    );
    for stream in ["out", "err"] {
        let linea = format!("{stream}: ***");
        assert!(
            texto.lines().any(|l| l == linea),
            "falta la salida de {stream}, con el token enmascarado:\n{texto}"
        );
    }
    assert!(
        texto.ends_with(&esperado),
        "falta la última línea:\n{texto}"
    );
}
