use super::*;

/// The author publishes `freshlook.zip` where there was `FreshLook.zip`. On a disk that does
/// not tell capitals apart (macOS, Windows) the new name finds the old file: it is the same
/// file, not another one in the way.
#[tokio::test]
async fn an_update_that_only_changes_capitals_is_applied() {
    for suffix in ["", ".disabled"] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        mount_simple(&env.server, "A", "mod", "a-1.jar", b"old-a").await;
        mount_simple(&env.server, "P", "resourcepack", "FreshLook.zip", b"old-p").await;
        env.content
            .install_many(&inst.id, Source::Modrinth, &["A", "P"], None, None, false)
            .await
            .unwrap();
        env.content
            .set_enabled(&inst.id, "FreshLook.zip", suffix.is_empty())
            .await
            .unwrap();
        let a = Ver::new("va2", "A", "a-2.jar", b"new-a");
        let p = Ver::new("vp2", "P", "freshlook.zip", b"new-p");
        Mock::given(method("POST"))
            .and(path("/v2/version_files/update"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                sha1_hex(b"old-a"): a.json(&env.server),
                sha1_hex(b"old-p"): p.json(&env.server),
            })))
            .mount(&env.server)
            .await;
        mount_file(&env.server, "a-2.jar", b"new-a").await;
        mount_file(&env.server, "freshlook.zip", b"new-p").await;

        let done = env
            .content
            .apply_updates(&inst.id, false, &mut None)
            .await
            .expect("both updates are applied");
        assert_eq!(done.applied.len(), 2);

        let game = game_dir(&env, &inst);
        assert_eq!(std::fs::read(game.join("mods/a-2.jar")).unwrap(), b"new-a");
        let packs: Vec<_> = std::fs::read_dir(game.join("resourcepacks"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(packs, [format!("freshlook.zip{suffix}")]);
        let pack = game.join("resourcepacks").join(&packs[0]);
        assert_eq!(std::fs::read(pack).unwrap(), b"new-p");
        let index = index_of(&env, &inst).await;
        assert_eq!(index.files.len(), 2);
        assert!(index.find("resourcepack", "freshlook.zip").is_some());
    }
}
