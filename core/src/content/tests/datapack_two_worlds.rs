//! A datapack belongs to a world: having it in one does not put it in another.

use super::*;

#[tokio::test]
async fn a_datapack_can_be_installed_in_a_second_world() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let saves = game_dir(&env, &inst).join("saves");
    for world in ["Uno", "Dos"] {
        std::fs::create_dir_all(saves.join(world)).unwrap();
    }
    mount_project(&env.server, "D", "datapack").await;
    let mut v = Ver::new("D1", "D", "d.zip", b"d.zip");
    v.loader = "datapack";
    mount_versions(&env.server, "D", vec![v.json(&env.server)]).await;
    mount_file(&env.server, "d.zip", b"d.zip").await;

    for world in ["Uno", "Dos"] {
        let r = env
            .content
            .install(&inst.id, Source::Modrinth, "D", None, Some(world))
            .await
            .unwrap();
        assert!(
            saves.join(world).join("datapacks/d.zip").is_file(),
            "not in {world}: {:?}",
            r.skipped
        );
    }
    // In its own world it is there already.
    let again = env
        .content
        .install(&inst.id, Source::Modrinth, "D", None, Some("Dos"))
        .await
        .unwrap();
    assert!(again.installed.is_empty() && again.skipped.len() == 1);
    let index = index_of(&env, &inst).await;
    assert!(index.find("datapack", "Uno/d.zip").is_some());
    assert!(index.find("datapack", "Dos/d.zip").is_some());
}
