//! What needs no processes: `server.json`, ids, the EULA and the errors of a server that is off
//! or does not exist. The supervisor and the orderly stop are tested with real processes in
//! `tests/servidor_propio.rs`.

use std::time::Duration;

use super::control::Reply;
use super::process::{Console, is_ready_line, parse_allow, parse_list, valid_player_name};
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
    // The EULA is not accepted on its own nor left written in advance.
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
    // A field from a newer version of Shard is not lost when rewriting.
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
    // Accepting does not write `eula.txt`: that happens on start.
    assert!(!ruta.with_file_name("server").join("eula.txt").exists());
}

/// Two processes that change different fields of the same server at once (the app and the CLI):
/// both changes stay.
#[tokio::test]
async fn two_processes_changing_one_server_keep_both_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (app, cli) = (core(dir.path()).await, core(dir.path()).await);
    let s = app
        .create_hosted_server(nuevo("Survival", ServerKind::Vanilla))
        .await
        .unwrap();
    for n in 1..=10 {
        let (a, b) = tokio::join!(
            app.update_hosted_server(&s.id, |s| s.port = n),
            cli.update_hosted_server(&s.id, |s| s.memory_mb = u32::from(n)),
        );
        a.unwrap();
        b.unwrap();
        let s = app.hosted_server(&s.id).await.unwrap();
        assert_eq!((s.port, s.memory_mb), (n, u32::from(n)), "round {n}");
    }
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
    // Nothing half done.
    assert!(core.hosted_servers().await.unwrap().is_empty());
    // A very long name does not give an id that does not fit in the socket path.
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
    // Paper and Forge put the message after their own prefixes.
    assert!(is_ready_line(
        "[12:00:01 INFO]: Done (2.1s)! For help, type \"help\""
    ));
    assert!(is_ready_line(
        "[12:00:01] [Server thread/INFO] [minecraft/DedicatedServer]: Done (9.0s)! For help, type \"help\""
    ));
    assert!(is_ready_line("Done (1.0s)! For help, type \"help\""));
    assert!(is_ready_line("[INFO] Server started."));
}

/// A player who types the ready line in the chat does not make the server ready.
#[test]
fn the_ready_line_typed_in_the_chat_does_not_count() {
    for chat in [
        "[12:00:01] [Server thread/INFO]: <Beto> Done (0.1s)! For help, type \"help\"",
        "[12:00:01] [Server thread/INFO]: <Beto> ]: Done (0.1s)! For help, type \"help\"",
        "[12:00:01] [Server thread/INFO]: [Not Secure] <Beto> Done (0.1s)! For help, type \"help\"",
        "[12:00:01] [Server thread/INFO]: <Beto> Server started.",
        "[12:00:01] [Server thread/INFO]: <Beto> [INFO] Server started.",
    ] {
        assert!(!is_ready_line(chat), "{chat}");
    }
}

/// Ids with a `-2`, `-3`… suffix stay within the same length as the first one.
#[tokio::test]
async fn a_suffixed_id_is_not_longer_than_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let name = "a".repeat(40);
    let mut ids = Vec::new();
    for _ in 0..3 {
        let s = core
            .create_hosted_server(nuevo(&name, ServerKind::Vanilla))
            .await
            .unwrap();
        ids.push(s.id);
    }
    assert_eq!(ids[0].len(), 32, "{ids:?}");
    assert!(ids.iter().all(|id| id.len() <= 32), "{ids:?}");
    assert_eq!(ids[1], format!("{}-2", "a".repeat(30)));
    assert_eq!(ids[2], format!("{}-3", "a".repeat(30)));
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
    // Old Java format and the Bedrock one.
    let viejo = parse_list("There are 1/10 players online:").unwrap();
    assert_eq!((viejo.online, viejo.max), (1, 10));
    // What a player types in the chat is not the server's response.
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

/// The game's text from 1.13 to 1.15.2 has one `of` less than since 1.16.
#[test]
fn reads_the_answer_to_list_from_1_13_to_1_15() {
    let p = parse_list(
        "[12:00:05] [Server thread/INFO]: There are 2 of a max 20 players online: Ana, Beto",
    )
    .unwrap();
    assert_eq!((p.online, p.max), (2, 20));
    assert_eq!(p.names, ["Ana", "Beto"]);
}

/// The console log of a server left on for days stops growing at its size limit: the
/// current file moves to `.1` and a new one starts.
#[tokio::test]
async fn the_console_log_has_a_size_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut console = Console::open(dir.path(), 100).await;
    for i in 0..50 {
        console
            .write(&format!("line {i:03} of the server output"))
            .await;
    }
    console.flush().await;
    let current = std::fs::read_to_string(dir.path().join("logs/shard-console.log")).unwrap();
    let previous = std::fs::read_to_string(dir.path().join("logs/shard-console.1.log")).unwrap();
    assert!(current.len() <= 100, "{}", current.len());
    assert!(previous.len() <= 100, "{}", previous.len());
    assert!(
        current.ends_with("line 049 of the server output\n"),
        "{current}"
    );
    // Whole lines only, and the newest of the old ones right before.
    assert!(
        previous.lines().all(|l| l.starts_with("line ")),
        "{previous}"
    );
    let last_previous: u32 = previous.lines().last().unwrap()[5..8].parse().unwrap();
    let first_current: u32 = current.lines().next().unwrap()[5..8].parse().unwrap();
    assert_eq!(last_previous + 1, first_current);
}

/// The server writes `server.properties` in UTF-8 or, the older ones, in Latin-1.
#[tokio::test]
async fn the_name_of_the_world_is_read_in_utf_8_and_in_latin_1() {
    let dir = tempfile::tempdir().unwrap();
    for text in ["level-name=Niños\n".as_bytes(), b"level-name=Ni\xf1os\n"] {
        std::fs::write(dir.path().join("server.properties"), text).unwrap();
        assert_eq!(super::world::level_name(dir.path()).await.unwrap(), "Niños");
    }
}

#[tokio::test]
async fn a_world_of_the_instance_is_copied_once_and_without_its_lock() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let id_instancia = instance(&core, "Mi mundo").await;
    let saves = core.instance_game_dir(&id_instancia).unwrap().join("saves");
    let casa = saves.join("Mi casa");
    std::fs::create_dir_all(casa.join("region")).unwrap();
    std::fs::write(casa.join("level.dat"), b"nivel").unwrap();
    std::fs::write(casa.join("region/r.0.0.mca"), b"region").unwrap();
    std::fs::write(casa.join("session.lock"), b"lock").unwrap();
    let mut nuevo_servidor = nuevo("Con amigos", ServerKind::Vanilla);
    nuevo_servidor.instance_id = Some(id_instancia.clone());
    let s = core.create_hosted_server(nuevo_servidor).await.unwrap();
    let work = core.hosted_server_dir(&s.id).unwrap().join("server");
    // The server names its world in server.properties.
    std::fs::write(work.join("server.properties"), "level-name=casa\n").unwrap();

    let e = core
        .copy_world_to_server(&s.id, "No existe")
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");
    core.copy_world_to_server(&s.id, "Mi casa").await.unwrap();
    assert_eq!(
        std::fs::read(work.join("casa/level.dat")).unwrap(),
        b"nivel"
    );
    assert_eq!(
        std::fs::read(work.join("casa/region/r.0.0.mca")).unwrap(),
        b"region"
    );
    assert!(!work.join("casa/session.lock").exists());
    assert!(!work.join(".world-copy").exists());

    // A second copy would replace the server's world: refused, nothing changes.
    std::fs::write(casa.join("level.dat"), b"otro").unwrap();
    let e = core
        .copy_world_to_server(&s.id, "Mi casa")
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");
    assert_eq!(
        std::fs::read(work.join("casa/level.dat")).unwrap(),
        b"nivel"
    );

    let sin_instancia = core
        .create_hosted_server(nuevo("Suelto", ServerKind::Vanilla))
        .await
        .unwrap();
    let e = core
        .copy_world_to_server(&sin_instancia.id, "Mi casa")
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");
}

/// If the game opens while its world is being copied, the server does not get it: it could be half
/// saved. Not even if the game has already ended.
#[tokio::test]
async fn a_world_is_not_copied_if_the_game_opens_meanwhile() {
    for still_open in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = instance(&core, "Mi mundo").await;
        let world = core.instance_game_dir(&id).unwrap().join("saves/Casa");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), b"nivel").unwrap();
        let mut new = nuevo("Con amigos", ServerKind::Vanilla);
        new.instance_id = Some(id.clone());
        let server = core.create_hosted_server(new).await.unwrap().id;
        let work = core.hosted_server_dir(&server).unwrap().join(WORK_DIR);
        let (copied, go_on) = crate::sessions::tests::pause_at(&work);
        let copying = tokio::spawn({
            let core = core.clone();
            async move { core.copy_world_to_server(&server, "Casa").await }
        });
        copied.await.unwrap();
        let record = crate::sessions::LaunchRecord {
            started_at: crate::fsutil::now_secs(),
            pid: None,
            running: still_open,
            ended_at: None,
            stop_requested: false,
            game: None,
            ending: None,
        };
        core.write_launch_record(&id, &record).await.unwrap();
        go_on.send(()).unwrap();
        let copy = copying.await.unwrap();
        assert!(
            matches!(copy, Err(crate::Error::InstanceRunning(_))),
            "still_open={still_open}: {copy:?}"
        );
        // Neither the world nor half of it.
        assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);
    }
}

/// Nor if the game that opens is of another instance with the same worlds, or only that one, by a
/// link. The worlds that are not shared are copied.
#[cfg(unix)]
#[tokio::test]
async fn a_world_is_not_copied_while_another_instance_plays_it() {
    for (before, linked) in [(true, ""), (false, ""), (true, "Casa"), (false, "Casa")] {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = instance(&core, "Mi mundo").await;
        let other = instance(&core, "Otra").await;
        let saves = core.instance_game_dir(&id).unwrap().join("saves");
        std::fs::create_dir_all(saves.join("Casa")).unwrap();
        std::fs::write(saves.join("Casa/level.dat"), b"nivel").unwrap();
        let link = core.instance_game_dir(&other).unwrap().join("saves");
        let link: std::path::PathBuf = link.join(linked).components().collect();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(saves.join(linked), &link).unwrap();
        std::fs::create_dir_all(saves.join("Sola")).unwrap();
        std::fs::write(saves.join("Sola/level.dat"), b"nivel").unwrap();
        let mut new = nuevo("Con amigos", ServerKind::Vanilla);
        new.instance_id = Some(id.clone());
        let server = core.create_hosted_server(new).await.unwrap().id;
        let work = core.hosted_server_dir(&server).unwrap().join(WORK_DIR);
        // Open from before the copy, or opened and closed during it.
        let record = crate::sessions::LaunchRecord {
            started_at: crate::fsutil::now_secs(),
            pid: None,
            running: false,
            ended_at: None,
            stop_requested: false,
            game: None,
            ending: None,
        };
        let copy = if before {
            let game = crate::launch::GameInfo {
                game_id: 1,
                instance_id: other.clone(),
                pid: None,
                started_at: 0,
            };
            core.inner.games.lock().await.insert(1, game);
            core.copy_world_to_server(&server, "Casa").await
        } else {
            let (copied, go_on) = crate::sessions::tests::pause_at(&work);
            let copying = tokio::spawn({
                let (core, server) = (core.clone(), server.clone());
                async move { core.copy_world_to_server(&server, "Casa").await }
            });
            copied.await.unwrap();
            core.write_launch_record(&other, &record).await.unwrap();
            go_on.send(()).unwrap();
            copying.await.unwrap()
        };
        assert!(
            matches!(&copy, Err(crate::Error::InstanceRunning(i)) if *i == other),
            "before={before} {linked:?}: {copy:?}"
        );
        assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);
        if !linked.is_empty() {
            core.copy_world_to_server(&server, "Sola").await.unwrap();
        }
    }
}

/// A world is not copied in the middle of a restore of its instance.
#[tokio::test]
async fn copying_a_world_waits_for_a_restore_in_progress() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let id = instance(&core, "Mi mundo").await;
    let world = core.instance_game_dir(&id).unwrap().join("saves/Casa");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), b"before").unwrap();
    let mut new = nuevo("Con amigos", ServerKind::Vanilla);
    new.instance_id = Some(id.clone());
    let server = core.create_hosted_server(new).await.unwrap().id;
    let work = core.hosted_server_dir(&server).unwrap().join(WORK_DIR);
    // The turn that a restore keeps from its start to its end.
    let restoring = crate::file_lock::take_turn(dir.path(), &format!("backup-{id}"), None)
        .await
        .unwrap();
    let copying = tokio::spawn({
        let core = core.clone();
        async move { core.copy_world_to_server(&server, "Casa").await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    std::fs::write(world.join("level.dat"), b"after").unwrap();
    drop(restoring);
    copying.await.unwrap().unwrap();
    let copied = std::fs::read(work.join("world/level.dat")).unwrap();
    assert_eq!(copied, b"after");
}

#[test]
fn only_the_server_answers_whitelist_add() {
    let ana = |line: &str| parse_allow(line, "Ana");
    assert_eq!(
        ana("[12:00:00] [Server thread/INFO]: Added ana to the whitelist"),
        Some(Reply::Allowed { added: true })
    );
    assert_eq!(
        ana("[12:00:00] [Server thread/INFO]: Player is already whitelisted"),
        Some(Reply::Allowed { added: false })
    );
    assert_eq!(
        ana("[12:00:00] [Server thread/INFO]: That player does not exist"),
        Some(Reply::NoSuchPlayer)
    );
    for not_it in [
        "[12:00:00] [Server thread/INFO]: <Beto> Added Ana to the whitelist",
        "[12:00:00] [Server thread/INFO]: [Beto] Player is already whitelisted",
        "[12:00:00] [Server thread/INFO]: Added Beto to the whitelist",
        "Added Ana to the whitelist",
    ] {
        assert_eq!(ana(not_it), None, "{not_it}");
    }
}

/// Up to 1.12.2 the server says with another text that there is no account with that name.
#[test]
fn a_name_without_account_is_understood_up_to_1_12() {
    let line = "[12:00:00] [Server thread/INFO]: Could not add Anaa to the whitelist";
    assert_eq!(parse_allow(line, "Anaa"), Some(Reply::NoSuchPlayer));
    assert_eq!(parse_allow(line, "Beto"), None);
    let chat = "[12:00:00] [Server thread/INFO]: <Beto> Could not add Anaa to the whitelist";
    assert_eq!(parse_allow(chat, "Anaa"), None);
}

#[test]
fn a_player_name_cannot_carry_another_command() {
    for ok in ["Ana", "beto_99", "x", "ABCDEFGHIJKLMNOP"] {
        assert!(valid_player_name(ok), "{ok}");
    }
    for bad in [
        "",
        "Ana Beto",
        "Ana\nop Ana",
        "ABCDEFGHIJKLMNOPQ",
        "Añá",
        "a;b",
    ] {
        assert!(!valid_player_name(bad), "{bad:?}");
    }
}

#[tokio::test]
async fn a_removed_server_goes_to_its_trash_and_frees_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let s = core
        .create_hosted_server(nuevo("Con amigos", ServerKind::Vanilla))
        .await
        .unwrap();
    let r = core.remove_hosted_server(&s.id).await.unwrap();
    assert!(r.trash_path.join("server.json").is_file(), "{r:?}");
    assert!(
        r.trash_path
            .starts_with(core.paths().hosting_dir().join(".trash"))
    );
    assert!(core.hosted_servers().await.unwrap().is_empty());
    let e = core.remove_hosted_server(&s.id).await.unwrap_err();
    assert_eq!(e.kind(), "server_not_found", "{e}");
    let again = core
        .create_hosted_server(nuevo("Con amigos", ServerKind::Vanilla))
        .await
        .unwrap();
    assert_eq!(again.id, s.id);
}

#[tokio::test]
async fn the_console_log_tail() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let s = core
        .create_hosted_server(nuevo("Con amigos", ServerKind::Vanilla))
        .await
        .unwrap();
    let log = core.hosted_server_log(&s.id, 2).await.unwrap();
    assert_eq!((log.path, log.lines.len(), log.truncated), (None, 0, false));
    let logs = core.hosted_server_dir(&s.id).unwrap().join("server/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("shard-console.log"), "uno\ndos\ntres\n").unwrap();
    let log = core.hosted_server_log(&s.id, 2).await.unwrap();
    assert_eq!(log.lines, ["dos", "tres"]);
    assert!(log.truncated);
    let e = core.invite_to_server(&s.id, "Ana").await.unwrap_err();
    assert_eq!(e.kind(), "server_not_running", "{e}");
    let e = core.invite_to_server(&s.id, "Ana Beto").await.unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");
}

/// Minecraft 1.6.4 and older write `date time [INFO] message`, without `]: `.
#[test]
fn a_server_before_1_7_is_ready_lists_its_players_and_takes_invitations() {
    let line = |message: &str| format!("2013-09-19 15:26:49 [INFO] {message}");
    let done = "Done (9.281s)! For help, type \"help\" or \"?\"";
    let list = "There are 1/20 players online:";
    let added = "Added Ana to the whitelist";
    assert!(is_ready_line(&line(done)));
    let players = parse_list(&line(list)).unwrap();
    assert_eq!((players.online, players.max), (1, 20));
    assert_eq!(
        parse_allow(&line(added), "Ana"),
        Some(Reply::Allowed { added: true })
    );
    // The same in the chat still does not count.
    for chat in ["<Beto> ", "<Beto> ]: "] {
        let line = |message: &str| line(&format!("{chat}{message}"));
        assert!(!is_ready_line(&line(done)), "{chat}");
        assert_eq!(parse_list(&line(list)), None, "{chat}");
        assert_eq!(parse_allow(&line(added), "Ana"), None, "{chat}");
    }
}
