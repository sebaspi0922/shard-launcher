//! Adding a local file (a resource pack, a datapack) whose copy fails halfway (full disk, a USB
//! drive that is removed) leaves nothing behind: the game would load the half file, and adding it
//! again would say that it already exists.

use super::*;

/// A regular file that opens and fails when read, like one on a drive that is removed: address 0
/// of the process's own memory.
fn unreadable(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::os::unix::fs::symlink("/proc/self/mem", &p).unwrap();
    p
}

fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[tokio::test]
async fn a_pack_whose_copy_fails_leaves_nothing_and_can_be_added_again() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let packs = game_dir(&env, &inst).join("resourcepacks");
    let outside = tempfile::tempdir().unwrap();
    let source = unreadable(outside.path(), "pack.zip");

    assert!(env.content.add_file(&inst.id, &source, None).await.is_err());
    assert_eq!(names(&packs), Vec::<String>::new());
    std::fs::remove_file(&source).unwrap();
    std::fs::write(&source, b"pack").unwrap();
    env.content.add_file(&inst.id, &source, None).await.unwrap();
    assert_eq!(names(&packs), ["pack.zip"]);
    assert_eq!(std::fs::read(packs.join("pack.zip")).unwrap(), b"pack");
}

#[tokio::test]
async fn a_datapack_whose_copy_fails_leaves_nothing_and_can_be_added_again() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let world = game_dir(&env, &inst).join("saves/m");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), b"").unwrap();
    let packs = world.join("datapacks");
    let outside = tempfile::tempdir().unwrap();
    let source = unreadable(outside.path(), "pack.zip");

    assert!(env.core.add_datapack(&inst.id, "m", &source).await.is_err());
    assert_eq!(names(&packs), Vec::<String>::new());
    std::fs::remove_file(&source).unwrap();
    std::fs::write(&source, b"pack").unwrap();
    let added = env.core.add_datapack(&inst.id, "m", &source).await.unwrap();
    assert_eq!(added.size_bytes, 4);
    assert_eq!(names(&packs), ["pack.zip"]);
    assert_eq!(std::fs::read(packs.join("pack.zip")).unwrap(), b"pack");
}
