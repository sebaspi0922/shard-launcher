//! Shard is closed while a restore is running. The files are moved on a blocking thread, which
//! the runtime waits for when it shuts down, but whoever waited for that thread is dropped. What
//! stays on disk has to agree with itself.

mod comun;

use std::path::Path;

use lcore::Core;
use lcore::backup::{BackupRequest, RestoreMode};
use lcore::events::Event;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};

/// Files in `game/`: more than one progress notice, so the first one arrives half way.
const FILES: usize = 100;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn fill(core: &Core, id: &str, text: &str) {
    let game = core.instance_game_dir(id).unwrap();
    for i in 0..FILES {
        comun::write(game.join(format!("saves/m/region/r.{i}.mca")), text);
    }
}

/// An instance on 1.21 whose backup is of when it was on 1.20.1, with other memory.
async fn updated_instance(dir: &Path) -> (Core, String, String) {
    let core = comun::abrir_sin_red(dir).await;
    let id = core
        .create_instance(NewInstance {
            name: "Pruebas".into(),
            game: GameVersion {
                mc: "1.20.1".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap()
        .id;
    core.update_instance(&id, |i| i.java.memory_mb = Some(3000))
        .await
        .unwrap();
    fill(&core, &id, "1.20.1");
    let backup = core
        .create_backup(&id, BackupRequest::default())
        .await
        .unwrap();
    core.update_instance(&id, |i| {
        i.game.mc = "1.21".into();
        i.java.memory_mb = Some(6000);
    })
    .await
    .unwrap();
    fill(&core, &id, "1.21");
    (core, id, backup.id)
}

/// The world goes back to 1.20.1 and so do the version and the Java settings. If the instance
/// stayed on 1.21, the next launch would open the old world with the new Minecraft, which converts
/// it for good.
#[test]
fn closing_while_restoring_does_not_leave_the_old_world_with_the_new_version() {
    let tmp = tempfile::tempdir().unwrap();
    let rt = runtime();
    let id = rt.block_on(async {
        let (core, id, backup) = updated_instance(tmp.path()).await;
        let mut events = core.subscribe();
        let first_notice = async {
            loop {
                if let Ok(Event::Progress { stage, .. }) = events.recv().await
                    && stage == "restore"
                {
                    break;
                }
            }
        };
        // The restore is dropped there, as closing the app does.
        tokio::select! {
            biased;
            () = first_notice => {}
            r = core.restore_backup_without_safety_copy(&id, &backup, RestoreMode::Full) => {
                panic!("it was not cut: {r:?}")
            }
        }
        id
    });
    // Like the end of `main`: it waits for the blocking thread.
    drop(rt);

    runtime().block_on(async {
        let core = comun::abrir_sin_red(tmp.path()).await;
        let game = core.instance_game_dir(&id).unwrap();
        let world = std::fs::read_to_string(game.join("saves/m/region/r.0.mca")).unwrap();
        let instance = core.get_instance(&id).await.unwrap();
        assert_eq!(
            (instance.game.mc.as_str(), instance.java.memory_mb),
            (world.as_str(), Some(3000)),
            "the version and the Java settings do not match the world"
        );
        assert_eq!(world, "1.20.1");
    });
}
