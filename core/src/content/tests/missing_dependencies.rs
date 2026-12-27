//! The required dependencies that could not be installed are told apart from those already there.

use super::*;

/// A version of A that requires B, installed from the start, and C, with no version for the
/// instance.
async fn with_b(env: &Env, file: &str, content: &[u8]) -> (Instance, serde_json::Value) {
    let inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    mount_simple(&env.server, "B", "mod", "b.jar", b"b").await;
    mount_project(&env.server, "C", "mod").await;
    mount_versions(&env.server, "C", vec![]).await;
    env.content
        .install(&inst.id, Source::Modrinth, "B", None, None)
        .await
        .unwrap();
    let mut a = Ver::new("v-new", "A", file, content);
    a.number = "2.0.0";
    a.deps = vec![("B", "required"), ("C", "required")];
    mount_file(&env.server, file, content).await;
    (inst, a.json(&env.server))
}

#[tokio::test]
async fn an_install_counts_only_the_dependencies_it_could_not_add() {
    let env = env().await;
    let (inst, a) = with_b(&env, "a.jar", b"a").await;
    mount_project(&env.server, "A", "mod").await;
    mount_versions(&env.server, "A", vec![a]).await;
    let out = env
        .content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    assert_eq!(out.skipped.len(), 1, "B was there: {:?}", out.skipped);
    assert_eq!(out.missing_dependencies, 1, "{:?}", out.warnings);
}

#[tokio::test]
async fn an_update_says_which_dependency_it_could_not_add() {
    let env = env().await;
    let (inst, a) = with_b(&env, "a-2.jar", b"new").await;
    mount_simple(&env.server, "A", "mod", "a-1.jar", b"old").await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ sha1_hex(b"old"): a })))
        .mount(&env.server)
        .await;
    let done = env.content.update(&inst.id, "a-1.jar").await.unwrap();
    assert_eq!(done.unwrap().missing_dependencies, 1);

    std::fs::write(game_dir(&env, &inst).join("mods/a-2.jar"), b"old").unwrap();
    let report = env
        .content
        .apply_updates(&inst.id, false, &mut None)
        .await
        .unwrap();
    let warnings = &report.warnings;
    assert!(warnings[0].contains("has no version"), "{warnings:?}");
}
