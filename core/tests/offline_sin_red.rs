//! Invariant: with `Options.offline` the core opens no connection.
//!
//! All HTTP(S) traffic of the process is sent through environment variables to a local
//! "proxy" that only counts the connections that reach it (and closes them).
//! This also shows what goes out through clients of other crates (SISU). A single
//! test, because it changes the process environment before opening any `Core`.

use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lcore::auth::mc::SkinVariant;
use lcore::auth::{Account, AccountKind};
use lcore::content::{ContentQuery, Source};
use lcore::download::Verify;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use lcore::net::RetryPolicy;
use lcore::secrets::{MemoryStore, SecretStore};
use lcore::update::Package;
use lcore::{Core, Options};
use minecraft_auth::java::JavaAuthManager;
use minecraft_auth::msa::MsaToken;
use serde_json::json;

const UUID: &str = "11111111222233334444555555555555";

/// Listens on a local port and counts the connections.
fn contador() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let cuenta = Arc::new(AtomicUsize::new(0));
    let c = cuenta.clone();
    std::thread::spawn(move || {
        for conexion in listener.incoming().flatten() {
            c.fetch_add(1, Ordering::SeqCst);
            drop(conexion);
        }
    });
    (url, cuenta)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// Stored SISU session. `msa` and `mc` are the offsets (ms, relative to
/// now) of each token's expiry; `mc = None` = no Minecraft token.
async fn sesion_sisu(msa: i64, mc: Option<i64>, perfil: bool) -> String {
    let manager = JavaAuthManager::builder(reqwest::Client::new()).login_msa_token(MsaToken {
        expire_time_ms: now_ms() + msa,
        access_token: "MSA_ACCESS".into(),
        refresh_token: Some("MSA_REFRESH".into()),
    });
    let mut json = manager.to_json().await.unwrap();
    if let Some(mc) = mc {
        json["minecraft_token"] = json!({
            "expire_time_ms": now_ms() + mc,
            "token_type": "Bearer",
            "access_token": "MC_TOKEN",
        });
    }
    if perfil {
        json["minecraft_profile"] = json!({
            "id": uuid::Uuid::parse_str(UUID).unwrap(),
            "name": "Jugador",
        });
    }
    json.to_string()
}

async fn abrir(dir: &std::path::Path, offline: bool, secrets: Arc<MemoryStore>) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        offline,
        secrets: Some(secrets),
        retry: Some(RetryPolicy {
            max_attempts: 2,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(2),
        }),
        ..Options::default()
    })
    .await
    .unwrap()
}

async fn cuenta_msa(core: &Core) {
    let file = json!({
        "schema": 1,
        "active": UUID,
        "accounts": [Account {
            id: UUID.into(),
            name: "Jugador".into(),
            kind: AccountKind::Msa,
            skin_url: None,
            added_at: 1,
            last_used: None,
            extra: Default::default(),
        }],
    });
    tokio::fs::write(core.paths().accounts_file(), file.to_string())
        .await
        .unwrap();
}

/// The account operations against a session with this expiry.
async fn operaciones_de_cuenta(
    core: &Core,
    skin: &std::path::Path,
) -> Vec<(&'static str, lcore::Result<()>)> {
    vec![
        ("session", core.session(None).await.map(drop)),
        (
            "refresh_account",
            core.refresh_account(UUID).await.map(drop),
        ),
        ("profile", core.profile(None).await.map(drop)),
        (
            "set_skin_url",
            core.set_skin_url(None, "https://example.invalid/s.png", SkinVariant::Classic)
                .await
                .map(drop),
        ),
        (
            "upload_skin",
            core.upload_skin(None, skin, SkinVariant::Slim)
                .await
                .map(drop),
        ),
        ("reset_skin", core.reset_skin(None).await.map(drop)),
        ("show_cape", core.show_cape(None, "cape").await.map(drop)),
        ("hide_cape", core.hide_cape(None).await.map(drop)),
        ("begin_msa_login", core.begin_msa_login().await.map(drop)),
    ]
}

async fn escenario(proxy_hits: &Arc<AtomicUsize>) {
    // All failures are collected to see them at once.
    let mut fallos: Vec<String> = Vec::new();
    let dir = tempfile::tempdir().unwrap();
    let skin = dir.path().join("skin.png");
    std::fs::write(&skin, b"\x89PNG\r\n\x1a\n").unwrap();
    let hits = || proxy_hits.load(Ordering::SeqCst);

    // Control: without --offline the expired session does go to the network; otherwise the
    // counter proves nothing.
    {
        let secrets = Arc::new(MemoryStore::default());
        let core = abrir(&dir.path().join("control"), false, secrets.clone()).await;
        cuenta_msa(&core).await;
        secrets
            .set(
                "shard.sisu",
                UUID,
                &sesion_sisu(-60_000, Some(-60_000), true).await,
            )
            .unwrap();
        let antes = hits();
        let _ = core.session(None).await;
        assert!(hits() > antes, "el contador no ve la red del modo online");
    }

    // Microsoft accounts with all expiry combinations.
    let hora = 3_600_000;
    for msa in [-hora, hora] {
        for mc in [None, Some(-hora), Some(hora)] {
            for perfil in [false, true] {
                let caso = format!("msa={msa} mc={mc:?} perfil={perfil}");
                let secrets = Arc::new(MemoryStore::default());
                let datos = dir.path().join(format!("{msa}-{mc:?}-{perfil}"));
                let core = abrir(&datos, true, secrets.clone()).await;
                cuenta_msa(&core).await;
                secrets
                    .set("shard.sisu", UUID, &sesion_sisu(msa, mc, perfil).await)
                    .unwrap();

                let antes = hits();
                for (nombre, r) in operaciones_de_cuenta(&core, &skin).await {
                    if let Err(e) = &r
                        && e.kind() != "offline"
                    {
                        fallos.push(format!("{nombre} ({caso}): {e:?}"));
                    }
                    // Without enough cache there is no session; with it there is.
                    let usable = mc == Some(hora) && perfil;
                    if nombre == "session" && r.is_ok() != usable {
                        fallos.push(format!("{nombre} ({caso}): {r:?}"));
                    } else if nombre != "session" && r.is_ok() {
                        fallos.push(format!("{nombre} ({caso}) debería fallar"));
                    }
                }
                if hits() != antes {
                    fallos.push(format!("{} conexiones ({caso})", hits() - antes));
                }
            }
        }
    }

    // Everything else that uses the network: without cache, everything fails with Offline.
    let secrets = Arc::new(MemoryStore::default());
    let core = abrir(&dir.path().join("resto"), true, secrets.clone()).await;
    cuenta_msa(&core).await;
    secrets
        .set(
            "shard.sisu",
            UUID,
            &sesion_sisu(-hora, Some(-hora), true).await,
        )
        .unwrap();
    let inst = core
        .create_instance(NewInstance {
            name: "Prueba".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let consulta = ContentQuery {
        text: "sodium".into(),
        limit: 5,
        ..ContentQuery::default()
    };
    let antes = hits();
    let resultados: Vec<(&str, lcore::Result<()>)> = vec![
        ("version_manifest", core.version_manifest().await.map(drop)),
        (
            "install_version",
            core.install_version("1.21.1", Verify::Size).await.map(drop),
        ),
        (
            "loader_versions fabric",
            core.loader_versions(LoaderKind::Fabric, "1.21.1")
                .await
                .map(drop),
        ),
        (
            "loader_versions quilt",
            core.loader_versions(LoaderKind::Quilt, "1.21.1")
                .await
                .map(drop),
        ),
        (
            "loader_versions forge",
            core.loader_versions(LoaderKind::Forge, "1.21.1")
                .await
                .map(drop),
        ),
        (
            "loader_versions neoforge",
            core.loader_versions(LoaderKind::NeoForge, "1.21.1")
                .await
                .map(drop),
        ),
        (
            "prepare_loader",
            core.prepare_loader(&GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: Some("0.16.0".into()),
                extra: Default::default(),
            })
            .await
            .map(drop),
        ),
        ("install_java", core.install_java(21).await.map(drop)),
        (
            "check_update",
            core.check_update("0.0.1", &Package::detect())
                .await
                .map(drop),
        ),
        (
            "install_horizon_build",
            core.install_horizon_build("latest", false).await.map(drop),
        ),
        (
            "search_content",
            core.search_content(&consulta).await.map(drop),
        ),
        (
            "content_versions",
            core.content_versions(Source::Modrinth, "sodium", Some("1.21.1"), None)
                .await
                .map(drop),
        ),
        (
            "install_content",
            core.install_content(&inst.id, Source::Modrinth, "sodium", None, None)
                .await
                .map(drop),
        ),
        (
            "install_modpack",
            core.install_modpack("https://example.invalid/pack.mrpack", None)
                .await
                .map(drop),
        ),
        (
            "prepare_launch",
            core.prepare_launch(&inst.id, &LaunchOptions::default())
                .await
                .map(drop),
        ),
    ];
    // Without installed content there is nothing to query: Ok is fine.
    let _ = core.check_content_updates(&inst.id).await;
    for (nombre, r) in resultados {
        match r {
            Ok(()) => fallos.push(format!("{nombre} debería fallar sin red")),
            Err(e) if e.kind() != "offline" => fallos.push(format!("{nombre}: {e:?}")),
            Err(_) => {}
        }
    }
    if hits() != antes {
        fallos.push(format!(
            "{} conexiones en las demás operaciones",
            hits() - antes
        ));
    }
    assert!(fallos.is_empty(), "con --offline:\n{}", fallos.join("\n"));
}

#[test]
fn offline_no_abre_conexiones() {
    let (proxy, hits) = contador();
    // SAFETY: it is the only test in the binary; no other thread touches the environment.
    unsafe {
        for var in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            std::env::set_var(var, &proxy);
        }
        for var in ["NO_PROXY", "no_proxy"] {
            std::env::remove_var(var);
        }
    }
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(escenario(&hits));
}
