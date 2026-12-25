//! A datapack that is a relative symbolic link (one pack shared by several worlds) goes on
//! pointing to its file when it is disabled and enabled again.

use super::*;

/// A world `m` with `datapacks/p.zip`, a link to `saves/p.zip`.
async fn with_link() -> (Env, Instance, PathBuf) {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let saves = game_dir(&env, &inst).join("saves");
    let packs = saves.join("m/datapacks");
    std::fs::create_dir_all(&packs).unwrap();
    std::fs::write(saves.join("m/level.dat"), b"").unwrap();
    std::fs::write(saves.join("p.zip"), b"pack").unwrap();
    std::os::unix::fs::symlink("../../p.zip", packs.join("p.zip")).unwrap();
    (env, inst, packs)
}

#[tokio::test]
async fn disabling_a_linked_datapack_in_content_does_not_break_it() {
    let (env, inst, packs) = with_link().await;
    env.content
        .set_enabled(&inst.id, "m/p.zip", false)
        .await
        .unwrap();
    let list = env.content.list(&inst.id).await.unwrap();
    assert_eq!(list.len(), 1, "the disabled datapack is no longer listed");
    env.content
        .set_enabled(&inst.id, "m/p.zip", true)
        .await
        .unwrap();
    assert_eq!(std::fs::read(packs.join("p.zip")).unwrap(), b"pack");
}

#[tokio::test]
async fn disabling_a_linked_datapack_in_worlds_does_not_break_it() {
    let (env, inst, packs) = with_link().await;
    env.core
        .set_datapack_enabled(&inst.id, "m", "p.zip", false)
        .await
        .unwrap();
    let list = env.core.list_datapacks(&inst.id, "m").await.unwrap();
    assert_eq!(list.len(), 1, "the disabled datapack is no longer listed");
    env.core
        .set_datapack_enabled(&inst.id, "m", "p.zip", true)
        .await
        .unwrap();
    assert_eq!(std::fs::read(packs.join("p.zip")).unwrap(), b"pack");
}

/// A link that an older Shard broke by disabling it (it moved it as it was) works again when it
/// is enabled.
#[tokio::test]
async fn enabling_a_link_that_was_moved_as_it_was_puts_it_back() {
    let (env, inst, packs) = with_link().await;
    std::fs::create_dir(packs.join(".disabled")).unwrap();
    std::fs::rename(packs.join("p.zip"), packs.join(".disabled/p.zip")).unwrap();
    env.core
        .set_datapack_enabled(&inst.id, "m", "p.zip", true)
        .await
        .unwrap();
    assert_eq!(std::fs::read(packs.join("p.zip")).unwrap(), b"pack");
}
