use super::*;

/// The hash of `data` is a version of the project T, a data pack.
async fn mount_identify_t(env: &Env, data: &[u8]) {
    let mut v = Ver::new("v-T", "T", "t.zip", data);
    v.loader = "datapack";
    let hash = sha1_hex(data);
    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ hash: v.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": "T", "slug": "t", "title": "Proyecto T", "description": "d",
            "project_type": "mod", "downloads": 1, "followers": 1,
        }])))
        .mount(&env.server)
        .await;
}

/// Worlds: a data pack that Shard knows is removed and another file with the same name is added.
#[tokio::test]
async fn a_datapack_added_by_hand_is_not_the_project_that_was_removed() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let saves = game_dir(&env, &inst).join("saves/Mundo");
    std::fs::create_dir_all(&saves).unwrap();
    let out = tempfile::tempdir().unwrap();
    let mine = out.path().join("t.zip");
    std::fs::write(&mine, b"from T").unwrap();
    env.core
        .add_datapack(&inst.id, "Mundo", &mine)
        .await
        .unwrap();
    mount_identify_t(&env, b"from T").await;
    assert_eq!(
        env.content
            .identify(&inst.id)
            .await
            .unwrap()
            .identified
            .len(),
        1
    );

    env.core
        .remove_datapack(&inst.id, "Mundo", "t.zip")
        .await
        .unwrap();
    std::fs::write(&mine, b"my own data pack").unwrap();
    env.core
        .add_datapack(&inst.id, "Mundo", &mine)
        .await
        .unwrap();
    let list = env.content.list(&inst.id).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].source.as_str(), list[0].project_id.as_deref()),
        ("unknown", None)
    );
}

/// A resource pack deleted in the file manager and another one with its name imported.
#[tokio::test]
async fn a_pack_added_by_hand_is_not_the_project_that_was_deleted() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "R", "resourcepack", "r.zip", b"from R").await;
    env.content
        .install(&inst.id, Source::Modrinth, "R", None, None)
        .await
        .unwrap();
    std::fs::remove_file(game_dir(&env, &inst).join("resourcepacks/r.zip")).unwrap();
    let out = tempfile::tempdir().unwrap();
    let mine = out.path().join("r.zip");
    std::fs::write(&mine, b"my own pack").unwrap();
    let added = env.content.add_file(&inst.id, &mine, None).await.unwrap();
    assert_eq!(
        (added.source.as_str(), added.project_id.as_deref()),
        ("unknown", None)
    );
}
