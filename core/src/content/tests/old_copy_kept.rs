//! The old copy of a mod kept next to the new one, with one of them turned off, to be able to go
//! back.

use super::*;

/// The newest version is already in `mods/`: there is nothing to update, and the other mods
/// still get their updates.
#[tokio::test]
async fn an_old_copy_kept_next_to_the_new_one_does_not_block_the_other_updates() {
    for off in ["a-1.jar", "a-2.jar"] {
        let env = env().await;
        let inst = instancia_con_dos_actualizaciones(&env).await;
        // The person downloads the new A from its page and turns off one of the two.
        let mods = game_dir(&env, &inst).join("mods");
        std::fs::write(mods.join("a-2.jar"), b"a-2.jar").unwrap();
        env.content.set_enabled(&inst.id, off, false).await.unwrap();

        let updated = env
            .content
            .apply_updates(&inst.id, false, &mut None)
            .await
            .map(|r| r.applied.into_iter().map(|u| u.file).collect::<Vec<_>>())
            .map_err(|e| e.to_string());
        assert_eq!(updated, Ok(vec!["b-2.jar".to_owned()]), "{off} is off");
        let mut left: Vec<_> = std::fs::read_dir(&mods)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let mut expected = ["a-1.jar", "a-2.jar", "b-2.jar"].map(|f| match f == off {
            true => format!("{f}.disabled"),
            false => f.to_owned(),
        });
        expected.sort();
        assert_eq!(left, expected);
    }
}

/// The same two copies when the next version comes out: it is for the one in use, and the old one
/// stays as it was.
#[tokio::test]
async fn the_next_version_is_for_the_copy_in_use() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    for (project, file) in [("A", "a-1.jar"), ("B", "b-1.jar")] {
        mount_simple(&env.server, project, "mod", file, file.as_bytes()).await;
        env.content
            .install(&inst.id, Source::Modrinth, project, None, None)
            .await
            .unwrap();
    }
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::write(mods.join("a-2.jar"), b"a-2.jar").unwrap();
    let mut index = index_of(&env, &inst).await;
    let mut second = index.find("mod", "a-1.jar").unwrap().clone();
    second.file = "a-2.jar".into();
    second.sha1 = Some(sha1_hex(b"a-2.jar"));
    index.upsert(second);
    let dir = env.core.instance_dir(&inst.id).unwrap();
    save_index(&dir.join("content.json"), &index).await.unwrap();
    env.content
        .set_enabled(&inst.id, "a-1.jar", false)
        .await
        .unwrap();
    let mut latest = serde_json::Map::new();
    for (project, file, old) in [
        ("A", "a-3.jar", &["a-1.jar", "a-2.jar"][..]),
        ("B", "b-2.jar", &["b-1.jar"]),
    ] {
        mount_file(&env.server, file, file.as_bytes()).await;
        let v = Ver::new(file, project, file, file.as_bytes()).json(&env.server);
        latest.extend(old.iter().map(|o| (sha1_hex(o.as_bytes()), v.clone())));
    }
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(Value::Object(latest)))
        .mount(&env.server)
        .await;

    let updated = env
        .content
        .apply_updates(&inst.id, false, &mut None)
        .await
        .map(|r| r.applied.into_iter().map(|u| u.file).collect::<Vec<_>>())
        .map_err(|e| e.to_string());
    assert_eq!(updated, Ok(vec!["a-3.jar".into(), "b-2.jar".into()]));
    assert!(mods.join("a-1.jar.disabled").is_file() && mods.join("a-3.jar").is_file());
    assert!(!mods.join("a-2.jar").exists());
    let again = env.content.check_updates(&inst.id).await.unwrap();
    assert!(again.is_empty(), "{again:?}");
}
