//! A dependency that cannot be added does not stop the mod that was asked for.

use super::*;

/// A requires the project `dep`.
async fn with_a(env: &Env, dep: &str) -> Instance {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    mount_project(&env.server, "A", "mod").await;
    let jar = fabric_mod("mod-a", "1.0.0", json!({"depends": {"lib": "*"}}));
    let mut a = Ver::new("v-A", "A", "a.jar", &jar);
    a.deps = vec![(dep, "required")];
    mount_versions(&env.server, "A", vec![a.json(&env.server)]).await;
    mount_file(&env.server, "a.jar", &jar).await;
    inst
}

/// The author made it private, or the site withheld it: `GET /project/GONE` answers 404.
#[tokio::test]
async fn a_dependency_the_site_no_longer_shows_is_a_warning() {
    let env = env().await;
    let inst = with_a(&env, "GONE").await;
    Mock::given(method("GET"))
        .and(path("/v2/project/GONE"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "error": "not_found", "description": "the requested route does not exist"
        })))
        .mount(&env.server)
        .await;
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await;
    assert!(out.is_ok(), "{}", out.unwrap_err());
    assert!(game_dir(&env, &inst).join("mods/a.jar").is_file());
    let out = out.unwrap();
    assert_eq!(out.missing_dependencies, 1);
    assert!(out.warnings[0].contains("GONE"), "{:?}", out.warnings);
}

/// The library is already in `mods/`, put there by hand, with the same file name and other bytes.
#[tokio::test]
async fn a_dependency_put_by_hand_with_the_same_file_name_counts_as_there() {
    let env = env().await;
    let inst = with_a(&env, "LIB").await;
    let served = fabric_mod("lib", "1.0.0", json!({}));
    mount_simple(&env.server, "LIB", "mod", "lib.jar", &served).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let own = fabric_mod("lib", "1.0.0", json!({"description": "another build"}));
    std::fs::write(mods.join("lib.jar"), &own).unwrap();
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await;
    assert!(out.is_ok(), "{}", out.unwrap_err());
    assert!(mods.join("a.jar").is_file());
    assert_eq!(std::fs::read(mods.join("lib.jar")).unwrap(), own);
    let out = out.unwrap();
    assert_eq!(
        (out.missing_dependencies, out.skipped.len()),
        (0, 1),
        "{out:?}"
    );
}

/// The site refuses for a moment: nothing is installed, so trying again gives everything.
#[tokio::test]
async fn a_dependency_that_fails_for_another_reason_stops_the_install() {
    let env = env().await;
    let inst = with_a(&env, "BUSY").await;
    Mock::given(method("GET"))
        .and(path("/v2/project/BUSY"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&env.server)
        .await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap_err();
    assert!(!game_dir(&env, &inst).join("mods/a.jar").exists());
}

/// With the same file name, but for another Minecraft or older than what the mod asks for: it stays,
/// and the result says so.
#[tokio::test]
async fn a_dependency_put_by_hand_with_the_same_file_name_that_does_not_fit_is_said() {
    let env = env().await;
    let inst = with_a(&env, "LIB").await;
    let served = fabric_mod("lib", "1.0.0", json!({}));
    mount_simple(&env.server, "LIB", "mod", "lib.jar", &served).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let own = fabric_mod("lib", "1.0.0", json!({"depends": {"minecraft": "~1.20.1"}}));
    std::fs::write(mods.join("lib.jar"), &own).unwrap();
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert_eq!(std::fs::read(mods.join("lib.jar")).unwrap(), own);
    assert_eq!(out.missing_dependencies, 1, "{out:?}");
    assert!(out.warnings[0].contains("lib.jar"), "{:?}", out.warnings);
}
