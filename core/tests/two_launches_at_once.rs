//! Launches of the same instance that arrive at once (the app, the CLI, a double request): only
//! one opens the game. Two on the same `game/` folder overwrite each other's settings and logs.
//!
//! Unix only: the "game" is an `sh` script.
#![cfg(unix)]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use comun::{abrir_sin_red, escribir_version_falsa, write};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;

/// Without the turn, two games open in most rounds.
const ROUNDS: usize = 8;
const CLIENT: &[u8] = b"client";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launches_that_arrive_at_once_open_one_game() {
    let dir = tempfile::tempdir().unwrap();
    // Two Shard processes with the same data.
    let a = abrir_sin_red(dir.path()).await;
    let b = abrir_sin_red(dir.path()).await;
    escribir_version_falsa(
        a.paths(),
        "http://invalid.test",
        CLIENT,
        Some("--gameDir ${game_directory}"),
    );
    // Already installed: nothing to download.
    write(a.paths().versions_dir().join("falsa/falsa.jar"), CLIENT);
    a.add_offline_account("Alex").await.unwrap();
    // The game stays open until its folder has `close`.
    let java = dir.path().join("java.sh");
    write(
        &java,
        "#!/bin/sh\nn=0\nwhile [ ! -e close ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); done\n",
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    let id = a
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
    a.update_instance(&id, |i| i.java.path = Some(java))
        .await
        .unwrap();
    // Several games are allowed, but never on the same instance.
    for core in [&a, &b] {
        core.update_settings(|s| s.allow_multiple_games = true)
            .await
            .unwrap();
    }

    let close = a.instance_game_dir(&id).unwrap().join("close");
    let mut opened = Vec::new();
    for _ in 0..ROUNDS {
        let launch = |core: &lcore::Core| {
            let (core, id) = (core.clone(), id.clone());
            tokio::spawn(async move { core.launch(&id, LaunchOptions::default()).await })
        };
        // Two in the same process and one in another.
        let launches = [launch(&a), launch(&b), launch(&a)];
        let mut games = 0;
        for l in launches {
            match l.await.unwrap() {
                Ok(_) => games += 1,
                Err(e) => assert_eq!(e.kind(), "instance_running", "{e}"),
            }
        }
        opened.push(games);
        write(&close, "");
        let limit = Instant::now() + Duration::from_secs(30);
        while !(a.running_games().await.is_empty() && b.running_games().await.is_empty()) {
            assert!(Instant::now() < limit, "the game did not close");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        std::fs::remove_file(&close).unwrap();
    }
    assert_eq!(opened, [1; ROUNDS]);
}
