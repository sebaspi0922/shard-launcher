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

/// What installing A, on NeoForge, says of Fabric API, which its page lists as required and has no
/// version for NeoForge: (warnings, missing dependencies). `files` are those of its jar.
async fn said_of_fabric_api(update: bool, files: &[(&str, &[u8])]) -> (Vec<String>, usize) {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::NeoForge).await;
    mount_project(&env.server, "P7dR8mSH", "mod").await;
    mount_versions(&env.server, "P7dR8mSH", vec![]).await;
    mount_project(&env.server, "A", "mod").await;
    let jar = build_zip(files);
    let mut new = Ver::new("v2", "A", "a-2.jar", &jar);
    new.loader = "neoforge";
    new.deps = vec![("P7dR8mSH", "required")];
    mount_file(&env.server, "a-2.jar", &jar).await;
    if !update {
        mount_versions(&env.server, "A", vec![new.json(&env.server)]).await;
        let out = env
            .content
            .install(&inst.id, Source::Modrinth, "A", None, None)
            .await
            .unwrap();
        return (out.warnings, out.missing_dependencies);
    }
    let mut old = Ver::new("v1", "A", "a-1.jar", b"old");
    old.loader = "neoforge";
    mount_file(&env.server, "a-1.jar", b"old").await;
    mount_versions(&env.server, "A", vec![old.json(&env.server)]).await;
    env.content
        .install(&inst.id, Source::Modrinth, "A", None, None)
        .await
        .unwrap();
    let latest = json!({ sha1_hex(b"old"): new.json(&env.server) });
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(latest))
        .mount(&env.server)
        .await;
    let report = env.content.apply_updates(&inst.id, false, &mut None).await;
    let report = report.unwrap();
    (report.warnings, report.applied[0].missing_dependencies)
}

/// LambDynamicLights lists Fabric API for all its versions and its NeoForge jar does not ask for
/// it: nothing is missing. If the jar asks for it, or does not say, it is still told.
#[tokio::test]
async fn fabric_api_is_not_missing_from_a_neoforge_mod_that_does_not_ask_for_it() {
    let toml = |needs: &str| {
        format!(
            "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n[[mods]]\nmodId=\"a\"\nversion=\"2.0\"\n\
             [[dependencies.a]]\nmodId=\"{needs}\"\ntype=\"required\"\nversionRange=\"[0,)\"\n"
        )
    };
    const TOML: &str = "META-INF/neoforge.mods.toml";
    let fabric = json!({"schemaVersion": 1, "id": "a", "version": "2.0",
        "depends": {"fabric-api": "*"}})
    .to_string();
    let (minecraft, fabric_api) = (toml("minecraft"), toml("fabric_api"));
    for update in [false, true] {
        let quiet = [
            (TOML, minecraft.as_bytes()),
            ("fabric.mod.json", fabric.as_bytes()),
        ];
        assert_eq!(said_of_fabric_api(update, &quiet).await, (vec![], 0));
        for files in [
            [(TOML, fabric_api.as_bytes())],
            [("fabric.mod.json", fabric.as_bytes())],
            [("a.class", b"".as_slice())],
        ] {
            let (warnings, missing) = said_of_fabric_api(update, &files).await;
            assert!(warnings[0].contains("has no version"), "{warnings:?}");
            assert_eq!(missing, 1, "{warnings:?}");
        }
    }
}
