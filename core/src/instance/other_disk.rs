//! `instances/`, `backups/` or `trash/` may be links to another disk, where a folder cannot be
//! moved from one to the other: it is copied and then deleted.

use std::collections::BTreeMap;

use super::*;
use crate::testutil::{core, instance};

const WORLD: &str = "game/saves/w/level.dat";

/// An instance with a world and a backup.
async fn with_world(core: &Core) -> String {
    let id = instance(core, "Survival").await;
    let dir = core.instance_dir(&id).unwrap();
    std::fs::create_dir_all(dir.join("game/saves/w/empty")).unwrap();
    std::fs::write(dir.join(WORLD), "world").unwrap();
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::options()
        .write(true)
        .open(dir.join(WORLD))
        .unwrap()
        .set_modified(old)
        .unwrap();
    // Links go as they are, even one that leads nowhere.
    #[cfg(unix)]
    for (target, link) in [("w", "shared"), ("/not/there", "broken")] {
        std::os::unix::fs::symlink(target, dir.join("game/saves").join(link)).unwrap();
    }
    let backups = core.paths().backups_dir().join(&id);
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::write(backups.join("a.zip"), "backup").unwrap();
    id
}

/// Every entry under `dir` except `instance.json`, with what tells whether it is the same.
fn tree(dir: &Path) -> BTreeMap<PathBuf, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let meta = path.symlink_metadata().unwrap();
            let what = if meta.is_symlink() {
                format!("link to {}", std::fs::read_link(&path).unwrap().display())
            } else if meta.is_dir() {
                walk(base, &path, out);
                "folder".into()
            } else {
                let text = std::fs::read_to_string(&path).unwrap();
                format!("{text} {:?}", mtime_secs(&meta))
            };
            out.insert(path.strip_prefix(base).unwrap().to_owned(), what);
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out.remove(Path::new("instance.json"));
    out
}

/// What there is in `dir`; nothing if it does not exist.
fn names(dir: PathBuf) -> Vec<String> {
    std::fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |rd| {
            rd.map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        },
    )
}

/// The instance goes to the trash and comes back the same, and nothing else is left anywhere.
#[cfg(target_os = "linux")]
async fn there_and_back(core: &Core, case: &str) {
    let id = with_world(core).await;
    let dir = core.instance_dir(&id).unwrap();
    let backups = core.paths().backups_dir().join(&id);
    let before = (tree(&dir), tree(&backups));

    let trashed = core.delete_instance(&id).await.expect(case);
    assert_eq!(names(core.paths().instances_dir()), [""; 0], "{case}");
    assert_eq!(names(core.paths().backups_dir()), [""; 0], "{case}");
    assert_eq!(names(core.paths().trash_dir()), [&*trashed.trash_id]);
    assert_eq!(core.list_trash().await.unwrap().len(), 1, "{case}");

    let restored = core.restore_instance(&trashed.trash_id).await.expect(case);
    assert_eq!(restored.id, id, "{case}");
    assert_eq!((tree(&dir), tree(&backups)), before, "{case}");
    assert_eq!(names(core.paths().instances_dir()), [&*id], "{case}");
    assert_eq!(names(core.paths().backups_dir()), [&*id], "{case}");
    assert_eq!(names(core.paths().trash_dir()), [""; 0], "{case}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_instance_goes_to_the_trash_and_back_between_two_disks() {
    use std::os::unix::fs::MetadataExt;
    for linked in ["instances", "backups", "trash"] {
        let dir = tempfile::tempdir().unwrap();
        let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
            return;
        };
        let device = |p: &Path| std::fs::metadata(p).unwrap().dev();
        if device(dir.path()) == device(other.path()) {
            return;
        }
        std::os::unix::fs::symlink(other.path(), dir.path().join(linked)).unwrap();
        there_and_back(&core(dir.path()).await, linked).await;
    }
}

/// With the disk of `instances/` unplugged there is no way to know what is in it: it is an error,
/// not a list without instances. They are there again when the disk is.
#[cfg(unix)]
#[tokio::test]
async fn an_unplugged_instances_disk_is_not_an_empty_list() {
    let (dir, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mounted, away) = (disk.path().join("mounted"), disk.path().join("away"));
    std::fs::create_dir(&mounted).unwrap();
    std::os::unix::fs::symlink(&mounted, dir.path().join("instances")).unwrap();
    let id = instance(&core(dir.path()).await, "Survival").await;

    std::fs::rename(&mounted, &away).unwrap();
    // Opening does not fail for it: the app has to be able to say so.
    let core = core(dir.path()).await;
    let listed = core.list_instances().await;
    assert!(listed.is_err(), "{listed:?}");

    std::fs::rename(&away, &mounted).unwrap();
    assert_eq!(core.list_instances().await.unwrap()[0].id, id);
}

/// The same with `backups/` and the trash. An instance deleted meanwhile would leave its backups for
/// the next one with its name.
#[cfg(unix)]
#[tokio::test]
async fn an_unplugged_backups_or_trash_disk_is_told() {
    let (dir, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let core = core(dir.path()).await;
    let id = with_world(&core).await;
    let unplug = |link: std::path::PathBuf| {
        let mounted = disk.path().join(link.file_name().unwrap());
        let _ = std::fs::rename(&link, &mounted);
        std::os::unix::fs::symlink(&mounted, &link).unwrap();
        let away = mounted.with_extension("away");
        std::fs::rename(&mounted, &away).unwrap();
        move || std::fs::rename(&away, &mounted).unwrap()
    };

    let plug = unplug(core.paths().backups_dir());
    core.delete_instance(&id).await.unwrap_err();
    assert_eq!(core.list_instances().await.unwrap()[0].id, id);
    plug();
    let trashed = core.delete_instance(&id).await.unwrap();

    let plug = unplug(core.paths().trash_dir());
    core.list_trash().await.unwrap_err();
    plug();
    let listed = core.list_trash().await.unwrap();
    assert_eq!(listed[0].trash_id, trashed.trash_id);
}

/// The copies on a single disk, for the systems where the test cannot use two.
#[tokio::test]
async fn the_copy_is_the_same_as_a_move() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let id = with_world(&core).await;
    let original = core.instance_dir(&id).unwrap();
    let backups = core.paths().backups_dir().join(&id);
    let before = (tree(&original), tree(&backups));

    let trash_id = format!("{id}{TRASH_SEPARATOR}{}", now_secs());
    let to = core.paths().trash_dir().join(&trash_id);
    core.trash_by_copy(&id, Some(backups.clone()), to.clone())
        .await
        .unwrap();
    assert!(!original.exists() && !backups.exists());
    assert_eq!(names(core.paths().trash_dir()), [&*trash_id]);

    let instance = read_json(&to.join("instance.json")).await.unwrap().unwrap();
    let staged = core.import_staging_dir().await.unwrap();
    core.restore_by_copy(&staged, &trash_id, to, true, instance)
        .await
        .unwrap();
    staged.discard().await;
    assert_eq!((tree(&original), tree(&backups)), before);
    assert_eq!(names(core.paths().instances_dir()), [&*id]);
    assert_eq!(names(core.paths().trash_dir()), [""; 0]);
}

/// If the game opens during the copy or the last step fails, the original stays whole and there
/// is nothing in the trash.
#[tokio::test]
async fn a_copy_that_cannot_be_used_leaves_the_original() {
    let mut cases = vec!["game opened", "name taken"];
    if cfg!(unix) {
        cases.push("original in use");
    }
    for case in cases {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let id = with_world(&core).await;
        let original = core.instance_dir(&id).unwrap();
        let backups = core.paths().backups_dir().join(&id);
        let before = (tree(&original), tree(&backups));
        let to = core.paths().trash_dir().join("survival__1");
        // As a game that has just opened writes it.
        let record = crate::sessions::LaunchRecord {
            started_at: now_secs(),
            pid: None,
            running: false,
            ended_at: Some(now_secs()),
            stop_requested: false,
            game: None,
            ending: None,
        };
        // Nothing can be taken out of `instances/`.
        let lock_instances = |locked: bool| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = PermissionsExt::from_mode(if locked { 0o555 } else { 0o755 });
                std::fs::set_permissions(core.paths().instances_dir(), mode).unwrap();
            }
            #[cfg(not(unix))]
            let _ = locked;
        };
        let (copied, go_on) = crate::sessions::tests::pause_at(&original);
        let meanwhile = async {
            copied.await.unwrap();
            assert_eq!(core.list_trash().await.unwrap().len(), 0, "{case}");
            match case {
                "game opened" => core.write_launch_record(&id, &record).await.unwrap(),
                "name taken" => std::fs::create_dir_all(to.join("other")).unwrap(),
                _ => lock_instances(true),
            }
            go_on.send(()).unwrap();
        };
        let (trashed, ()) = tokio::join!(
            core.trash_by_copy(&id, Some(backups.clone()), to.clone()),
            meanwhile
        );
        lock_instances(false);
        let e = trashed.expect_err(case);
        assert_eq!(e.kind() == "instance_running", case == "game opened", "{e}");
        let _ = std::fs::remove_file(original.join(crate::sessions::RECORD_FILE));
        let _ = std::fs::remove_dir(to.join("other"));
        let _ = std::fs::remove_dir(&to);
        assert_eq!((tree(&original), tree(&backups)), before, "{case}");
        assert_eq!(names(core.paths().instances_dir()), [&*id], "{case}");
        assert_eq!(names(core.paths().trash_dir()), [""; 0], "{case}");
    }
}

/// What a cut copy leaves in the trash is neither listed nor stays forever.
#[tokio::test]
async fn a_copy_that_was_cut_is_swept_from_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let trash = core.paths().trash_dir();
    let staged = core.staging_dir_in(&trash).await.unwrap();
    std::fs::create_dir(staged.join("instance")).unwrap();
    drop(staged);
    assert!(core.list_trash().await.unwrap().is_empty());
    core.purge_stale_imports(now_secs()).await;
    assert_eq!(names(trash.clone()).len(), 1);
    core.purge_stale_imports(now_secs() + IMPORT_STAGING_MAX_SECS + 60)
        .await;
    assert_eq!(names(trash), [""; 0]);
}

/// The disk of an instance goes away while something is written in it: its link is not a folder that
/// was created again. On Windows, a junction, which needs no permission.
#[tokio::test]
async fn a_link_to_a_disk_that_is_away_is_not_removed() {
    let (dir, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let core = core(dir.path()).await;
    let id = instance(&core, "Survival").await;
    let link = core.instance_dir(&id).unwrap();
    let (mounted, away) = (disk.path().join("mounted"), disk.path().join("away"));
    std::fs::rename(&link, &mounted).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&mounted, &link).unwrap();
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            // `cmd` takes a `/` in a path for an option.
            .args([&link, &mounted].map(|p| p.components().collect::<std::path::PathBuf>()))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    std::fs::rename(&mounted, &away).unwrap();
    core.forget_recreated(&id).await;
    std::fs::rename(&away, &mounted).unwrap();
    assert_eq!(core.list_instances().await.unwrap()[0].id, id);
}
