//! Lo que no necesita procesos: `server.json`, ids, el EULA y los errores de un
//! servidor apagado o que no existe. El supervisor y la parada ordenada se prueban con
//! procesos de verdad en `tests/servidor_propio.rs`.

use std::time::Duration;

use super::process::{is_ready_line, parse_list};
use super::*;
use crate::testutil::{core, instance};

fn nuevo(name: &str, kind: ServerKind) -> NewHostedServer {
    NewHostedServer {
        name: name.into(),
        instance_id: None,
        kind,
        mc: "1.21.4".into(),
        loader_version: None,
    }
}

fn lanzamiento() -> ServerLaunch {
    ServerLaunch {
        program: "no-deberia-ejecutarse".into(),
        args: Vec::new(),
    }
}

#[tokio::test]
async fn crear_da_ids_distintos_y_deja_el_eula_sin_aceptar() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let id_instancia = instance(&core, "Mi mundo").await;
    let mut primero = nuevo("Con Amigos", ServerKind::Vanilla);
    primero.instance_id = Some(id_instancia.clone());
    let a = core.create_hosted_server(primero).await.unwrap();
    let b = core
        .create_hosted_server(nuevo("Con amigos", ServerKind::Fabric))
        .await
        .unwrap();
    assert_eq!(a.id, "con-amigos");
    assert_eq!(b.id, "con-amigos-2");
    assert_eq!(a.instance_id.as_deref(), Some(id_instancia.as_str()));
    assert_eq!((a.port, a.memory_mb, a.allowlist_only), (25565, 2048, true));
    assert!(!a.publish && a.tunnel.is_none() && a.eula.is_none());

    let carpeta = core.hosted_server_dir(&a.id).unwrap();
    assert!(carpeta.join("server").is_dir());
    // El EULA no se acepta solo ni se deja escrito de antemano.
    assert!(!carpeta.join("server/eula.txt").exists());
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(carpeta.join("server.json")).unwrap()).unwrap();
    assert_eq!(json["kind"], "vanilla");
    assert_eq!(json["eula"], serde_json::Value::Null);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let modo = std::fs::metadata(&carpeta).unwrap().permissions().mode();
        assert_eq!(modo & 0o777, 0o700, "{modo:o}");
    }

    let ids: Vec<_> = core
        .hosted_servers()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["con-amigos", "con-amigos-2"]);
}

#[tokio::test]
async fn bedrock_usa_su_puerto_y_acepta_tambien_la_privacidad() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let s = core
        .create_hosted_server(nuevo("Bedrock", ServerKind::Bedrock))
        .await
        .unwrap();
    assert_eq!(s.port, 19132);
    let s = core
        .accept_server_eula(&s.id, ConsentVia::Ui)
        .await
        .unwrap();
    let eula = s.eula.unwrap();
    assert_eq!(eula.via, ConsentVia::Ui);
    assert_eq!(eula.url, MINECRAFT_EULA_URL);
    assert_eq!(eula.privacy_url.as_deref(), Some(MICROSOFT_PRIVACY_URL));
}

#[tokio::test]
async fn aceptar_el_eula_anota_quien_cuando_y_que_y_conserva_lo_demas() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let s = core
        .create_hosted_server(nuevo("Survival", ServerKind::Vanilla))
        .await
        .unwrap();
    // Un campo de una versión más nueva de Shard no se pierde al reescribir.
    let ruta = core.hosted_server_dir(&s.id).unwrap().join("server.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&ruta).unwrap()).unwrap();
    json["campo_futuro"] = serde_json::json!({ "x": 1 });
    std::fs::write(&ruta, serde_json::to_vec(&json).unwrap()).unwrap();

    let antes = crate::fsutil::now_secs();
    core.accept_server_eula(&s.id, ConsentVia::Cli)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&ruta).unwrap()).unwrap();
    assert_eq!(json["eula"]["via"], "cli");
    assert_eq!(json["eula"]["url"], MINECRAFT_EULA_URL);
    assert!(json["eula"].get("privacy_url").is_none(), "{json}");
    assert!(json["eula"]["accepted_at"].as_i64().unwrap() >= antes);
    assert_eq!(json["campo_futuro"]["x"], 1);
    // Aceptar no escribe `eula.txt`: eso pasa al arrancar.
    assert!(!ruta.with_file_name("server").join("eula.txt").exists());
}

#[tokio::test]
async fn sin_el_eula_no_arranca_ni_toca_nada() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let s = core
        .create_hosted_server(nuevo("Survival", ServerKind::Vanilla))
        .await
        .unwrap();
    let e = core
        .start_hosted_server(&s.id, lanzamiento())
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "consent_required");
    assert!(
        e.to_string().contains("accept the Minecraft EULA in Shard"),
        "{e}"
    );
    let carpeta = core.hosted_server_dir(&s.id).unwrap();
    for archivo in ["server/eula.txt", ".run.json", ".run.lock"] {
        assert!(!carpeta.join(archivo).exists(), "{archivo}");
    }
}

#[tokio::test]
async fn validacion_al_crear() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let e = core
        .create_hosted_server(nuevo("  ", ServerKind::Vanilla))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input");
    let mut sin_version = nuevo("x", ServerKind::Vanilla);
    sin_version.mc = " ".into();
    let e = core.create_hosted_server(sin_version).await.unwrap_err();
    assert_eq!(e.kind(), "invalid_input");
    let mut sin_instancia = nuevo("x", ServerKind::Vanilla);
    sin_instancia.instance_id = Some("no-existe".into());
    let e = core.create_hosted_server(sin_instancia).await.unwrap_err();
    assert_eq!(e.kind(), "instance_not_found");
    // Nada a medias.
    assert!(core.hosted_servers().await.unwrap().is_empty());
    // Un nombre muy largo no da un id que no quepa en la ruta del socket.
    let largo = core
        .create_hosted_server(nuevo(&"servidor ".repeat(20), ServerKind::Vanilla))
        .await
        .unwrap();
    assert!(
        largo.id.len() <= 32 && !largo.id.ends_with('-'),
        "{}",
        largo.id
    );
}

#[tokio::test]
async fn lo_que_no_existe_y_lo_apagado() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    for id in ["no-existe", "../instances", ""] {
        let e = core.hosted_server(id).await.unwrap_err();
        assert_eq!(e.kind(), "server_not_found", "{id}");
        let e = core.hosted_server_status(id).await.unwrap_err();
        assert_eq!(e.kind(), "server_not_found", "{id}");
        let e = core
            .accept_server_eula(id, ConsentVia::Ui)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "server_not_found", "{id}");
        let e = core
            .start_hosted_server(id, lanzamiento())
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "server_not_found", "{id}");
    }

    let s = core
        .create_hosted_server(nuevo("Apagado", ServerKind::Vanilla))
        .await
        .unwrap();
    let estado = core.hosted_server_status(&s.id).await.unwrap();
    assert_eq!(estado.state, HostState::Stopped);
    assert_eq!(estado.pid, None);
    let e = core
        .stop_hosted_server(&s.id, Duration::from_secs(1))
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "server_not_running");
    let e = core.hosted_server_players(&s.id).await.unwrap_err();
    assert_eq!(e.kind(), "server_not_running");
}

#[test]
fn reconoce_cuando_esta_listo() {
    assert!(is_ready_line(
        "[12:00:01] [Server thread/INFO]: Done (3.214s)! For help, type \"help\""
    ));
    assert!(is_ready_line(
        "[2026-12-19 12:00:01:123 INFO] Server started."
    ));
    assert!(!is_ready_line(
        "[12:00:00] [Server thread/INFO]: Starting minecraft server"
    ));
}

#[test]
fn lee_la_respuesta_de_list() {
    let p = parse_list(
        "[12:00:05] [Server thread/INFO]: There are 2 of a max of 20 players online: Ana, Beto",
    )
    .unwrap();
    assert_eq!((p.online, p.max), (2, 20));
    assert_eq!(p.names, ["Ana", "Beto"]);
    let vacio =
        parse_list("[12:00:05] [Server thread/INFO]: There are 0 of a max of 20 players online: ")
            .unwrap();
    assert_eq!((vacio.online, vacio.max), (0, 20));
    assert!(vacio.names.is_empty());
    // Formato antiguo de Java y el de Bedrock.
    let viejo = parse_list("There are 1/10 players online:").unwrap();
    assert_eq!((viejo.online, viejo.max), (1, 10));
    // Lo que escribe un jugador en el chat no es la respuesta del servidor.
    assert_eq!(
        parse_list(
            "[12:00:05] [Server thread/INFO]: <Beto> There are 9 of a max of 9 players online: X"
        ),
        None
    );
    assert_eq!(
        parse_list("[12:00:05] [Server thread/INFO]: Unknown command"),
        None
    );
}
