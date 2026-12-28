//! The e4mc link arrives over the bus while the game writes to its output, and
//! `lan_link` reads it from the log while the session is still open. The "game" is an
//! `sh` script that prints lines that real games wrote.
#![cfg(unix)]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use comun::{abrir_sin_red, escribir_version_falsa, write};
use lcore::events::Event;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;

const CLIENTE: &[u8] = b"cliente";

const SALIDA: &str = r#"echo '[09:20:15] [Server thread/INFO]: [Not Secure] <Ana> Domain assigned: falso-link.cl.e4mc.link'
echo '[09:20:15] [Render thread/INFO]: [CHAT] <Ana> Domain assigned: falso-link.cl.e4mc.link'
echo '[09:20:18] [Netty Server IO #3/INFO]: Domain assigned: partridge-chive.cl.e4mc.link'
echo '[09:20:31] [Render thread/INFO]: [System] [CHAT] Se ha dejado de compartir públicamente tu partida'
echo '[09:20:36] [Netty Server IO #5/INFO]: Domain assigned: violate-hacked.cl.e4mc.link'
echo '[09:20:41] [Server thread/INFO]: Stopping server'
echo '[09:22:30] [Netty Server IO #5/INFO] [e4mc/]: Domain assigned: revoke-disrupt.cl.e4mc.link'
echo '[09:22:47] [Server thread/INFO] [minecraft/MinecraftServer]: Stopping server'
echo '[09:26:20] [Netty Server IO #3/INFO] [e4mc/]: Domain assigned: entree-consumer.cl.e4mc.link'
while :; do sleep 0.05; done"#;

/// The e4mc events of the session, up to `parar` (included) or its `GameExited`.
async fn eventos_lan(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    game_id: u64,
    parar: impl Fn(&Event) -> bool,
) -> Vec<Event> {
    let mut vistos = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(60), rx.recv()).await {
            Ok(Ok(e)) => {
                let mia = match &e {
                    Event::LanLink { game_id: g, .. }
                    | Event::LanLinkEnded { game_id: g, .. }
                    | Event::GameExited { game_id: g, .. } => *g == game_id,
                    _ => false,
                };
                if !mia {
                    continue;
                }
                let fin = parar(&e) || matches!(e, Event::GameExited { .. });
                vistos.push(e);
                if fin {
                    return vistos;
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            otro => panic!("no llegó el evento: {otro:?} (vistos: {vistos:?})"),
        }
    }
}

fn dominio(e: &Event) -> Option<&str> {
    match e {
        Event::LanLink { domain, .. } => Some(domain),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_link_llega_por_el_bus_y_se_lee_del_log() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir_sin_red(dir.path()).await;
    escribir_version_falsa(core.paths(), "http://sin-red.invalid", CLIENTE, None);
    write(core.paths().versions_dir().join("falsa/falsa.jar"), CLIENTE);
    core.add_offline_account("Alex").await.unwrap();
    let id = core
        .create_instance(NewInstance {
            name: "Amigos".into(),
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
    let java = dir.path().join("java.sh");
    write(&java, format!("#!/bin/sh\n{SALIDA}\n").as_bytes());
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    core.update_instance(&id, |i| i.java.path = Some(java.clone()))
        .await
        .unwrap();

    let mut rx = core.subscribe();
    let info = core.launch(&id, LaunchOptions::default()).await.unwrap();
    let vistos = eventos_lan(&mut rx, info.game_id, |e| {
        dominio(e) == Some("entree-consumer.cl.e4mc.link")
    })
    .await;
    // Chat does not count; each close (`/e4mc stop` and leaving the world, in Fabric and in
    // NeoForge) arrives between two links.
    assert!(
        matches!(
            vistos.as_slice(),
            [
                Event::LanLink { .. },
                Event::LanLinkEnded { .. },
                Event::LanLink { .. },
                Event::LanLinkEnded { .. },
                Event::LanLink { .. },
                Event::LanLinkEnded { .. },
                Event::LanLink { .. }
            ]
        ),
        "{vistos:?}"
    );
    let links: Vec<_> = vistos.iter().filter_map(dominio).collect();
    assert_eq!(
        links,
        [
            "partridge-chive.cl.e4mc.link",
            "violate-hacked.cl.e4mc.link",
            "revoke-disrupt.cl.e4mc.link",
            "entree-consumer.cl.e4mc.link"
        ]
    );
    if let Event::LanLink { instance_id, .. } = &vistos[0] {
        assert_eq!(instance_id, &id);
    }

    // With the session open, also from the log (what is used by whoever opened the game detached).
    let (mut leido, mut codigo) = (None, None);
    for _ in 0..200 {
        let link = core.lan_link(&id).await.unwrap();
        assert!(link.running);
        (leido, codigo) = (link.domain, link.invite);
        if leido.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(leido.as_deref(), Some("entree-consumer.cl.e4mc.link"));
    assert_eq!(codigo, leido, "sin mods, el código es el link");

    // When the game closes, the link ends before `GameExited`.
    assert!(core.stop_game(info.game_id).await);
    let fin = eventos_lan(&mut rx, info.game_id, |_| false).await;
    assert!(
        matches!(
            fin.as_slice(),
            [Event::LanLinkEnded { .. }, Event::GameExited { .. }]
        ),
        "{fin:?}"
    );
    let link = core.lan_link(&id).await.unwrap();
    assert!(!link.running && link.domain.is_none(), "{link:?}");
}
