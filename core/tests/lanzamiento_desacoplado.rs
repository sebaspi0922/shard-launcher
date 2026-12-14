//! `launch --detach` de punta a punta, sin red ni Java: la salida del juego
//! (stdout y stderr) llega a `logs/latest.log` y el token de la sesión no.
//!
//! Va con `harness = false` porque el relé del log relanza el ejecutable actual
//! (`current_exe`) con `LOG_RELAY_ARG`: aquí ese ejecutable es este mismo
//! binario, que en su `main` hace de relé, hace de juego falso (Java) o corre
//! la prueba según sus argumentos.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
/// Argumento de JVM que convierte este binario en el juego falso.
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
    if !args_piden_la_prueba(&args[1..]) {
        return;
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
}

const PRUEBA: &str = "la_salida_del_juego_llega_al_log_sin_el_token";

/// Sin el arnés de libtest este binario no entiende `--list` ni los filtros:
/// se encarga aquí. Devuelve si hay que correr la prueba (con `--list` solo
/// la nombra, y con un filtro que no la alcanza, o `--ignored`, no la corre).
fn args_piden_la_prueba(args: &[String]) -> bool {
    // Opciones de libtest que llevan su valor en el argumento siguiente.
    const CON_VALOR: [&str; 6] = [
        "--test-threads",
        "--format",
        "--color",
        "--logfile",
        "--shuffle-seed",
        "-Z",
    ];
    let (mut listar, mut exacto, mut ignoradas) = (false, false, false);
    let (mut filtros, mut saltar) = (Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--list" => listar = true,
            "--exact" => exacto = true,
            "--ignored" => ignoradas = true,
            "--skip" => saltar.extend(it.next()),
            a if CON_VALOR.contains(&a) => {
                it.next();
            }
            a if a.starts_with('-') => {}
            filtro => filtros.push(filtro),
        }
    }
    let coincide = |f: &&str| {
        if exacto {
            *f == PRUEBA
        } else {
            PRUEBA.contains(f)
        }
    };
    let elegida = !ignoradas
        && (filtros.is_empty() || filtros.iter().any(coincide))
        && !saltar.iter().any(|f| PRUEBA.contains(f.as_str()));
    if listar {
        if elegida {
            println!("{PRUEBA}: test");
        }
        return false;
    }
    elegida
}

/// Lo que haría el juego: cada argumento por stdout y por stderr, y el token
/// (lo que sigue a `--accessToken`, véase `minecraftArguments`) otra vez en
/// stdout sin salto final. Si hay más argumentos detrás, da igual.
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

/// Sesión de Microsoft ya en el keyring con un token de Minecraft dado: el
/// lanzamiento no necesita red.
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

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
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

    // Cuenta Microsoft con su sesión guardada.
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
    });
    write(
        &core.paths().accounts_file(),
        &serde_json::to_vec_pretty(&cuentas).unwrap(),
    );

    // Versión vanilla ya instalada, sin librerías ni assets que bajar.
    let cliente: &[u8] = b"jar del cliente";
    let sha1 = hex::encode(<sha1::Sha1 as sha1::Digest>::digest(cliente));
    let indice = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    let sha1_indice = hex::encode(<sha1::Sha1 as sha1::Digest>::digest(&indice));
    let url = "http://sin-red.invalid/x";
    write(
        &core.paths().assets_dir().join("indexes/falso.json"),
        &indice,
    );
    write(
        &core.paths().versions_dir().join("falso/falso.jar"),
        cliente,
    );
    write(
        &core.paths().versions_dir().join("falso/falso.json"),
        &serde_json::to_vec(&json!({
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
            },
        })
        .await
        .unwrap();
    let java = std::env::current_exe().unwrap();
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
    // El juego falso sale solo.
    loop {
        match tokio::time::timeout(Duration::from_secs(60), eventos.recv()).await {
            Ok(Ok(Event::GameExited { game_id, .. })) if game_id == info.game_id => break,
            Ok(Ok(_)) => {}
            otro => panic!("el juego no terminó: {otro:?}"),
        }
    }

    // El relé es otro proceso: se espera a que escriba la última línea (con el
    // token enmascarado, o sin enmascarar si el relé no lo conoce) y a nada más.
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
