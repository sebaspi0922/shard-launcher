//! The trash gives an instance back whole or not at all: while it is being deleted for good, when
//! that is cut halfway and with no room to write.
#![cfg(unix)]

mod comun;

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lcore::Core;

const FILES: usize = 5_000;

fn count(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |d| d.flatten().count())
}

/// Sends to the trash an instance whose world has [`FILES`] files.
async fn trash_big_instance(core: &Core, id: &str) -> String {
    let region = core.instance_game_dir(id).unwrap().join("saves/w/region");
    std::fs::create_dir_all(&region).unwrap();
    for i in 0..FILES {
        std::fs::write(region.join(format!("r.{i}.mca")), "x").unwrap();
    }
    core.delete_instance(id).await.unwrap().trash_id
}

/// Waits until whoever deletes `trash_id` has begun with the world. `false` if it went whole.
fn wait_until_deleting(trashed: &Path) -> bool {
    let region = trashed.join("game/saves/w/region");
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(60));
        match count(&region) {
            FILES => std::thread::yield_now(),
            left => return left > 0,
        }
    }
}

fn shard(data: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shard"));
    cmd.arg("--data-dir").arg(data).args(args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

/// What the trash still shows after deleting it forever was cut is whole.
async fn shown_is_whole(core: &Core, trash_id: &str, world: &str, files: usize) {
    let shown = core.list_trash().await.unwrap();
    if shown.is_empty() {
        return;
    }
    let i = core.restore_instance(trash_id).await.unwrap();
    let left = count(&core.instance_game_dir(&i.id).unwrap().join(world));
    assert_eq!(left, files, "the trash offered it and it was restored");
}

#[tokio::test]
async fn a_purge_killed_halfway_is_not_offered_in_the_trash() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = comun::abrir_con_instancia(tmp.path()).await;
    let trash_id = trash_big_instance(&core, &id).await;
    let trashed = core.paths().trash_dir().join(&trash_id);
    let mut purge = shard(tmp.path(), &["instance", "purge", &trash_id])
        .spawn()
        .unwrap();
    wait_until_deleting(&trashed);
    purge.kill().unwrap();
    purge.wait().unwrap();
    let core = comun::abrir_sin_red(tmp.path()).await;
    shown_is_whole(&core, &trash_id, "saves/w/region", FILES).await;
}

/// Root skips it: it can delete everything.
#[tokio::test]
async fn a_purge_that_fails_is_not_offered_in_the_trash() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: it only reads the user of the process.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = comun::abrir_con_instancia(tmp.path()).await;
    let saves = core.instance_game_dir(&id).unwrap().join("saves");
    for i in 0..30 {
        comun::write(saves.join(format!("w{i}/level.dat")), "x");
    }
    let locked = saves.join("locked");
    comun::write(locked.join("level.dat"), "x");
    std::fs::set_permissions(&locked, PermissionsExt::from_mode(0o555)).unwrap();
    let trash_id = core.delete_instance(&id).await.unwrap().trash_id;
    let purged = core.purge_instance(&trash_id).await;
    println!("purge: {purged:?}");
    let shown = core.list_trash().await.unwrap().len();
    if shown == 1 {
        let i = core.restore_instance(&trash_id).await.unwrap();
        let saves = core.instance_game_dir(&i.id).unwrap().join("saves");
        let left = count(&saves);
        let _ = std::fs::set_permissions(saves.join("locked"), PermissionsExt::from_mode(0o755));
        assert_eq!(left, 31, "restored after {purged:?}");
    }
}

/// Restoring while another Shard (or the purge of the start) deletes the same entry: either it is
/// restored whole or it fails. It never says that it restored what is being deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restoring_what_is_being_purged_never_loses_files() {
    for expired in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let (core, id) = comun::abrir_con_instancia(tmp.path()).await;
        let mut trash_id = trash_big_instance(&core, &id).await;
        let trash = core.paths().trash_dir();
        if expired {
            let old = format!("{id}__1000");
            std::fs::rename(trash.join(&trash_id), trash.join(&old)).unwrap();
            trash_id = old;
        }
        let other = comun::abrir_sin_red(tmp.path()).await;
        let t = trash_id.clone();
        let purge = tokio::spawn(async move {
            if expired {
                core.purge_expired_trash().await.map(|_| ())
            } else {
                core.purge_instance(&t).await
            }
        });
        wait_until_deleting(&trash.join(&trash_id));
        let restored = other.restore_instance(&trash_id).await;
        let purged = purge.await.unwrap();
        let left = count(&other.instance_game_dir(&id).unwrap().join("saves/w/region"));
        let case = format!(
            "expired {expired}: restore {:?}, purge {purged:?}, listed {}",
            restored.as_ref().map(|i| &i.id),
            other.list_instances().await.unwrap().len()
        );
        match restored {
            Ok(_) => assert_eq!(left, FILES, "{case}"),
            Err(_) => assert_eq!(count(&other.paths().instances_dir()), 0, "{case}"),
        }
    }
}

/// With no room to write, restoring fails and the entry stays in the trash as it was.
#[tokio::test]
async fn a_restore_without_room_leaves_the_trash_as_it_was() {
    let tmp = tempfile::tempdir().unwrap();
    let (core, id) = comun::abrir_con_instancia(tmp.path()).await;
    let trash_id = core.delete_instance(&id).await.unwrap().trash_id;
    let json = core
        .paths()
        .trash_dir()
        .join(&trash_id)
        .join("instance.json");
    let before = std::fs::read_to_string(&json).unwrap();
    let mut cmd = shard(tmp.path(), &["instance", "restore", &trash_id]);
    // SAFETY: only async-signal-safe calls. Ignored, the signal is an error of the write.
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let limit = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            match libc::setrlimit(libc::RLIMIT_FSIZE, &limit) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    let out = cmd.output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(std::fs::read_to_string(&json).unwrap(), before, "{out:?}");
    assert_eq!(core.list_trash().await.unwrap().len(), 1);
    core.restore_instance(&trash_id).await.unwrap();
}
