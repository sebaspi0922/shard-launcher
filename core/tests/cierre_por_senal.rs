//! Un juego que muere por una señal (SIGSEGV del driver gráfico, SIGABRT de la
//! JVM, el OOM killer) es un fallo, no un cierre normal; salvo que el cierre lo
//! haya pedido Shard. Con código de salida o sin él, todo sigue como antes.
//!
//! Solo en Unix: el «juego» es un script de `sh` que se mata con `kill`.
#![cfg(unix)]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use comun::{abrir_sin_red, escribir_version_falsa, sha1_hex, write};
use lcore::Core;
use lcore::events::Event;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::{GameInfo, LaunchOptions};

const CLIENTE: &[u8] = b"cliente";

/// Core con una instancia cuyo «Java» es `script` (cuerpo de un script de `sh`).
async fn instancia_con(dir: &std::path::Path, script: &str) -> (Core, String) {
    let core = abrir_sin_red(dir).await;
    // Versión ya instalada: no hay que bajar nada.
    escribir_version_falsa(core.paths(), "http://sin-red.invalid", CLIENTE, None);
    write(core.paths().versions_dir().join("falsa/falsa.jar"), CLIENTE);
    assert_eq!(sha1_hex(CLIENTE).len(), 40);
    core.add_offline_account("Alex").await.unwrap();
    let id = core
        .create_instance(NewInstance {
            name: "X".into(),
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
    let java = dir.join("java.sh");
    write(
        &java,
        format!("#!/bin/sh\nulimit -c 0\n{script}\n").as_bytes(),
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    core.update_instance(&id, |i| i.java.path = Some(java.clone()))
        .await
        .unwrap();
    (core, id)
}

/// Eventos de la partida hasta su `GameExited` (incluido).
async fn hasta_el_cierre(
    eventos: &mut tokio::sync::broadcast::Receiver<Event>,
    game_id: u64,
) -> Vec<Event> {
    let mut vistos = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(60), eventos.recv()).await {
            Ok(Ok(e)) => {
                let es_mia = match &e {
                    Event::GameCrashed { game_id: g, .. }
                    | Event::GameExited { game_id: g, .. } => *g == game_id,
                    _ => false,
                };
                let fin = es_mia && matches!(e, Event::GameExited { .. });
                if es_mia {
                    vistos.push(e);
                }
                if fin {
                    return vistos;
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            otro => panic!("el juego no terminó: {otro:?}"),
        }
    }
}

async fn lanzar_y_esperar(script: &str) -> Vec<Event> {
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instancia_con(dir.path(), script).await;
    let mut eventos = core.subscribe();
    let info = core.launch(&id, LaunchOptions::default()).await.unwrap();
    hasta_el_cierre(&mut eventos, info.game_id).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_juego_muerto_por_sigsegv_es_un_fallo_con_la_senal() {
    let eventos = lanzar_y_esperar("kill -SEGV $$").await;
    assert!(
        eventos.iter().any(
            |e| matches!(e, Event::GameCrashed { signal: Some(s), .. } if *s == libc::SIGSEGV)
        ),
        "falta el aviso de fallo con la señal 11: {eventos:?}"
    );
    assert!(
        matches!(eventos.last(), Some(Event::GameExited { code: None, .. })),
        "{eventos:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_juego_muerto_por_sigkill_es_un_fallo_con_la_senal() {
    // Es lo que hace el OOM killer.
    let eventos = lanzar_y_esperar("kill -KILL $$").await;
    assert!(
        eventos.iter().any(
            |e| matches!(e, Event::GameCrashed { signal: Some(s), .. } if *s == libc::SIGKILL)
        ),
        "falta el aviso de fallo con la señal 9: {eventos:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn salir_con_cero_es_un_cierre_normal() {
    let eventos = lanzar_y_esperar("exit 0").await;
    assert!(
        !eventos
            .iter()
            .any(|e| matches!(e, Event::GameCrashed { .. })),
        "{eventos:?}"
    );
    assert!(
        matches!(
            eventos.last(),
            Some(Event::GameExited { code: Some(0), .. })
        ),
        "{eventos:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn salir_con_codigo_distinto_de_cero_sigue_siendo_un_fallo_sin_senal() {
    let eventos = lanzar_y_esperar("exit 3").await;
    assert!(
        eventos
            .iter()
            .any(|e| matches!(e, Event::GameCrashed { signal: None, .. })),
        "falta el aviso de fallo, sin señal: {eventos:?}"
    );
    assert!(
        matches!(
            eventos.last(),
            Some(Event::GameExited { code: Some(3), .. })
        ),
        "{eventos:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn el_juego_cerrado_por_shard_es_un_cierre_normal() {
    // El «juego» sigue vivo hasta que Shard lo cierra.
    let dir = tempfile::tempdir().unwrap();
    let (core, id) = instancia_con(dir.path(), "while :; do sleep 0.05; done").await;
    let mut eventos = core.subscribe();
    let info: GameInfo = core.launch(&id, LaunchOptions::default()).await.unwrap();
    assert!(
        core.stop_game(info.game_id).await,
        "la partida estaba abierta"
    );
    let vistos = hasta_el_cierre(&mut eventos, info.game_id).await;
    assert!(
        !vistos
            .iter()
            .any(|e| matches!(e, Event::GameCrashed { .. })),
        "lo cerró Shard: {vistos:?}"
    );
    assert!(
        matches!(vistos.last(), Some(Event::GameExited { code: None, .. })),
        "{vistos:?}"
    );
}
