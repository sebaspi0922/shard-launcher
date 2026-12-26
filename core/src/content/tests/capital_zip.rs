use super::*;

/// The game only looks at names that end in ".zip", in lower case. The names come from the list
/// of the folder: on Windows and macOS, `exists` does not tell capitals apart.
fn names(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[tokio::test]
async fn a_resource_pack_in_capitals_is_left_where_the_game_sees_it() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let out = tempfile::tempdir().unwrap();
    let mine = out.path().join("Pack.ZIP");
    std::fs::write(&mine, b"pack").unwrap();
    let added = env.content.add_file(&inst.id, &mine, None).await.unwrap();
    assert_eq!((added.file.as_str(), added.enabled), ("Pack.zip", true));
    assert_eq!(
        names(&game_dir(&env, &inst).join("resourcepacks")),
        ["Pack.zip"]
    );
}

#[tokio::test]
async fn a_datapack_in_capitals_is_left_where_the_game_sees_it() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let world = game_dir(&env, &inst).join("saves/Mundo");
    std::fs::create_dir_all(&world).unwrap();
    let out = tempfile::tempdir().unwrap();
    let mine = out.path().join("Pack.ZIP");
    std::fs::write(&mine, b"pack").unwrap();
    let added = env
        .core
        .add_datapack(&inst.id, "Mundo", &mine)
        .await
        .unwrap();
    assert_eq!((added.name.as_str(), added.enabled), ("Pack.zip", true));
    assert_eq!(names(&world.join("datapacks")), ["Pack.zip"]);
}
