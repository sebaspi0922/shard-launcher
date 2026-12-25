//! An update cut (the app closes, the computer turns off) between placing the new jar and
//! deleting the old one: updating again finishes it.

use super::*;

/// Both copies of the mod are in `mods/`, so the game does not start ("Duplicate mod").
#[tokio::test]
async fn an_update_cut_before_deleting_the_old_jar_can_be_finished() {
    for suffix in ["", ".disabled"] {
        let env = env().await;
        let inst = instancia_con_dos_actualizaciones(&env).await;
        let mods = game_dir(&env, &inst).join("mods");
        let old = mods.join(format!("a-1.jar{suffix}"));
        let new = mods.join(format!("a-2.jar{suffix}"));
        let enabled = suffix.is_empty();
        env.content
            .set_enabled(&inst.id, "a-1.jar", enabled)
            .await
            .unwrap();
        std::fs::write(&new, b"a-2.jar").unwrap();

        let done = env.content.update(&inst.id, "a-1.jar").await;
        assert!(
            done.as_ref().is_ok_and(Option::is_some),
            "the update cannot be finished: {done:?}"
        );
        assert!(new.is_file() && !old.exists());
        let index = index_of(&env, &inst).await;
        assert!(index.find("mod", "a-1.jar").is_none());
        let e = index.find("mod", "a-2.jar").expect("recorded");
        assert_eq!(e.version_number.as_deref(), Some("2.0.0"));
        assert_eq!(e.enabled, enabled);
    }
}

/// Any other copy with the name of the new version is the user's: it is not replaced.
#[tokio::test]
async fn an_update_does_not_replace_another_file_with_its_name() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let mods = game_dir(&env, &inst).join("mods");
    for (file, content) in [
        ("a-2.jar", "mine"),
        ("a-2.jar.disabled", "mine"),
        // The same version, but disabled on purpose.
        ("a-2.jar.disabled", "a-2.jar"),
    ] {
        std::fs::write(mods.join(file), content).unwrap();
        assert!(env.content.update(&inst.id, "a-1.jar").await.is_err());
        assert_eq!(std::fs::read(mods.join(file)).unwrap(), content.as_bytes());
        assert!(mods.join("a-1.jar").is_file());
        std::fs::remove_file(mods.join(file)).unwrap();
    }
}

/// The new jar cannot be downloaded, so nothing of the instance changes: pressing Update again
/// and again must not pile up full copies of it (with its worlds), which are never pruned.
#[tokio::test]
async fn an_update_that_cannot_be_downloaded_leaves_no_copies() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"viejo").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let new = Ver::new("v2", "A", "a-2.jar", b"nuevo");
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"viejo"): new.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/version/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(new.json(&env.server)))
        .mount(&env.server)
        .await;
    // `a-2.jar` is not mounted: its download fails.
    let mods = game_dir(&env, &inst).join("mods");
    for from_its_page in [false, false, true] {
        let e = if from_its_page {
            let change = env.content.change_version(&inst.id, "a-1.jar", "v2");
            change.await.unwrap_err()
        } else {
            env.content.update(&inst.id, "a-1.jar").await.unwrap_err()
        };
        assert!(e.to_string().contains("a-2.jar"), "{e}");
        assert_eq!(std::fs::read(mods.join("a-1.jar")).unwrap(), b"viejo");
        assert!(!mods.join("a-2.jar").exists());
    }
    let left = env.core.list_backups(&inst.id).await.unwrap();
    assert!(left.is_empty(), "{} copies: {left:?}", left.len());
}

/// While the new version downloads, the person pins the backup to keep it: it stays.
#[tokio::test]
async fn a_backup_pinned_during_the_failed_update_is_kept() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    Mock::given(method("GET"))
        .and(path("/files/a-2.jar"))
        .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_millis(500)))
        .with_priority(1)
        .mount(&env.server)
        .await;
    let pin = async {
        loop {
            if let Some(made) = env.core.list_backups(&inst.id).await.unwrap().pop() {
                let pinned = env.core.set_backup_pinned(&inst.id, &made.id, true).await;
                return pinned.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (done, _) = tokio::join!(env.content.update(&inst.id, "a-1.jar"), pin);
    done.unwrap_err();
    let left = env.core.list_backups(&inst.id).await.unwrap();
    assert!(left.len() == 1 && left[0].pinned, "{left:?}");
}

/// "Update all" of the window: nothing could be downloaded, so nothing changed.
#[tokio::test]
async fn updating_several_files_without_success_leaves_no_copies() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    let files = ["mod/a-1.jar".to_owned(), "mod/b-1.jar".to_owned()];
    for file in ["a-2.jar", "b-2.jar"] {
        Mock::given(method("GET"))
            .and(path(format!("/files/{file}")))
            .respond_with(ResponseTemplate::new(404))
            .with_priority(2)
            .mount(&env.server)
            .await;
    }
    let results = env.content.update_files(&inst.id, &files).await;
    assert!(results.iter().all(Result::is_err), "{results:?}");
    let left = env.core.list_backups(&inst.id).await.unwrap();
    assert!(left.is_empty(), "{left:?}");

    // With one of them updated, the copy from before stays.
    Mock::given(method("GET"))
        .and(path("/files/a-2.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"a-2.jar"))
        .with_priority(1)
        .mount(&env.server)
        .await;
    let results = env.content.update_files(&inst.id, &files).await;
    assert!(results[0].is_ok() && results[1].is_err(), "{results:?}");
    assert_eq!(env.core.list_backups(&inst.id).await.unwrap().len(), 1);
}
