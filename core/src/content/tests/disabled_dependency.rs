//! The game does not load a required dependency that is disabled: installing a mod that needs it
//! leaves it as it is and says so.

use super::*;

/// A requires LIB.
async fn with_a_and_lib(env: &Env) -> Instance {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "LIB", "mod", "lib.jar", b"lib").await;
    mount_project(&env.server, "A", "mod").await;
    let mut a = Ver::new("v-A", "A", "a.jar", b"a");
    a.deps = vec![("LIB", "required")];
    mount_versions(&env.server, "A", vec![a.json(&env.server)]).await;
    mount_file(&env.server, "a.jar", b"a").await;
    inst
}

async fn install_a_and_check(env: &Env, inst: &Instance) {
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let mods = game_dir(env, inst).join("mods");
    assert!(mods.join("a.jar").is_file());
    assert!(mods.join("lib.jar.disabled").is_file());
    assert_eq!(out.missing_dependencies, 1, "{out:?}");
    assert!(out.warnings[0].contains("disabled"), "{:?}", out.warnings);
}

#[tokio::test]
async fn installing_says_that_a_dependency_is_turned_off() {
    let env = env().await;
    let inst = with_a_and_lib(&env).await;
    env.content
        .install(&inst.id, Source::Modrinth, "LIB", None, None)
        .await
        .unwrap();
    env.content
        .set_enabled(&inst.id, "lib.jar", false)
        .await
        .unwrap();
    install_a_and_check(&env, &inst).await;
}

#[tokio::test]
async fn installing_says_that_a_dependency_disabled_by_hand_is_off() {
    let env = env().await;
    let inst = with_a_and_lib(&env).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("lib.jar.disabled"), b"lib").unwrap();
    install_a_and_check(&env, &inst).await;
}

/// Another copy of the dependency, put by hand and active, is what the game loads: turning the one
/// that is off on would leave two.
#[tokio::test]
async fn another_active_copy_of_the_dependency_is_enough() {
    let lib = fabric_mod("lib", "1.0.0", json!({}));
    for recorded in [true, false] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        mount_simple(&env.server, "LIB", "mod", "lib.jar", &lib).await;
        mount_project(&env.server, "A", "mod").await;
        let mut a = Ver::new("v-A", "A", "a.jar", b"a");
        a.deps = vec![("LIB", "required")];
        mount_versions(&env.server, "A", vec![a.json(&env.server)]).await;
        mount_file(&env.server, "a.jar", b"a").await;
        let mods = game_dir(&env, &inst).join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        if recorded {
            env.content
                .install(&inst.id, Source::Modrinth, "LIB", None, None)
                .await
                .unwrap();
            env.content
                .set_enabled(&inst.id, "lib.jar", false)
                .await
                .unwrap();
        } else {
            std::fs::write(mods.join("lib.jar.disabled"), &lib).unwrap();
        }
        let by_hand = fabric_mod("lib", "1.1.0", json!({}));
        std::fs::write(mods.join("lib-by-hand.jar"), by_hand).unwrap();
        let out = env
            .content
            .install(&inst.id, Source::Modrinth, "A", None, None)
            .await
            .unwrap();
        assert_eq!(
            (out.missing_dependencies, out.warnings.len()),
            (0, 0),
            "{out:?}"
        );
        assert!(mods.join("a.jar").is_file() && mods.join("lib.jar.disabled").is_file());
    }
}
