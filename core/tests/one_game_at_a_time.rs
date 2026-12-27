//! With "Allow multiple games" off, two instances whose launches overlap do not both open: the
//! one that ends preparing second finds the game of the first.
//!
//! Unix only: the "game" is an `sh` script.
#![cfg(unix)]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use comun::{abrir_sin_red, escribir_version_falsa, write};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;

/// Without a second look at the setting, two games open in most rounds.
const ROUNDS: usize = 8;
const CLIENT: &[u8] = b"client";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_instances_launched_at_once_open_one_game() {
    let dir = tempfile::tempdir().unwrap();
    let core = abrir_sin_red(dir.path()).await;
    escribir_version_falsa(
        core.paths(),
        "http://invalid.test",
        CLIENT,
        Some("--gameDir ${game_directory}"),
    );
    // Already installed: nothing to download.
    write(core.paths().versions_dir().join("falsa/falsa.jar"), CLIENT);
    core.add_offline_account("Alex").await.unwrap();
    // The game stays open until its folder has `close`.
    let java = dir.path().join("java.sh");
    write(
        &java,
        "#!/bin/sh\nn=0\nwhile [ ! -e close ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); done\n",
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut ids = Vec::new();
    for name in ["A", "B"] {
        let id = core
            .create_instance(NewInstance {
                name: name.into(),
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
        let java = java.clone();
        core.update_instance(&id, |i| i.java.path = Some(java))
            .await
            .unwrap();
        ids.push(id);
    }
    assert!(!core.settings().await.allow_multiple_games);

    let closes = [&ids[0], &ids[1]].map(|id| core.instance_game_dir(id).unwrap().join("close"));
    let mut opened = Vec::new();
    for _ in 0..ROUNDS {
        let launches = [&ids[0], &ids[1]].map(|id| {
            let (core, id) = (core.clone(), id.clone());
            tokio::spawn(async move { core.launch(&id, LaunchOptions::default()).await })
        });
        let mut games = 0;
        for l in launches {
            match l.await.unwrap() {
                Ok(_) => games += 1,
                Err(e) => assert_eq!(e.kind(), "game_already_running", "{e}"),
            }
        }
        opened.push(games);
        closes.iter().for_each(|c| write(c, ""));
        let limit = Instant::now() + Duration::from_secs(30);
        while !core.running_games().await.is_empty() {
            assert!(Instant::now() < limit, "the game did not close");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for c in &closes {
            std::fs::remove_file(c).unwrap();
        }
    }
    assert_eq!(opened, [1; ROUNDS]);
}
