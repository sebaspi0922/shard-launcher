//! An update that needs a library the installed version did not need brings it too, as
//! `change_version` does.

use super::*;

/// A 1.0.0, installed without dependencies; its update 2.0.0 requires B.
async fn with_update(env: &Env) -> Instance {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"old").await;
    mount_simple(&env.server, "B", "mod", "b.jar", b"lib").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let mut new = Ver::new("v2", "A", "a-2.jar", b"new");
    new.number = "2.0.0";
    new.deps = vec![("B", "required")];
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ sha1_hex(b"old"): new.json(&env.server) })),
        )
        .mount(&env.server)
        .await;
    mount_file(&env.server, "a-2.jar", b"new").await;
    inst
}

#[tokio::test]
async fn updating_a_mod_brings_its_new_dependency() {
    let env = env().await;
    let inst = with_update(&env).await;
    env.content
        .update(&inst.id, "a-1.jar")
        .await
        .unwrap()
        .unwrap();
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar").is_file());
    assert!(mods.join("b.jar").is_file(), "the required B is missing");
}

#[tokio::test]
async fn updating_everything_brings_the_new_dependencies() {
    let env = env().await;
    let inst = with_update(&env).await;
    let report = env
        .content
        .apply_updates(&inst.id, false, &mut None)
        .await
        .unwrap();
    assert_eq!(report.applied.len(), 1);
    assert_eq!(report.dependencies[0].file, "b.jar");
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar").is_file());
    assert!(mods.join("b.jar").is_file(), "the required B is missing");
}

/// The game does not load a disabled mod, so nothing is missing.
#[tokio::test]
async fn updating_a_disabled_mod_adds_nothing_else() {
    let env = env().await;
    let inst = with_update(&env).await;
    env.content
        .set_enabled(&inst.id, "a-1.jar", false)
        .await
        .unwrap();
    env.content.update(&inst.id, "a-1.jar").await.unwrap();
    let mods = game_dir(&env, &inst).join("mods");
    assert!(mods.join("a-2.jar.disabled").is_file());
    assert!(!mods.join("b.jar").exists());
}
