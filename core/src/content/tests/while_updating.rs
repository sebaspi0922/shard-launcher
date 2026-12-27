//! What happens to the instance during the download of an update, which can take minutes: the
//! person removes the file or turns it off, or the game opens.

use super::*;

/// Serves the new `file` slowly.
async fn slow_download(env: &Env, file: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/files/{file}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(file.as_bytes())
                .set_delay(Duration::from_millis(1500)),
        )
        .with_priority(1)
        .mount(&env.server)
        .await;
}

/// Returns when the download of `file` has begun.
async fn downloading(env: &Env, file: &str) {
    let wanted = format!("/files/{file}");
    loop {
        let requests = env.server.received_requests().await.unwrap();
        if requests.iter().any(|r| r.url.path() == wanted) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn mod_names(env: &Env, inst: &Instance) -> Vec<String> {
    mods_con_bytes(env, inst).into_keys().collect()
}

#[tokio::test]
async fn a_mod_turned_off_meanwhile_stays_off_and_alone() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    slow_download(&env, "a-2.jar").await;

    let (updated, ()) = tokio::join!(env.content.update(&inst.id, "a-1.jar"), async {
        downloading(&env, "a-2.jar").await;
        env.content
            .set_enabled(&inst.id, "a-1.jar", false)
            .await
            .unwrap();
    });

    assert_eq!(updated.unwrap().unwrap().file, "a-2.jar");
    assert_eq!(mod_names(&env, &inst), ["a-2.jar.disabled", "b-1.jar"]);
    let list = env.content.list(&inst.id).await.unwrap();
    let a = list.iter().find(|c| c.file == "a-2.jar").unwrap();
    assert!(!a.enabled && a.source == "modrinth");
}

#[tokio::test]
async fn a_mod_removed_meanwhile_does_not_come_back() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    slow_download(&env, "a-2.jar").await;

    let (updated, ()) = tokio::join!(env.content.update(&inst.id, "a-1.jar"), async {
        downloading(&env, "a-2.jar").await;
        env.content.remove(&inst.id, "a-1.jar").await.unwrap();
    });

    assert_eq!(updated.unwrap_err().kind(), "invalid_input");
    assert_eq!(mod_names(&env, &inst), ["b-1.jar"]);
}

#[tokio::test]
async fn update_all_stops_when_the_game_opens() {
    let env = env().await;
    let inst = instancia_con_dos_actualizaciones(&env).await;
    slow_download(&env, "a-2.jar").await;

    let mut backup = None;
    let (report, ()) = tokio::join!(
        env.content.apply_updates(&inst.id, false, &mut backup),
        async {
            downloading(&env, "a-2.jar").await;
            con_el_juego_abierto(&env, &inst);
        }
    );

    assert_eq!(report.unwrap_err().kind(), "instance_running");
    assert!(backup.is_some());
    assert_eq!(mod_names(&env, &inst), ["a-2.jar", "b-1.jar"]);
}

/// The person goes back to the backup during «Update all»: the restore is the last thing they
/// asked for, and the instance stays like the backup. The app updates file by file with a single
/// backup (`one_by_one`); the CLI and the MCP, all in one call.
#[tokio::test]
async fn a_backup_restored_meanwhile_stays_restored() {
    for one_by_one in [false, true] {
        let env = env().await;
        let inst = instancia_con_dos_actualizaciones(&env).await;
        slow_download(&env, "a-2.jar").await;
        let mods = mods_con_bytes(&env, &inst);
        let index = index_of(&env, &inst).await.files;

        let update = async {
            let mut backup = None;
            if !one_by_one {
                let report = env.content.apply_updates(&inst.id, false, &mut backup);
                return report.await.is_err();
            }
            let mut failed = false;
            for key in ["mod/a-1.jar", "mod/b-1.jar"] {
                let updated = env.content.update_with_backup(&inst.id, key, &[], &mut backup);
                failed |= updated.await.is_err();
            }
            failed
        };
        let (failed, ()) = tokio::join!(update, async {
            downloading(&env, "a-2.jar").await;
            let backup = env.core.list_backups(&inst.id).await.unwrap().remove(0);
            env.core
                .restore_backup(&inst.id, &backup.id, crate::backup::RestoreMode::Full)
                .await
                .unwrap();
            assert_eq!(mods_con_bytes(&env, &inst), mods, "restored");
        });

        let names: Vec<_> = mods.keys().cloned().collect();
        assert_eq!(mod_names(&env, &inst), names, "one by one: {one_by_one}");
        assert_eq!(mods_con_bytes(&env, &inst), mods);
        assert_eq!(index_of(&env, &inst).await.files, index);
        assert!(failed, "the update has to say that it stopped");
    }
}

/// Instance with the pack `tex-1.zip`, which has a new version `tex-2.zip`, and `options.txt`.
async fn with_a_pack(env: &Env, options: &str) -> Instance {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "T", "resourcepack", "tex-1.zip", b"one").await;
    env.content
        .install(&inst.id, Source::Modrinth, "T", None, None)
        .await
        .unwrap();
    let new = Ver::new("T2", "T", "tex-2.zip", b"two");
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"one"): new.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "tex-2.zip", b"two").await;
    std::fs::write(game_dir(env, &inst).join("options.txt"), options).unwrap();
    inst
}

/// Minecraft forgets a chosen pack whose file is not there: the choice goes with the new name.
#[tokio::test]
async fn a_pack_chosen_in_the_game_is_still_chosen_after_its_update() {
    for (before, after) in [
        (
            "fov:70\r\nresourcePacks:[\"vanilla\",\"file/tex-1.zip\",\"file/tex-1.zip.old\"]\r\nincompatibleResourcePacks:[\"file/tex-1.zip\"]\r\nlang:es_es\r\n",
            "fov:70\r\nresourcePacks:[\"vanilla\",\"file/tex-2.zip\",\"file/tex-1.zip.old\"]\r\nincompatibleResourcePacks:[\"file/tex-2.zip\"]\r\nlang:es_es\r\n",
        ),
        // Up to Minecraft 1.12, without `file/`.
        (
            "resourcePacks:[\"tex-1.zip\"]",
            "resourcePacks:[\"tex-2.zip\"]",
        ),
        // Not chosen, or something that is not a list: as it was.
        (
            "resourcePacks:[ \"vanilla\" ]\nlastServer:file/tex-1.zip\n",
            "resourcePacks:[ \"vanilla\" ]\nlastServer:file/tex-1.zip\n",
        ),
        ("resourcePacks:tex-1.zip\n", "resourcePacks:tex-1.zip\n"),
    ] {
        let env = env().await;
        let inst = with_a_pack(&env, before).await;
        env.content
            .update(&inst.id, "tex-1.zip")
            .await
            .unwrap()
            .unwrap();
        let game = game_dir(&env, &inst);
        assert!(game.join("resourcepacks/tex-2.zip").is_file());
        assert_eq!(
            std::fs::read_to_string(game.join("options.txt")).unwrap(),
            after
        );
    }
}

/// `options.txt` shared by several instances with a symbolic link: it stays shared.
#[cfg(unix)]
#[tokio::test]
async fn a_shared_options_file_is_still_shared_after_updating_a_pack() {
    let env = env().await;
    let inst = with_a_pack(&env, "").await;
    let shared = env.dir.path().join("shared-options.txt");
    std::fs::write(&shared, "resourcePacks:[\"file/tex-1.zip\"]\n").unwrap();
    let options = game_dir(&env, &inst).join("options.txt");
    std::fs::remove_file(&options).unwrap();
    std::os::unix::fs::symlink(&shared, &options).unwrap();
    env.content.update(&inst.id, "tex-1.zip").await.unwrap();
    assert!(options.is_symlink(), "the link became a file of its own");
    assert_eq!(
        std::fs::read_to_string(&shared).unwrap(),
        "resourcePacks:[\"file/tex-2.zip\"]\n"
    );
}

/// `options.txt` cannot be written (it leads to a folder without permission; here, to a name with
/// no room for the temporary one, which fails for root too): the pack is updated all the same.
#[cfg(unix)]
#[tokio::test]
async fn an_options_file_that_cannot_be_written_does_not_fail_the_update() {
    let env = env().await;
    let inst = with_a_pack(&env, "").await;
    let shared = env.dir.path().join("o".repeat(250));
    let chosen = "resourcePacks:[\"file/tex-1.zip\"]\n";
    std::fs::write(&shared, chosen).unwrap();
    let game = game_dir(&env, &inst);
    std::fs::remove_file(game.join("options.txt")).unwrap();
    std::os::unix::fs::symlink(&shared, game.join("options.txt")).unwrap();
    env.content.update(&inst.id, "tex-1.zip").await.unwrap();
    assert!(game.join("resourcepacks/tex-2.zip").is_file());
    assert!(!game.join("resourcepacks/tex-1.zip").exists());
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), chosen);
}

/// «Restaurar» is under way (it holds the turn of the backups) and the person presses
/// «Actualizar todo»: the update waits for it, so it is the last thing asked for.
#[tokio::test(flavor = "multi_thread")]
async fn update_all_after_a_restore_that_has_not_ended() {
    let mut wrong = vec![];
    for one_by_one in [false, true] {
        let env = env().await;
        let inst = instancia_con_dos_actualizaciones(&env).await;
        let game = game_dir(&env, &inst);
        // Something that takes a moment to extract.
        let mut x = 1u64;
        let big: Vec<u8> = (0..16_000_000 / 8)
            .flat_map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x.to_le_bytes()
            })
            .collect();
        std::fs::write(game.join("config/big.bin"), big).unwrap();
        let first = env
            .content
            .backup_before(&inst.id, "the one to go back to")
            .await
            .unwrap();
        let (core, id, b) = (env.core.clone(), inst.id.clone(), first.id.clone());
        let restore = tokio::spawn(async move {
            core.restore_backup_without_safety_copy(&id, &b, crate::backup::RestoreMode::Full)
                .await
        });
        let dir = env.core.instance_dir(&inst.id).unwrap();
        while !std::fs::read_dir(&dir).unwrap().any(|e| {
            let n = e.unwrap().file_name();
            n.to_string_lossy().starts_with("game.new-")
        }) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let mut backup = None;
        let mut errors = vec![];
        if one_by_one {
            for key in ["mod/a-1.jar", "mod/b-1.jar"] {
                let r = env
                    .content
                    .update_with_backup(&inst.id, key, &[], &mut backup)
                    .await;
                errors.extend(r.err().map(|e| e.to_string()));
            }
        } else {
            let r = env
                .content
                .apply_updates(&inst.id, false, &mut backup)
                .await;
            errors.extend(r.err().map(|e| e.to_string()));
        }
        restore.await.unwrap().unwrap();
        let names = mod_names(&env, &inst);
        if names != ["a-2.jar", "b-2.jar"] {
            wrong.push(format!("one_by_one={one_by_one}: {names:?} {errors:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// changing the version downloads the new dependencies between its backup and the file.
#[tokio::test]
async fn change_version_does_not_change_a_backup_restored_meanwhile() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    for (project, file) in [("A", "a-1.jar"), ("B", "b.jar")] {
        mount_simple(&env.server, project, "mod", file, file.as_bytes()).await;
    }
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let mut newer = Ver::new("v2", "A", "a-2.jar", b"dos");
    newer.deps = vec![("B", "required")];
    Mock::given(method("GET"))
        .and(path("/v2/version/v2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(newer.json(&env.server)))
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", b"dos").await;
    slow_download(&env, "b.jar").await;
    let before = mods_con_bytes(&env, &inst);
    let (r, ()) = tokio::join!(
        env.content.change_version(&inst.id, "mod/a-1.jar", "v2"),
        async {
            downloading(&env, "b.jar").await;
            let backup = env.core.list_backups(&inst.id).await.unwrap().remove(0);
            env.core
                .restore_backup(&inst.id, &backup.id, crate::backup::RestoreMode::Full)
                .await
                .unwrap();
            assert_eq!(mods_con_bytes(&env, &inst), before, "restored");
        }
    );
    assert!(r.is_err(), "it has to say that it stopped");
    assert!(mod_names(&env, &inst).contains(&"a-1.jar".to_owned()));
}

/// the data packs live in the worlds, and «Solo los mundos» puts them back too.
#[tokio::test]
async fn a_data_pack_update_does_not_change_worlds_restored_meanwhile() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let packs = game_dir(&env, &inst).join("saves/Mundo/datapacks");
    std::fs::create_dir_all(&packs).unwrap();
    std::fs::write(packs.parent().unwrap().join("level.dat"), b"x").unwrap();
    mount_simple(&env.server, "T", "datapack", "t-1.zip", b"uno").await;
    env.content
        .install(&inst.id, Source::Modrinth, "T", None, Some("Mundo"))
        .await
        .unwrap();
    let mut v = Ver::new("T2", "T", "t-2.zip", b"t-2.zip");
    v.number = "2.0.0";
    v.loader = "datapack";
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"uno"): v.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "t-2.zip", b"t-2.zip").await;
    slow_download(&env, "t-2.zip").await;
    let (r, ()) = tokio::join!(
        env.content.update(&inst.id, "datapack/Mundo/t-1.zip"),
        async {
            downloading(&env, "t-2.zip").await;
            let backup = env.core.list_backups(&inst.id).await.unwrap().remove(0);
            env.core
                .restore_backup(&inst.id, &backup.id, crate::backup::RestoreMode::WorldsOnly)
                .await
                .unwrap();
            assert!(packs.join("t-1.zip").exists(), "restored");
        }
    );
    assert!(r.is_err(), "it has to say that it stopped");
    let names: Vec<_> = std::fs::read_dir(&packs)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["t-1.zip"]);
}
