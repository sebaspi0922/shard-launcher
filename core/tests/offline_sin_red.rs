//! Invariante: con `Options.offline` el núcleo no abre ninguna conexión.
//!
//! Todo el tráfico HTTP(S) del proceso se manda por variables de entorno a un
//! «proxy» local que solo cuenta las conexiones que le llegan (y las cierra).
//! Así se ve también lo que sale por clientes de otros crates (SISU). Un solo
//! test, porque cambia el entorno del proceso antes de abrir ningún `Core`.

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

/// Escucha en un puerto local y cuenta las conexiones.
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

/// Sesión SISU guardada. `msa` y `mc` son los desplazamientos (ms, respecto a
/// ahora) de la caducidad de cada token; `mc = None` = sin token de Minecraft.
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
        }],
    });
    tokio::fs::write(core.paths().accounts_file(), file.to_string())
        .await
        .unwrap();
}

/// Las operaciones de cuenta contra una sesión con esta caducidad.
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
    // Se juntan todos los fallos para verlos de una vez.
    let mut fallos: Vec<String> = Vec::new();
    let dir = tempfile::tempdir().unwrap();
    let skin = dir.path().join("skin.png");
    // Firma y cabecera IHDR de 64x64: pasa la validación y llega al modo offline.
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend(64u32.to_be_bytes());
    png.extend(64u32.to_be_bytes());
    std::fs::write(&skin, png).unwrap();
    let hits = || proxy_hits.load(Ordering::SeqCst);

    // Control: sin --offline la sesión caducada sí sale a la red; si no, el
    // contador no demuestra nada.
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

    // Cuentas Microsoft con todas las combinaciones de caducidad.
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
                    // Sin caché suficiente no hay sesión; con ella sí.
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

    // Lo demás que hace red: sin caché, todo falla con Offline.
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
    // Sin contenido instalado no hay nada que consultar: vale con Ok.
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
    // SAFETY: es el único test del binario; ningún otro hilo toca el entorno.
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
